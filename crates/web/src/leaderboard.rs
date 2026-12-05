use std::collections::BTreeMap;

use askama::Template;
use axum::extract::State;
use axum::response::Html;
use game_core::GameKind;
use llm::protocol::PROMPT_VERSION;
use uuid::Uuid;

use crate::rating::{self, Match, Pair, Scores};
use crate::session::{Layout, User};
use crate::{AppState, Result};

const PROVISIONAL_BELOW: usize = 20;

/// Une paire ne compte que si ses deux parties sont terminées avec le prompt actuel.
const COMPLETE_PAIRS: &str = "with complete as (select pair_id from games where ranked \
     and prompt_version = $1 group by pair_id \
     having count(*) = 2 and bool_and(status = 'finished'))";

#[derive(Default, Clone, Copy)]
struct Side {
    attempts: i64,
    bad: i64,
    latency_total: f64,
    cost: f64,
    games: usize,
}

struct Row {
    model: String,
    score: f64,
    interval: String,
    bounds: Option<(f64, f64)>,
    /// Positions en % sur l'échelle commune du tableau : début, largeur, score.
    bar: Option<[f64; 3]>,
    games: usize,
    provisional: bool,
    illegal: String,
    latency: String,
    cost: String,
}

struct Table {
    title: String,
    rows: Vec<Row>,
}

struct Separate {
    game: &'static str,
    model: String,
    counts: [i64; 3],
}

#[derive(Template)]
#[template(path = "leaderboard.html")]
struct Page {
    l: Layout,
    tables: Vec<Table>,
    human: Vec<Separate>,
    own: Vec<Separate>,
}

fn row(model: &str, score: f64, samples: Vec<f64>, side: Side, provisional: bool) -> Row {
    let per = |total: f64, n: f64| if n > 0.0 { total / n } else { 0.0 };
    let bounds = rating::interval(samples);
    Row {
        model: model.to_owned(),
        score,
        interval: bounds.map_or_else(String::new, |(l, h)| format!("{l:.0} – {h:.0}")),
        bounds,
        bar: None,
        games: side.games,
        provisional,
        illegal: format!(
            "{:.1} %",
            100.0 * per(side.bad as f64, side.attempts as f64)
        ),
        latency: format!(
            "{:.1} s",
            per(side.latency_total, side.attempts as f64) / 1000.0
        ),
        cost: format!("{:.4} $", per(side.cost, side.games as f64)),
    }
}

struct PerGame {
    scores: Scores,
    samples: Vec<Scores>,
    sides: BTreeMap<String, Side>,
}

fn place_bars(rows: &mut [Row]) {
    let bounds = || rows.iter().filter_map(|r| r.bounds);
    let min = bounds().map(|b| b.0).fold(f64::INFINITY, f64::min);
    let max = bounds().map(|b| b.1).fold(f64::NEG_INFINITY, f64::max);
    let span = (max - min).max(1.0);
    let at = |v: f64| ((v - min) / span * 100.0).clamp(0.0, 100.0);
    for row in rows {
        row.bar = row
            .bounds
            .map(|(low, high)| [at(low), (at(high) - at(low)).max(1.0), at(row.score)]);
    }
}

fn tables(games: &[(GameKind, PerGame)]) -> Vec<Table> {
    let mut tables = Vec::new();
    // Global : moyenne à poids égal, réservée aux modèles classés à tous les jeux.
    let everywhere: Vec<&String> = games
        .first()
        .map(|(_, g)| {
            g.scores
                .keys()
                .filter(|m| games.iter().all(|(_, g)| g.scores.contains_key(*m)))
                .collect()
        })
        .unwrap_or_default();
    let n = games.len() as f64;
    let global = everywhere
        .into_iter()
        .map(|model| {
            let score = games.iter().map(|(_, g)| g.scores[model]).sum::<f64>() / n;
            let samples = (0..rating::ITERATIONS)
                .filter_map(|i| {
                    games
                        .iter()
                        .map(|(_, g)| g.samples.get(i)?.get(model))
                        .sum::<Option<f64>>()
                        .map(|total| total / n)
                })
                .collect();
            let mut total = Side::default();
            let mut provisional = false;
            for (_, g) in games {
                let s = g.sides.get(model).copied().unwrap_or_default();
                provisional |= s.games < PROVISIONAL_BELOW;
                total.attempts += s.attempts;
                total.bad += s.bad;
                total.latency_total += s.latency_total;
                total.cost += s.cost;
                total.games += s.games;
            }
            row(model, score, samples, total, provisional)
        })
        .collect();
    tables.push(Table {
        title: "Global".into(),
        rows: global,
    });
    for (kind, g) in games {
        let rows = g
            .scores
            .iter()
            .map(|(model, &score)| {
                let samples = g
                    .samples
                    .iter()
                    .filter_map(|s| s.get(model).copied())
                    .collect();
                let side = g.sides.get(model).copied().unwrap_or_default();
                row(model, score, samples, side, side.games < PROVISIONAL_BELOW)
            })
            .collect();
        tables.push(Table {
            title: kind.label().into(),
            rows,
        });
    }
    for table in &mut tables {
        table.rows.sort_by(|a, b| b.score.total_cmp(&a.score));
        place_bars(&mut table.rows);
    }
    tables
}

pub async fn show(State(state): State<AppState>, user: User) -> Result<Html<String>> {
    let finished: Vec<(Uuid, String, String, String, Option<String>)> =
        sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "{COMPLETE_PAIRS} select pair_id, kind, white, black, winner from games \
             join complete using (pair_id) order by created_at, pair_id, id"
        )))
        .bind(PROMPT_VERSION)
        .fetch_all(&state.db)
        .await?;
    let stats: Vec<(String, String, i64, i64, f64, f64)> =
        sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "{COMPLETE_PAIRS} select g.kind, \
             case a.side when 'white' then g.white else g.black end, \
             count(*), count(*) filter (where a.failure in ('illegal', 'unreadable')), \
             sum(a.latency_ms)::float8, sum(a.cost) \
             from games g join complete using (pair_id) join attempts a on a.game_id = g.id \
             group by 1, 2"
        )))
        .bind(PROMPT_VERSION)
        .fetch_all(&state.db)
        .await?;

    let mut games = Vec::new();
    for (seed, kind) in GameKind::ALL.into_iter().enumerate() {
        let mut pairs: BTreeMap<Uuid, Vec<Match>> = BTreeMap::new();
        let mut sides: BTreeMap<String, Side> = BTreeMap::new();
        for (pair, _, white, black, winner) in finished.iter().filter(|f| f.1 == kind.id()) {
            sides.entry(white.clone()).or_default().games += 1;
            sides.entry(black.clone()).or_default().games += 1;
            pairs.entry(*pair).or_default().push(Match {
                white: white.clone(),
                black: black.clone(),
                white_score: match winner.as_deref() {
                    Some("white") => 1.0,
                    Some(_) => 0.0,
                    None => 0.5,
                },
            });
        }
        for (_, model, attempts, bad, latency, cost) in stats.iter().filter(|s| s.0 == kind.id()) {
            let side = sides.entry(model.clone()).or_default();
            side.attempts = *attempts;
            side.bad = *bad;
            side.latency_total = *latency;
            side.cost = *cost;
        }
        let pairs: Vec<Pair> = pairs
            .into_values()
            .filter_map(|v| v.try_into().ok())
            .collect();
        games.push((kind, pairs, sides, seed as u64));
    }
    let games = tokio::task::spawn_blocking(move || {
        games
            .into_iter()
            .map(|(kind, pairs, sides, seed)| {
                let per = PerGame {
                    scores: rating::fit(pairs.iter().flatten()),
                    samples: rating::bootstrap(&pairs, seed),
                    sides,
                };
                (kind, per)
            })
            .collect::<Vec<_>>()
    })
    .await?;

    // Humain contre IA : victoires, nulles, défaites du modèle.
    let human = separate(
        &state,
        "select kind, coalesce(white, black), \
         count(*) filter (where winner = case when white is null then 'black' else 'white' end), \
         count(*) filter (where winner is null), \
         count(*) filter (where winner = case when white is null then 'white' else 'black' end) \
         from games where status = 'finished' and (white is null or black is null) \
         group by 1, 2 order by 1, 2",
    )
    .await?;
    // IA contre elle-même : victoires blanches, nulles, victoires noires.
    let own = separate(
        &state,
        "select kind, white, count(*) filter (where winner = 'white'), \
         count(*) filter (where winner is null), count(*) filter (where winner = 'black') \
         from games where status = 'finished' and white = black group by 1, 2 order by 1, 2",
    )
    .await?;
    let page = Page {
        l: (&user).into(),
        tables: tables(&games),
        human,
        own,
    };
    Ok(Html(page.render()?))
}

async fn separate(state: &AppState, sql: &'static str) -> Result<Vec<Separate>> {
    let rows: Vec<(String, String, i64, i64, i64)> =
        sqlx::query_as(sql).fetch_all(&state.db).await?;
    Ok(rows
        .into_iter()
        .filter_map(|(kind, model, a, b, c)| {
            GameKind::from_id(&kind).map(|k| Separate {
                game: k.label(),
                model,
                counts: [a, b, c],
            })
        })
        .collect())
}
