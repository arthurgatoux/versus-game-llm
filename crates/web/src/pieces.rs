//! Pièces d'échecs (jeu « cburnett ») et police, embarquées dans le binaire.

use axum::extract::Path;
use axum::http::header;
use axum::response::IntoResponse;

use crate::{AppError, Result};

macro_rules! pieces {
    ($name:expr, $($code:literal),*) => {
        match $name {
            $(concat!($code, ".svg") => Some(include_str!(concat!("../static/pieces/", $code, ".svg"))),)*
            _ => None,
        }
    };
}

pub async fn show(Path(file): Path<String>) -> Result<impl IntoResponse> {
    let svg = pieces!(
        file.as_str(),
        "wP",
        "wN",
        "wB",
        "wR",
        "wQ",
        "wK",
        "bP",
        "bN",
        "bB",
        "bR",
        "bQ",
        "bK"
    )
    .or((file == "crown.svg").then_some(include_str!("../static/pieces/crown.svg")))
    .ok_or(AppError::NotFound)?;
    let headers = [
        (header::CONTENT_TYPE, "image/svg+xml"),
        (header::CACHE_CONTROL, "max-age=86400"),
    ];
    Ok((headers, svg))
}

pub async fn font() -> impl IntoResponse {
    let headers = [
        (header::CONTENT_TYPE, "font/woff2"),
        (header::CACHE_CONTROL, "max-age=86400"),
    ];
    (
        headers,
        include_bytes!("../static/display.woff2").as_slice(),
    )
}
