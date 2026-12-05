use askama::Template;
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Response};

#[derive(Template)]
#[template(path = "error.html")]
struct ErrorPage<'a> {
    message: &'a str,
}

fn page(status: StatusCode, message: &str) -> Response {
    match (ErrorPage { message }).render() {
        Ok(html) => (status, Html(html)).into_response(),
        Err(_) => (status, message.to_owned()).into_response(),
    }
}

#[derive(Debug)]
pub enum AppError {
    NotFound,
    BadRequest(String),
    LoginRequired,
    Internal(anyhow::Error),
}

pub type Result<T> = std::result::Result<T, AppError>;

impl<E: Into<anyhow::Error>> From<E> for AppError {
    fn from(error: E) -> Self {
        Self::Internal(error.into())
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        match self {
            Self::NotFound => page(StatusCode::NOT_FOUND, "Cette page n'existe pas."),
            Self::BadRequest(m) => page(StatusCode::BAD_REQUEST, &m),
            Self::LoginRequired => axum::response::Redirect::to("/login").into_response(),
            Self::Internal(e) => {
                tracing::error!("{e:#}");
                page(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Erreur interne du serveur.",
                )
            }
        }
    }
}
