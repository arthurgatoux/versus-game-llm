//! Session dans un cookie chiffré, et protection CSRF appliquée à tous les POST.

use axum::body::{Body, to_bytes};
use axum::extract::{FromRequestParts, Request, State};
use axum::http::request::Parts;
use axum::http::{Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum_extra::extract::PrivateCookieJar;
use axum_extra::extract::cookie::{Cookie, SameSite};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{AppError, AppState};

const COOKIE: &str = "session";
const LIFETIME_SECS: u64 = 7 * 24 * 3600;

// shortcut: session sans état côté serveur, un cookie volé reste valable jusqu'à
// expiration ; ajouter une table de sessions avant d'exposer l'application.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Session {
    pub user: Option<Uuid>,
    pub csrf: String,
    expires: u64,
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

impl Session {
    pub fn new(user: Option<Uuid>) -> Self {
        Self {
            user,
            csrf: Uuid::new_v4().simple().to_string(),
            expires: now() + LIFETIME_SECS,
        }
    }

    pub fn cookie(&self) -> anyhow::Result<Cookie<'static>> {
        // `secure` absent : l'application ne tourne qu'en HTTP local.
        Ok(Cookie::build((COOKIE, serde_json::to_string(self)?))
            .path("/")
            .http_only(true)
            .same_site(SameSite::Lax)
            .build())
    }

    fn read(jar: &PrivateCookieJar) -> Option<Self> {
        let session: Self = serde_json::from_str(jar.get(COOKIE)?.value()).ok()?;
        (session.expires > now()).then_some(session)
    }
}

pub async fn layer(State(state): State<AppState>, request: Request, next: Next) -> Response {
    let (mut parts, body) = request.into_parts();
    let jar = PrivateCookieJar::from_headers(&parts.headers, state.cookie_key.clone());
    let existing = Session::read(&jar);
    let fresh = existing.is_none();
    let session = existing.unwrap_or_else(|| Session::new(None));

    let body = if parts.method == Method::POST {
        let Ok(bytes) = to_bytes(body, 64 * 1024).await else {
            return StatusCode::PAYLOAD_TOO_LARGE.into_response();
        };
        let valid =
            form_urlencoded::parse(&bytes).any(|(k, v)| k == "csrf" && v == session.csrf.as_str());
        if fresh || !valid {
            return (
                StatusCode::FORBIDDEN,
                "Jeton CSRF invalide : rechargez la page.",
            )
                .into_response();
        }
        Body::from(bytes)
    } else {
        body
    };

    parts.extensions.insert(session.clone());
    let response = next.run(Request::from_parts(parts, body)).await;
    if fresh && !response.headers().contains_key(header::SET_COOKIE) {
        match session.cookie() {
            Ok(cookie) => return (jar.add(cookie), response).into_response(),
            Err(e) => return AppError::from(e).into_response(),
        }
    }
    response
}

impl<S: Send + Sync> FromRequestParts<S> for Session {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        parts
            .extensions
            .get::<Self>()
            .cloned()
            .ok_or_else(|| AppError::from(anyhow::anyhow!("session absente")))
    }
}

/// Utilisateur connecté ; redirige vers la connexion sinon.
#[derive(Debug, Clone)]
pub struct User {
    pub id: Uuid,
    pub email: String,
    pub csrf: String,
}

impl FromRequestParts<AppState> for User {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let session = Session::from_request_parts(parts, state).await?;
        let id = session.user.ok_or(AppError::LoginRequired)?;
        let email: Option<String> = sqlx::query_scalar("select email from users where id = $1")
            .bind(id)
            .fetch_optional(&state.db)
            .await?;
        Ok(Self {
            id,
            email: email.ok_or(AppError::LoginRequired)?,
            csrf: session.csrf,
        })
    }
}

/// Données communes à la mise en page.
pub struct Layout {
    pub email: Option<String>,
    pub csrf: String,
}

impl From<&User> for Layout {
    fn from(user: &User) -> Self {
        Self {
            email: Some(user.email.clone()),
            csrf: user.csrf.clone(),
        }
    }
}
