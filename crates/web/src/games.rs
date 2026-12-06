use std::collections::HashMap;
use std::convert::Infallible;
use std::sync::{Arc, PoisonError};
use std::time::{Duration, Instant};

use askama::Template;
use axum::extract::{Form, Path, Query, State};
use axum::http::StatusCode;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{Html, IntoResponse, Redirect, Response};
use futures_util::{Stream, StreamExt, stream};
use game_core::{Board, Cell, GameKind, Side};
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
    size: usize,
    rows: Vec<Vec<Square>>,
    id: Uuid,
    game: &'static str,
    white: String,
    black: String,
    status: String,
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
        "{COLUMNS} where user_id = $1 order by created_at desc limit 60"
    ));
    let rows: Vec<GameRow> = sqlx::query_as(sql)
        .bind(user.id)
        .fetch_all(&state.db)
        .await?;
    // Coups des parties listées, pour dessiner leur dernière position.
    let ids: Vec<Uuid> = rows.iter().map(|g| g.id).collect();
    let played: Vec<(Uuid, Vec<String>)> = sqlx::query_as(
        "select game_id, array_agg(mv order by seq) from attempts \
         where game_id = any($1) and mv is not null group by game_id",
    )
    .bind(&ids)
    .fetch_all(&state.db)
    .await?;
    let mut played: HashMap<Uuid, Vec<String>> = played.into_iter().collect();
    let games = rows
        .into_iter()
        .map(|g| {
            let kind = g.game_kind()?;
            let mut moves = g.opening_moves.clone();
            moves.extend(played.remove(&g.id).unwrap_or_default());
            let board = kind.replay(&moves)?.board();
            Ok(ListItem {
                size: board.size,
                rows: squares(kind, board, None),
                id: g.id,
                game: g.game_kind()?.label(),
                white: g.name(Side::White).into(),
                black: g.name(Side::Black).into(),
                status: g.status.clone(),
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
    list.retain(Model::can_play);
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
    kinds: [GameKind; 4],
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
    if kind == GameKind::Kuhn && form.mode == "human" {
        // La feuille de partie montre les deux cartes : elle trahirait l'adversaire.
        return Err(bad("Le poker de Kuhn se joue entre IA seulement."));
    }
    // La case est masquée dans les autres modes : elle y est ignorée.
    let ranked = form.ranked.is_some() && form.mode == "ai";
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
    let (opening_id, opening): (Option<i32>, Vec<String>) = if kind.deals() > 0 {
        (None, kind.random_opening(|n| rand::random_range(0..n)))
    } else if ranked {
        let i = rand::random_range(0..openings.len());
        let moves = openings[i].iter().map(|s| (*s).to_owned()).collect();
        (i32::try_from(i).ok(), moves)
    } else {
        (None, Vec::new())
    };
    let pair = ranked.then(Uuid::new_v4);
    let mut legs = vec![(white.clone(), black.clone(), opening.clone())];
    if ranked {
        legs.push((black, white, kind.mirror_opening(&opening)));
    }
    let mut ids = Vec::new();
    let mut tx = state.db.begin().await?;
    for (white, black, opening) in legs {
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
        .bind(opening)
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

/// Un numéro de coup et les demi-coups des blancs puis des noirs.
struct Turn {
    number: usize,
    entries: Vec<HistoryEntry>,
}

struct ChatEntry {
    ply: i32,
    side: String,
    author: String,
    text: String,
}

struct Square {
    cell: Cell,
    /// Code de l'image d'une pièce d'échecs (« wN »).
    image: Option<String>,
    last: bool,
    rank: Option<String>,
    file: Option<String>,
}

struct Plate {
    /// Initiale du modèle, sans le fournisseur.
    initial: String,
    side: &'static str,
    label: &'static str,
    name: String,
    tokens: i64,
    cost: String,
    failures: usize,
    active: bool,
    thinking: bool,
    winner: bool,
}

struct View {
    id: Uuid,
    csrf: String,
    title: &'static str,
    white: String,
    black: String,
    ranked: bool,
    twin: Option<Uuid>,
    status: String,
    summary: String,
    announce: String,
    /// Dernier coup affiché, pour l'animer.
    last: String,
    running: bool,
    live: bool,
    ply: usize,
    total: usize,
    /// Score ou manche en cours, pour les jeux qui en ont.
    note: Option<String>,
    size: usize,
    rows: Vec<Vec<Square>>,
    /// Noirs (en haut du plateau) puis blancs.
    plates: [Plate; 2],
    /// (coup, départ, arrivée), rempli seulement au tour de l'humain.
    choices: Vec<(String, String, String)>,
    history: Vec<Turn>,
    cost: String,
    tokens: i64,
    last_error: Option<String>,
    messages: Vec<ChatEntry>,
    thoughts: Vec<ChatEntry>,
}

fn squares(kind: GameKind, board: Board, last: Option<&str>) -> Vec<Vec<Square>> {
    let size = board.size;
    let ends = last.map(|m| kind.endpoints(m));
    let cells: Vec<Square> = board
        .cells
        .into_iter()
        .enumerate()
        .map(|(i, cell)| {
            let chess = kind == GameKind::Chess;
            let image = cell.piece.filter(|_| chess).map(|p| {
                let letter = match p.name {
                    "pion" => 'P',
                    "cavalier" => 'N',
                    "fou" => 'B',
                    "tour" => 'R',
                    "dame" => 'Q',
                    _ => 'K',
                };
                let color = if p.side == Side::White { 'w' } else { 'b' };
                format!("{color}{letter}")
            });
            let last = !cell.name.is_empty()
                && ends.is_some_and(|(from, to)| cell.name == from || cell.name == to);
            let rank = (chess && i % size == 0).then(|| cell.name[1..].to_owned());
            let file = (chess && i / size == size - 1).then(|| cell.name[..1].to_owned());
            Square {
                cell,
                image,
                last,
                rank,
                file,
            }
        })
        .collect();
    let mut cells = cells.into_iter().peekable();
    std::iter::from_fn(|| {
        cells.peek()?;
        Some(cells.by_ref().take(size).collect())
    })
    .collect()
}

async fn view(state: &AppState, user: &User, id: Uuid, at: Option<usize>) -> Result<View> {
    let row = load(state, user, id).await?;
    let kind = row.game_kind()?;
    let rows = attempts(state, id).await?;
    let mut moves = row.opening_moves.clone();
    moves.extend(rows.iter().filter_map(|a| a.mv.clone()));
    let total = moves.len();
    // Les donnes (Kuhn) ne sont pas des coups : le replay et la feuille de partie les ignorent.
    let dealt = kind.deals();
    let ply = at.map_or(total, |p| (p + dealt).min(total));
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
                let (from, to) = kind.endpoints(&m);
                let (from, to) = (from.to_owned(), to.to_owned());
                (m, from, to)
            })
            .collect()
    } else {
        Vec::new()
    };
    // Camp de chaque coup : la parité suffit, sauf au Kuhn où le premier à parler alterne.
    let sides: Vec<Side> = if dealt > 0 {
        let mut replay = kind.new_game();
        moves
            .iter()
            .map(|mv| {
                let side = replay.turn();
                // Le rejeu complet a déjà réussi plus haut : une erreur n'arrive pas.
                let _ = replay.play(mv);
                side
            })
            .collect()
    } else {
        (0..moves.len())
            .map(|i| {
                if i.is_multiple_of(2) {
                    Side::White
                } else {
                    Side::Black
                }
            })
            .collect()
    };
    let mut entries = moves
        .iter()
        .enumerate()
        .skip(dealt)
        .map(|(i, mv)| HistoryEntry {
            ply: i + 1 - dealt,
            side: sides[i].label(),
            mv: mv.clone(),
            current: i + 1 == ply,
        });
    let history = kind
        .rounds(&moves)
        .into_iter()
        .enumerate()
        .map(|(i, size)| Turn {
            number: i + 1,
            entries: entries.by_ref().take(size).collect(),
        })
        .collect();
    let announce = ply
        .checked_sub(1)
        .filter(|i| *i >= dealt)
        .map_or_else(String::new, |i| {
            format!("{} jouent {}", sides[i].label(), moves[i])
        });
    let plate = |side: Side| {
        let own = || rows.iter().filter(|a| a.side == side.as_str());
        let active = row.running() && live && turn == side;
        let model = row.name(side).rsplit('/').next().unwrap_or("");
        Plate {
            initial: model.chars().take(1).collect(),
            side: side.as_str(),
            label: side.label(),
            name: row.name(side).into(),
            tokens: own().map(|a| a.prompt_tokens + a.completion_tokens).sum(),
            // Une somme vide de f64 vaut -0.0.
            cost: format!("{:.5}", own().map(|a| a.cost).sum::<f64>() + 0.0),
            failures: own().filter(|a| a.error.is_some()).count(),
            active,
            thinking: active && row.status == "running" && row.name(side) != HUMAN,
            winner: row.winner.as_deref() == Some(side.as_str()),
        }
    };
    let plates = [plate(Side::Black), plate(Side::White)];
    let last = ply.checked_sub(1).map(|i| &moves[i]);
    let size = board.size;
    let grid = squares(kind, board, last.map(String::as_str));
    let author = |side: &str| {
        let side = if side == "white" {
            Side::White
        } else {
            Side::Black
        };
        row.name(side).to_owned()
    };
    let visible = || {
        rows.iter()
            .filter(|a| usize::try_from(a.ply).is_ok_and(|p| live || p < ply))
    };
    let entries_of = |pick: fn(&AttemptRow) -> Option<&String>| {
        visible()
            .filter_map(|a| {
                pick(a).map(|text| ChatEntry {
                    ply: a.ply + 1,
                    side: a.side.clone(),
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
        status: row.status.clone(),
        summary: row.summary(),
        announce,
        last: last.cloned().unwrap_or_default(),
        running,
        live,
        ply: ply - dealt,
        total: total - dealt,
        note: game.note(),
        size,
        rows: grid,
        plates,
        choices,
        history,
        cost: format!("{:.5}", rows.iter().map(|a| a.cost).sum::<f64>() + 0.0),
        tokens: rows
            .iter()
            .map(|a| a.prompt_tokens + a.completion_tokens)
            .sum(),
        last_error: rows
            .last()
            .filter(|_| live && running)
            .and_then(|a| a.error.clone()),
        messages: entries_of(|a| a.message.as_ref()),
        thoughts: entries_of(|a| a.thoughts.as_ref()),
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
