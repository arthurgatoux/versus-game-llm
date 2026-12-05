use std::convert::Infallible;
use std::sync::{Arc, PoisonError};
use std::time::{Duration, Instant};

use askama::Template;
use axum::extract::{Form, Path, Query, State};
use axum::http::StatusCode;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{Html, IntoResponse, Redirect, Response};
use futures_util::{Stream, StreamExt, stream};
use game_core::{Cell, GameKind, Side};
use llm::protocol::PROMPT_VERSION;
use llm::{Model, Settings};
use serde::Deserialize;
use sqlx::types::Json;
use tokio_stream::wrappers::BroadcastStream;
use uuid::Uuid;

use crate::session::{Layout, User};
use crate::{AppError, AppState, Result, auth, runner};

const MAX_LIVE_PER_USER: usize = 4;
const HUMAN: &str = "Humain";

#[derive(sqlx::FromRow)]
struct GameRow {
    id: Uuid,
    kind: String,
    white: Option<String>,
    black: Option<String>,
    ranked: bool,
    pair_id: Option<Uuid>,
    opening_moves: Vec<String>,
    status: String,
    winner: Option<String>,
    reason: Option<String>,
    created: String,
}

const COLUMNS: &str = "select id, kind, white, black, ranked, pair_id, opening_moves, status, \
                       winner, reason, to_char(created_at, 'DD/MM/YYYY HH24:MI') as created from games";

impl GameRow {
    fn game_kind(&self) -> Result<GameKind> {
        GameKind::from_id(&self.kind)
            .ok_or_else(|| anyhow::anyhow!("jeu inconnu {}", self.kind).into())
    }

    fn name(&self, side: Side) -> &str {
        let model = match side {
            Side::White => &self.white,
            Side::Black => &self.black,
        };
        model.as_deref().unwrap_or(HUMAN)
    }

    fn running(&self) -> bool {
        matches!(self.status.as_str(), "pending" | "running")
    }

    fn summary(&self) -> String {
        let reason = self.reason.as_deref().unwrap_or("");
        match (self.status.as_str(), self.winner.as_deref()) {
            ("pending", _) => "En attente".into(),
            ("running", _) => "En cours".into(),
            ("cancelled", _) => format!("Annulée : {reason}"),
            (_, Some("white")) => format!("Les Blancs gagnent : {reason}"),
            (_, Some(_)) => format!("Les Noirs gagnent : {reason}"),
            _ => format!("Nulle : {reason}"),
        }
    }
}

/// Une partie n'est visible que par son propriétaire.
async fn load(state: &AppState, user: &User, id: Uuid) -> Result<GameRow> {
    let sql = sqlx::AssertSqlSafe(format!("{COLUMNS} where id = $1 and user_id = $2"));
    sqlx::query_as(sql)
        .bind(id)
        .bind(user.id)
        .fetch_optional(&state.db)
        .await?
        .ok_or(AppError::NotFound)
}

#[derive(sqlx::FromRow)]
struct AttemptRow {
    ply: i32,
    side: String,
    mv: Option<String>,
    error: Option<String>,
    message: Option<String>,
    thoughts: Option<String>,
    prompt_tokens: i64,
    completion_tokens: i64,
    cost: f64,
}

async fn attempts(state: &AppState, id: Uuid) -> Result<Vec<AttemptRow>> {
    Ok(sqlx::query_as(
        "select ply, side, mv, error, message, thoughts, prompt_tokens, completion_tokens, cost \
         from attempts where game_id = $1 order by seq",
    )
    .bind(id)
    .fetch_all(&state.db)
    .await?)
}

struct ListItem {
    id: Uuid,
    game: &'static str,
    players: String,
    ranked: bool,
    summary: String,
    created: String,
}

#[derive(Template)]
#[template(path = "games.html")]
struct ListPage {
    l: Layout,
    games: Vec<ListItem>,
}

pub async fn index(State(state): State<AppState>, user: User) -> Result<Html<String>> {
    let sql = sqlx::AssertSqlSafe(format!(
        "{COLUMNS} where user_id = $1 order by created_at desc limit 100"
    ));
    let rows: Vec<GameRow> = sqlx::query_as(sql)
        .bind(user.id)
        .fetch_all(&state.db)
        .await?;
    let games = rows
        .into_iter()
        .map(|g| {
            Ok(ListItem {
                id: g.id,
                game: g.game_kind()?.label(),
                players: format!("{} contre {}", g.name(Side::White), g.name(Side::Black)),
                ranked: g.ranked,
                summary: g.summary(),
                created: g.created,
            })
        })
        .collect::<Result<_>>()?;
    let page = ListPage {
        l: (&user).into(),
        games,
    };
    Ok(Html(page.render()?))
}

async fn models(state: &AppState, user: &User) -> Result<Arc<Vec<Model>>> {
    let cached = state
        .models
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    if let Some((at, list)) = cached
        && at.elapsed() < Duration::from_secs(600)
    {
        return Ok(list);
    }
    let client = auth::client_for(state, user.id).await?;
    let mut list = client
        .models()
        .await
        .map_err(|e| AppError::BadRequest(format!("Liste des modèles indisponible. {e}")))?;
    list.sort_by(|a, b| a.id.cmp(&b.id));
    let list = Arc::new(list);
    *state.models.lock().unwrap_or_else(PoisonError::into_inner) =
        Some((Instant::now(), list.clone()));
    Ok(list)
}

#[derive(Template)]
#[template(path = "new.html")]
struct NewPage {
    l: Layout,
    kinds: [GameKind; 2],
    models: Arc<Vec<Model>>,
}

pub async fn new_page(State(state): State<AppState>, user: User) -> Result<Html<String>> {
    let page = NewPage {
        models: models(&state, &user).await?,
        l: (&user).into(),
        kinds: GameKind::ALL,
    };
    Ok(Html(page.render()?))
}

#[derive(Deserialize)]
pub struct NewGame {
    kind: String,
    mode: String,
    model_a: String,
    #[serde(default)]
    model_b: String,
    #[serde(default)]
    human_side: String,
    #[serde(default)]
    ranked: Option<String>,
    budget: f64,
    timeout: u64,
    max_plies: String,
}

pub async fn create(
    State(state): State<AppState>,
    user: User,
    Form(form): Form<NewGame>,
) -> Result<Redirect> {
    let bad = |m: &str| AppError::BadRequest(m.into());
    let kind = GameKind::from_id(&form.kind).ok_or_else(|| bad("Jeu inconnu."))?;
    let known = models(&state, &user).await?;
    let check = |id: &str| {
        let id = id.trim();
        known
            .iter()
            .any(|m| m.id == id)
            .then(|| id.to_owned())
            .ok_or_else(|| bad("Modèle inconnu."))
    };
    let a = check(&form.model_a)?;
    let (white, black) = match form.mode.as_str() {
        "ai" => {
            let b = check(&form.model_b)?;
            if a == b {
                return Err(bad("Choisissez deux modèles différents."));
            }
            (Some(a), Some(b))
        }
        "self" => (Some(a.clone()), Some(a)),
        "human" if form.human_side == "black" => (Some(a), None),
        "human" => (None, Some(a)),
        _ => return Err(bad("Mode inconnu.")),
    };
    let ranked = form.ranked.is_some();
    if ranked && form.mode != "ai" {
        return Err(bad(
            "Seules les parties entre deux modèles différents sont classées.",
        ));
    }
    let settings = if ranked {
        Settings::standard(kind.default_max_plies())
    } else {
        let max_plies = match form.max_plies.trim() {
            "" => kind.default_max_plies(),
            text => text.parse().map_err(|_| bad("Limite de coups invalide."))?,
        };
        if !(0.01..=20.0).contains(&form.budget)
            || !(10..=600).contains(&form.timeout)
            || !(10..=600).contains(&max_plies)
        {
            return Err(bad("Paramètres hors limites."));
        }
        Settings {
            budget_usd: form.budget,
            move_timeout_secs: form.timeout,
            ..Settings::standard(max_plies)
        }
    };
    let count = if ranked { 2 } else { 1 };
    // shortcut: vérification non atomique, deux envois simultanés peuvent dépasser la limite.
    if state.live.count_for(user.id) + count > MAX_LIVE_PER_USER {
        return Err(bad(
            "Trop de parties en cours : attendez ou arrêtez-en une.",
        ));
    }
    let client = auth::client_for(&state, user.id).await?;

    let openings = kind.openings();
    let (opening_id, opening): (Option<i32>, Vec<String>) = if ranked {
        let i = rand::random_range(0..openings.len());
        let moves = openings[i].iter().map(|s| (*s).to_owned()).collect();
        (i32::try_from(i).ok(), moves)
    } else {
        (None, Vec::new())
    };
    let pair = ranked.then(Uuid::new_v4);
    let mut legs = vec![(white.clone(), black.clone())];
    if ranked {
        legs.push((black, white));
    }
    let mut ids = Vec::new();
    let mut tx = state.db.begin().await?;
    for (white, black) in legs {
        let id = Uuid::new_v4();
        sqlx::query(
            "insert into games (id, user_id, kind, white, black, ranked, pair_id, opening_id, \
             opening_moves, prompt_version, settings) \
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
        )
        .bind(id)
        .bind(user.id)
        .bind(kind.id())
        .bind(white)
        .bind(black)
        .bind(ranked)
        .bind(pair)
        .bind(opening_id)
        .bind(&opening)
        .bind(PROMPT_VERSION)
        .bind(Json(&settings))
        .execute(&mut *tx)
        .await?;
        ids.push(id);
    }
    tx.commit().await?;
    let first = ids.first().copied().ok_or(AppError::NotFound)?;
    runner::launch(state.db.clone(), state.live.clone(), user.id, ids, client);
    Ok(Redirect::to(&format!("/games/{first}")))
}

struct HistoryEntry {
    ply: usize,
    side: &'static str,
    mv: String,
    current: bool,
}

struct ChatEntry {
    ply: i32,
    author: String,
    text: String,
}

struct View {
    id: Uuid,
    csrf: String,
    title: &'static str,
    white: String,
    black: String,
    ranked: bool,
    twin: Option<Uuid>,
    summary: String,
    turn: &'static str,
    announce: String,
    running: bool,
    live: bool,
    ply: usize,
    total: usize,
    size: usize,
    rows: Vec<Vec<Cell>>,
    /// (coup, départ, arrivée), rempli seulement au tour de l'humain.
    choices: Vec<(String, String, String)>,
    history: Vec<HistoryEntry>,
    tokens: i64,
    cost: String,
    last_error: Option<String>,
    messages: Vec<ChatEntry>,
    thoughts: Vec<ChatEntry>,
}

/// Cases de départ et d'arrivée d'un coup, dans les deux notations.
fn endpoints(kind: GameKind, mv: &str) -> (String, String) {
    match kind {
        GameKind::Chess => (
            mv.get(0..2).unwrap_or("").into(),
            mv.get(2..4).unwrap_or("").into(),
        ),
        GameKind::Draughts => {
            let mut squares = mv.split(['-', 'x']);
            let from = squares.next().unwrap_or("");
            (from.into(), squares.next_back().unwrap_or(from).into())
        }
    }
}

async fn view(state: &AppState, user: &User, id: Uuid, at: Option<usize>) -> Result<View> {
    let row = load(state, user, id).await?;
    let kind = row.game_kind()?;
    let rows = attempts(state, id).await?;
    let mut moves = row.opening_moves.clone();
    moves.extend(rows.iter().filter_map(|a| a.mv.clone()));
    let total = moves.len();
    let ply = at.map_or(total, |p| p.min(total));
    let game = kind.replay(&moves[..ply])?;
    let board = game.board();
    let turn = game.turn();
    let running = row.running();
    let live = at.is_none();
    let human_turn =
        live && row.status == "running" && row.name(turn) == HUMAN && game.outcome().is_none();
    let choices = if human_turn {
        game.legal_moves()
            .into_iter()
            .map(|m| {
                let (from, to) = endpoints(kind, &m);
                (m, from, to)
            })
            .collect()
    } else {
        Vec::new()
    };
    // Les blancs commencent dans les deux jeux : la parité du demi-coup donne le camp.
    let side_of = |i: usize| {
        if i.is_multiple_of(2) {
            "Blancs"
        } else {
            "Noirs"
        }
    };
    let history = moves
        .iter()
        .enumerate()
        .map(|(i, mv)| HistoryEntry {
            ply: i + 1,
            side: side_of(i),
            mv: mv.clone(),
            current: i + 1 == ply,
        })
        .collect::<Vec<_>>();
    let announce = ply.checked_sub(1).map_or_else(String::new, |i| {
        format!("{} jouent {}", side_of(i), moves[i])
    });
    let author = |side: &str| {
        let side = if side == "white" {
            Side::White
        } else {
            Side::Black
        };
        format!("{} ({})", row.name(side), side.label())
    };
    let visible = || {
        rows.iter()
            .filter(|a| usize::try_from(a.ply).is_ok_and(|p| live || p < ply))
    };
    let entries = |pick: fn(&AttemptRow) -> Option<&String>| {
        visible()
            .filter_map(|a| {
                pick(a).map(|text| ChatEntry {
                    ply: a.ply + 1,
                    author: author(&a.side),
                    text: text.clone(),
                })
            })
            .collect()
    };
    let twin: Option<Uuid> = match row.pair_id {
        Some(pair) => {
            sqlx::query_scalar("select id from games where pair_id = $1 and id <> $2")
                .bind(pair)
                .bind(id)
                .fetch_optional(&state.db)
                .await?
        }
        None => None,
    };
    Ok(View {
        id,
        csrf: user.csrf.clone(),
        title: kind.label(),
        white: row.name(Side::White).into(),
        black: row.name(Side::Black).into(),
        ranked: row.ranked,
        twin,
        summary: row.summary(),
        turn: turn.label(),
        announce,
        running,
        live,
        ply,
        total,
        size: board.size,
        rows: board
            .cells
            .chunks(board.size)
            .map(<[Cell]>::to_vec)
            .collect(),
        choices,
        history,
        tokens: rows
            .iter()
            .map(|a| a.prompt_tokens + a.completion_tokens)
            .sum(),
        // Une somme vide de f64 vaut -0.0.
        cost: format!("{:.5}", rows.iter().map(|a| a.cost).sum::<f64>() + 0.0),
        last_error: rows
            .last()
            .filter(|_| live && running)
            .and_then(|a| a.error.clone()),
        messages: entries(|a| a.message.as_ref()),
        thoughts: entries(|a| a.thoughts.as_ref()),
    })
}

#[derive(Template)]
#[template(path = "show.html")]
struct ShowPage {
    l: Layout,
    v: View,
}

#[derive(Template)]
#[template(path = "board.html")]
struct BoardFragment {
    v: View,
}

#[derive(Template)]
#[template(path = "chat.html")]
struct ChatFragment {
    v: View,
}

#[derive(Deserialize)]
pub struct At {
    ply: Option<usize>,
}

pub async fn show(
    State(state): State<AppState>,
    user: User,
    Path(id): Path<Uuid>,
    Query(at): Query<At>,
) -> Result<Html<String>> {
    let page = ShowPage {
        v: view(&state, &user, id, at.ply).await?,
        l: (&user).into(),
    };
    Ok(Html(page.render()?))
}

pub async fn board_fragment(
    State(state): State<AppState>,
    user: User,
    Path(id): Path<Uuid>,
) -> Result<Html<String>> {
    let v = view(&state, &user, id, None).await?;
    Ok(Html(BoardFragment { v }.render()?))
}

pub async fn chat_fragment(
    State(state): State<AppState>,
    user: User,
    Path(id): Path<Uuid>,
) -> Result<Html<String>> {
    let v = view(&state, &user, id, None).await?;
    Ok(Html(ChatFragment { v }.render()?))
}

pub async fn events(
    State(state): State<AppState>,
    user: User,
    Path(id): Path<Uuid>,
) -> Result<Sse<impl Stream<Item = std::result::Result<Event, Infallible>>>> {
    load(&state, &user, id).await?;
    let update = || Event::default().event("update").data("1");
    let changes = match state.live.get(id) {
        // Un message perdu (retard) vaut aussi « recharger ».
        Some(live) => BroadcastStream::new(live.changed.subscribe())
            .map(move |_| update())
            .left_stream(),
        None => stream::empty().right_stream(),
    };
    // Le premier « update » couvre ce qui a changé entre la page et l'abonnement.
    let all = stream::iter([update()])
        .chain(changes)
        .chain(stream::iter([
            update(),
            Event::default().event("done").data("1"),
        ]))
        .map(Ok);
    Ok(Sse::new(all).keep_alive(KeepAlive::default()))
}

#[derive(Deserialize)]
pub struct MoveForm {
    mv: String,
}

pub async fn human_move(
    State(state): State<AppState>,
    user: User,
    Path(id): Path<Uuid>,
    Form(form): Form<MoveForm>,
) -> Result<Response> {
    let v = view(&state, &user, id, None).await?;
    if !v.choices.iter().any(|(m, _, _)| *m == form.mv) {
        return Err(AppError::BadRequest("Coup non jouable.".into()));
    }
    let live = state.live.get(id).ok_or(AppError::NotFound)?;
    live.human
        .try_send(form.mv)
        .map_err(|_| AppError::BadRequest("Coup déjà envoyé.".into()))?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

pub async fn stop(
    State(state): State<AppState>,
    user: User,
    Path(id): Path<Uuid>,
) -> Result<Redirect> {
    load(&state, &user, id).await?;
    if let Some(live) = state.live.get(id) {
        live.stop.cancel();
    }
    Ok(Redirect::to(&format!("/games/{id}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn move_endpoints() {
        let pair = |a: &str, b: &str| (a.to_owned(), b.to_owned());
        assert_eq!(endpoints(GameKind::Chess, "e7e8q"), pair("e7", "e8"));
        assert_eq!(endpoints(GameKind::Draughts, "32-28"), pair("32", "28"));
        assert_eq!(endpoints(GameKind::Draughts, "28x19x10"), pair("28", "10"));
    }
}
