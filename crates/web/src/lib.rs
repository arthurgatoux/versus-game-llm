//! Serveur web.

mod auth;
pub mod crypto;
mod error;
mod games;
mod leaderboard;
mod pieces;
mod rating;
mod runner;
mod session;

use std::sync::{Arc, Mutex};
use std::time::Instant;

use axum::Router;
use axum::extract::{DefaultBodyLimit, FromRef};
use axum::http::{HeaderValue, header};
use axum::middleware;
use axum::response::Response;
use axum::routing::{get, post};
use axum_extra::extract::cookie::Key;
use sqlx::PgPool;
use tower_governor::GovernorLayer;
use tower_governor::governor::GovernorConfigBuilder;

pub use error::{AppError, Result};

pub struct Config {
    pub master_key: [u8; 32],
    pub openrouter_url: String,
}

type ModelCache = Option<(Instant, Arc<Vec<llm::Model>>)>;

#[derive(Clone)]
pub struct AppState {
    pub(crate) db: PgPool,
    pub(crate) config: Arc<Config>,
    pub(crate) cookie_key: Key,
    pub(crate) http: reqwest::Client,
    pub(crate) live: runner::Registry,
    pub(crate) models: Arc<Mutex<ModelCache>>,
}

impl FromRef<AppState> for Key {
    fn from_ref(state: &AppState) -> Self {
        state.cookie_key.clone()
    }
}

impl AppState {
    pub async fn new(db: PgPool, config: Config) -> anyhow::Result<Self> {
        sqlx::migrate!("./migrations").run(&db).await?;
        // Les parties tournent en mémoire : un redémarrage les interrompt.
        sqlx::query(
            "update games set status = 'cancelled', reason = 'serveur redémarré' \
             where status in ('pending', 'running')",
        )
        .execute(&db)
        .await?;
        Ok(Self {
            cookie_key: Key::derive_from(&config.master_key),
            http: reqwest::Client::builder()
                .connect_timeout(std::time::Duration::from_secs(10))
                .timeout(std::time::Duration::from_secs(660))
                .build()?,
            db,
            config: Arc::new(config),
            live: runner::Registry::default(),
            models: Arc::default(),
        })
    }
}

async fn security_headers(mut response: Response) -> Response {
    let headers = response.headers_mut();
    for (name, value) in [
        (
            header::CONTENT_SECURITY_POLICY,
            "default-src 'self'; frame-ancestors 'none'; form-action 'self'; base-uri 'none'",
        ),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::REFERRER_POLICY, "same-origin"),
    ] {
        headers.insert(name, HeaderValue::from_static(value));
    }
    headers
        .entry(header::CACHE_CONTROL)
        .or_insert(HeaderValue::from_static("no-store"));
    response
}

macro_rules! asset {
    ($file:literal, $mime:literal) => {
        get(|| async {
            (
                [
                    (header::CONTENT_TYPE, $mime),
                    // Sinon le navigateur garde l'ancien script après une mise à jour.
                    (header::CACHE_CONTROL, "no-cache"),
                ],
                include_str!(concat!("../static/", $file)),
            )
        })
    };
}

/// À servir avec `into_make_service_with_connect_info` (limitation de débit par IP).
pub fn app(state: AppState) -> Router {
    let mut strict = GovernorConfigBuilder::default();
    strict.per_second(2).burst_size(10);
    let mut general = GovernorConfigBuilder::default();
    general.per_millisecond(50).burst_size(200);

    let mut credentials = Router::new()
        .route("/register", get(auth::register_page).post(auth::register))
        .route("/login", get(auth::login_page).post(auth::login))
        .route("/settings/key", post(auth::save_key));
    if let Some(limit) = strict.finish() {
        credentials = credentials.route_layer(GovernorLayer::new(limit));
    }

    let mut router = Router::new()
        .route("/", get(games::index))
        .route("/logout", post(auth::logout))
        .route("/settings", get(auth::settings))
        .route("/settings/key/delete", post(auth::delete_key))
        .route("/games/new", get(games::new_page))
        .route("/games", post(games::create))
        .route("/games/{id}", get(games::show))
        .route("/games/{id}/board", get(games::board_fragment))
        .route("/games/{id}/chat", get(games::chat_fragment))
        .route("/games/{id}/events", get(games::events))
        .route("/games/{id}/move", post(games::human_move))
        .route("/games/{id}/stop", post(games::stop))
        .route("/leaderboard", get(leaderboard::show))
        .merge(credentials)
        .layer(middleware::from_fn_with_state(
            state.clone(),
            session::layer,
        ))
        .route("/static/style.css", asset!("style.css", "text/css"))
        .route("/static/board.js", asset!("board.js", "text/javascript"))
        .route(
            "/static/htmx.min.js",
            asset!("htmx.min.js", "text/javascript"),
        )
        .route("/static/sse.js", asset!("sse.js", "text/javascript"))
        .route("/static/pieces/{file}", get(pieces::show))
        .route("/static/display.woff2", get(pieces::font))
        .layer(DefaultBodyLimit::max(64 * 1024))
        .layer(middleware::map_response(security_headers));
    if let Some(limit) = general.finish() {
        router = router.layer(GovernorLayer::new(limit));
    }
    router.with_state(state)
}
