//! Exécution des parties en tâches Tokio et registre des parties en cours.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use game_core::{GameKind, Side};
use llm::{Attempt, End, OpenRouter, Player, Settings};
use sqlx::PgPool;
use sqlx::types::Json;
use tokio::sync::{broadcast, mpsc};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

#[derive(Clone)]
pub struct Live {
    pub owner: Uuid,
    pub stop: CancellationToken,
    pub human: mpsc::Sender<String>,
    pub changed: broadcast::Sender<()>,
}

#[derive(Clone, Default)]
pub struct Registry(Arc<Mutex<HashMap<Uuid, Live>>>);

impl Registry {
    fn lock(&self) -> MutexGuard<'_, HashMap<Uuid, Live>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn get(&self, game: Uuid) -> Option<Live> {
        self.lock().get(&game).cloned()
    }

    pub fn count_for(&self, user: Uuid) -> usize {
        self.lock().values().filter(|l| l.owner == user).count()
    }

    pub fn stop_user(&self, user: Uuid) {
        for live in self.lock().values().filter(|l| l.owner == user) {
            live.stop.cancel();
        }
    }
}

/// Lance les parties l'une après l'autre. Si l'une est annulée, les suivantes
/// (l'autre manche d'une paire) le sont aussi sans dépenser.
pub fn launch(db: PgPool, registry: Registry, owner: Uuid, games: Vec<Uuid>, client: OpenRouter) {
    let queued: Vec<_> = games
        .into_iter()
        .map(|id| {
            let (human, receiver) = mpsc::channel(4);
            let live = Live {
                owner,
                stop: CancellationToken::new(),
                human,
                changed: broadcast::channel(16).0,
            };
            registry.lock().insert(id, live.clone());
            (id, live, receiver)
        })
        .collect();
    tokio::spawn(async move {
        let mut interrupted = false;
        for (id, live, receiver) in queued {
            if interrupted {
                live.stop.cancel();
            }
            let end = run(&db, id, &live, receiver, &client)
                .await
                .unwrap_or_else(|e| {
                    tracing::error!("partie {id} : {e:#}");
                    End::Cancelled("erreur interne".into())
                });
            interrupted |= matches!(end, End::Cancelled(_));
            if let Err(e) = finish(&db, id, &end).await {
                tracing::error!("partie {id} : résultat non enregistré : {e:#}");
            }
            registry.lock().remove(&id);
            let _ = live.changed.send(());
        }
    });
}

async fn run(
    db: &PgPool,
    id: Uuid,
    live: &Live,
    mut human: mpsc::Receiver<String>,
    client: &OpenRouter,
) -> anyhow::Result<End> {
    if live.stop.is_cancelled() {
        return Ok(End::Cancelled("arrêtée avant le début".into()));
    }
    let (kind, white, black, opening, Json(settings)): (
        String,
        Option<String>,
        Option<String>,
        Vec<String>,
        Json<Settings>,
    ) = sqlx::query_as(
        "update games set status = 'running' where id = $1 \
         returning kind, white, black, opening_moves, settings",
    )
    .bind(id)
    .fetch_one(db)
    .await?;
    let kind = GameKind::from_id(&kind).ok_or_else(|| anyhow::anyhow!("jeu inconnu {kind}"))?;
    let mut game = kind.replay(&opening)?;
    let players = [white, black].map(|m| m.map_or(Player::Human, Player::Llm));
    let _ = live.changed.send(());

    let (events, mut attempts) = mpsc::channel::<Attempt>(16);
    let writer = {
        let (db, changed, stop) = (db.clone(), live.changed.clone(), live.stop.clone());
        tokio::spawn(async move {
            let mut seq = 0;
            while let Some(attempt) = attempts.recv().await {
                if let Err(e) = save(&db, id, seq, &attempt).await {
                    stop.cancel();
                    return Err(e);
                }
                seq += 1;
                let _ = changed.send(());
            }
            Ok(())
        })
    };
    let end = llm::play(
        client,
        game.as_mut(),
        &players,
        &settings,
        &mut human,
        live.stop.clone(),
        events,
    )
    .await;
    writer.await??;
    Ok(end)
}

async fn save(db: &PgPool, game: Uuid, seq: i32, a: &Attempt) -> anyhow::Result<()> {
    // PostgreSQL refuse l'octet nul dans un texte.
    let clean = |s: &Option<String>| s.as_ref().map(|s| s.replace('\0', ""));
    sqlx::query(
        "insert into attempts (game_id, seq, ply, side, mv, failure, error, message, thoughts, \
         prompt_tokens, completion_tokens, cost, latency_ms) \
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)",
    )
    .bind(game)
    .bind(seq)
    .bind(i32::try_from(a.ply)?)
    .bind(a.side.as_str())
    .bind(&a.mv)
    .bind(a.failure.map(|f| f.as_str()))
    .bind(clean(&a.error))
    .bind(clean(&a.message))
    .bind(clean(&a.thoughts))
    .bind(i64::try_from(a.prompt_tokens)?)
    .bind(i64::try_from(a.completion_tokens)?)
    .bind(a.cost)
    .bind(i64::try_from(a.latency_ms)?)
    .execute(db)
    .await?;
    Ok(())
}

async fn finish(db: &PgPool, id: Uuid, end: &End) -> anyhow::Result<()> {
    let (status, winner, reason) = match end {
        End::Win(side, why) => ("finished", Some(Side::as_str(*side)), why),
        End::Draw(why) => ("finished", None, why),
        End::Cancelled(why) => ("cancelled", None, why),
    };
    sqlx::query("update games set status = $2, winner = $3, reason = $4 where id = $1")
        .bind(id)
        .bind(status)
        .bind(winner)
        .bind(reason.replace('\0', ""))
        .execute(db)
        .await?;
    Ok(())
}
