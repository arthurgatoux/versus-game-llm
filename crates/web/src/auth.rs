use askama::Template;
use axum::extract::{Form, State};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum_extra::extract::PrivateCookieJar;
use llm::OpenRouter;
use serde::Deserialize;
use uuid::Uuid;

use crate::session::{Layout, Session, User};
use crate::{AppError, AppState, Result, crypto};

#[derive(Template)]
#[template(path = "auth.html")]
struct AuthPage {
    l: Layout,
    register: bool,
    error: Option<&'static str>,
}

fn auth_page(session: Session, register: bool, error: Option<&'static str>) -> Result<Response> {
    let l = Layout {
        email: None,
        csrf: session.csrf,
    };
    Ok(Html(AuthPage { l, register, error }.render()?).into_response())
}

#[derive(Deserialize)]
pub struct Credentials {
    email: String,
    password: String,
}

pub async fn register_page(session: Session) -> Result<Response> {
    auth_page(session, true, None)
}

pub async fn login_page(session: Session) -> Result<Response> {
    auth_page(session, false, None)
}

fn sign_in(jar: PrivateCookieJar, user: Uuid, to: &str) -> Result<Response> {
    let cookie = Session::new(Some(user)).cookie()?;
    Ok((jar.add(cookie), Redirect::to(to)).into_response())
}

pub async fn register(
    State(state): State<AppState>,
    session: Session,
    jar: PrivateCookieJar,
    Form(form): Form<Credentials>,
) -> Result<Response> {
    let email = form.email.trim().to_lowercase();
    let length = form.password.chars().count();
    if !email.contains('@') || email.len() > 254 {
        return auth_page(session, true, Some("Adresse e-mail invalide."));
    }
    if !(10..=200).contains(&length) {
        return auth_page(session, true, Some("Mot de passe : 10 à 200 caractères."));
    }
    let hash = tokio::task::spawn_blocking(move || crypto::hash_password(&form.password)).await??;
    let id = Uuid::new_v4();
    let inserted = sqlx::query(
        "insert into users (id, email, password_hash) values ($1, $2, $3) \
         on conflict (email) do nothing",
    )
    .bind(id)
    .bind(&email)
    .bind(&hash)
    .execute(&state.db)
    .await?;
    if inserted.rows_affected() == 0 {
        return auth_page(
            session,
            true,
            Some("Inscription impossible avec cette adresse."),
        );
    }
    sign_in(jar, id, "/settings")
}

pub async fn login(
    State(state): State<AppState>,
    session: Session,
    jar: PrivateCookieJar,
    Form(form): Form<Credentials>,
) -> Result<Response> {
    let found: Option<(Uuid, String)> =
        sqlx::query_as("select id, password_hash from users where email = $1")
            .bind(form.email.trim().to_lowercase())
            .fetch_optional(&state.db)
            .await?;
    if let Some((id, hash)) = found {
        let valid =
            tokio::task::spawn_blocking(move || crypto::verify_password(&form.password, &hash))
                .await?;
        if valid {
            return sign_in(jar, id, "/");
        }
    }
    auth_page(session, false, Some("Identifiants incorrects."))
}

pub async fn logout(jar: PrivateCookieJar) -> Result<Response> {
    let cookie = Session::new(None).cookie()?;
    Ok((jar.add(cookie), Redirect::to("/login")).into_response())
}

#[derive(Template)]
#[template(path = "settings.html")]
struct SettingsPage {
    l: Layout,
    has_key: bool,
    error: Option<String>,
}

async fn settings_page(state: &AppState, user: &User, error: Option<String>) -> Result<Response> {
    let has_key: bool =
        sqlx::query_scalar("select exists(select 1 from api_keys where user_id = $1)")
            .bind(user.id)
            .fetch_one(&state.db)
            .await?;
    let page = SettingsPage {
        l: user.into(),
        has_key,
        error,
    };
    Ok(Html(page.render()?).into_response())
}

pub async fn settings(State(state): State<AppState>, user: User) -> Result<Response> {
    settings_page(&state, &user, None).await
}

#[derive(Deserialize)]
pub struct KeyForm {
    key: String,
}

pub async fn save_key(
    State(state): State<AppState>,
    user: User,
    Form(form): Form<KeyForm>,
) -> Result<Response> {
    let key = form.key.trim();
    if key.is_empty() || key.len() > 300 || !key.chars().all(|c| c.is_ascii_graphic()) {
        return settings_page(&state, &user, Some("Format de clé invalide.".into())).await;
    }
    let client = OpenRouter::new(state.http.clone(), &state.config.openrouter_url, key);
    if let Err(e) = client.check_key().await {
        return settings_page(&state, &user, Some(format!("Clé refusée. {e}"))).await;
    }
    let sealed = crypto::encrypt(&state.config.master_key, user.id.as_bytes(), key)?;
    sqlx::query(
        "insert into api_keys (user_id, ciphertext) values ($1, $2) \
         on conflict (user_id) do update set ciphertext = $2, created_at = now()",
    )
    .bind(user.id)
    .bind(sealed)
    .execute(&state.db)
    .await?;
    Ok(Redirect::to("/settings").into_response())
}

pub async fn delete_key(State(state): State<AppState>, user: User) -> Result<Redirect> {
    state.live.stop_user(user.id);
    sqlx::query("delete from api_keys where user_id = $1")
        .bind(user.id)
        .execute(&state.db)
        .await?;
    Ok(Redirect::to("/settings"))
}

/// Client OpenRouter avec la clé de l'utilisateur.
pub async fn client_for(state: &AppState, user: Uuid) -> Result<OpenRouter> {
    let sealed: Option<Vec<u8>> =
        sqlx::query_scalar("select ciphertext from api_keys where user_id = $1")
            .bind(user)
            .fetch_optional(&state.db)
            .await?;
    let sealed = sealed.ok_or_else(|| {
        AppError::BadRequest("Ajoutez d'abord votre clé OpenRouter dans les réglages.".into())
    })?;
    let key = crypto::decrypt(&state.config.master_key, user.as_bytes(), &sealed)?;
    Ok(OpenRouter::new(
        state.http.clone(),
        &state.config.openrouter_url,
        key,
    ))
}
