//! Parcours complet sur un vrai PostgreSQL et un faux OpenRouter : aucun appel payant.
//! `DATABASE_URL=… cargo test -p web --test flow -- --ignored`

#![allow(clippy::unwrap_used)]

use std::net::SocketAddr;
use std::time::Duration;

use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use reqwest::Client;
use serde_json::{Value, json};
use sqlx::PgPool;

const KEY: &str = "sk-test-very-secret";

async fn serve(router: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let service = router.into_make_service_with_connect_info::<SocketAddr>();
        axum::serve(listener, service).await.unwrap();
    });
    url
}

fn fake_openrouter() -> Router {
    Router::new()
        .route(
            "/key",
            get(|headers: HeaderMap| async move {
                let good = headers["authorization"] == format!("Bearer {KEY}").as_str();
                if good {
                    (StatusCode::OK, Json(json!({"data": {}})))
                } else {
                    let body = json!({"error": {"code": 401, "message": "bad key"}});
                    (StatusCode::UNAUTHORIZED, Json(body))
                }
            }),
        )
        .route(
            "/models",
            get(|| async {
                let model = |id: &str| {
                    json!({"id": id, "name": id,
                        "supported_parameters": ["structured_outputs", "max_tokens"],
                        "architecture": {"output_modalities": ["text"]}})
                };
                let mute = json!({"id": "fake/mute", "name": "no schema"});
                Json(json!({"data": [model("fake/good"), model("fake/bad"), mute]}))
            }),
        )
        .route(
            "/chat/completions",
            post(|Json(body): Json<Value>| async move {
                let prompt = body["messages"][1]["content"].as_str().unwrap().to_owned();
                let first = prompt
                    .lines()
                    .find_map(|l| l.strip_prefix("Coups légaux : "))
                    .and_then(|l| l.split(", ").next())
                    .unwrap();
                let content = if body["model"] == "fake/good" {
                    json!({"move": first, "message": "<script>x</script>"}).to_string()
                } else {
                    "je ne sais pas".to_owned()
                };
                Json(json!({
                    "choices": [{"finish_reason": "stop", "message": {"content": content}}],
                    "usage": {"prompt_tokens": 5, "completion_tokens": 1, "cost": 0.001}
                }))
            }),
        )
}

struct Browser {
    http: Client,
    base: String,
    csrf: String,
}

impl Browser {
    async fn register(base: &str, email: &str) -> Self {
        let http = Client::builder().cookie_store(true).build().unwrap();
        let mut browser = Self {
            http,
            base: base.to_owned(),
            csrf: String::new(),
        };
        browser.csrf = csrf_of(&browser.page("/register").await.1);
        let form = [("email", email), ("password", "motdepasse-long")];
        let (status, body) = browser.post("/register", &form).await;
        assert_eq!(status, 200, "{body}");
        // La connexion renouvelle le jeton.
        browser.csrf = csrf_of(&body);
        browser
    }

    async fn page(&self, path: &str) -> (u16, String) {
        let r = self
            .http
            .get(format!("{}{path}", self.base))
            .send()
            .await
            .unwrap();
        (r.status().as_u16(), r.text().await.unwrap())
    }

    async fn post(&self, path: &str, form: &[(&str, &str)]) -> (u16, String) {
        let mut form = form.to_vec();
        form.push(("csrf", &self.csrf));
        let url = format!("{}{path}", self.base);
        let r = self.http.post(url).form(&form).send().await.unwrap();
        let status = r.status().as_u16();
        let path = r.url().path().to_owned();
        let body = r.text().await.unwrap();
        (status, format!("{body}\n<!-- {path} -->"))
    }

    async fn wait_for(&self, path: &str, needle: &str) -> String {
        for _ in 0..100 {
            let (_, body) = self.page(path).await;
            if body.contains(needle) {
                return body;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("« {needle} » absent de {path}");
    }
}

fn csrf_of(html: &str) -> String {
    let (_, rest) = html.split_once("name=\"csrf\" value=\"").unwrap();
    rest.split('"').next().unwrap().to_owned()
}

fn landed_on(body: &str) -> &str {
    let (_, rest) = body.rsplit_once("<!-- ").unwrap();
    rest.trim_end_matches(" -->")
}

fn new_game(mode: &str, ranked: bool) -> Vec<(&str, &str)> {
    let mut form = vec![
        ("kind", "chess"),
        ("mode", mode),
        ("model_a", "fake/good"),
        ("model_b", "fake/bad"),
        ("human_side", "white"),
        ("budget", "1"),
        ("timeout", "30"),
        ("max_plies", ""),
    ];
    if ranked {
        form.push(("ranked", "on"));
    }
    form
}

#[sqlx::test(migrations = "./migrations")]
#[ignore = "nécessite PostgreSQL (DATABASE_URL)"]
async fn full_flow(db: PgPool) {
    let config = web::Config {
        master_key: [1; 32],
        openrouter_url: serve(fake_openrouter()).await,
    };
    let state = web::AppState::new(db.clone(), config).await.unwrap();
    let base = serve(web::app(state)).await;
    let alice = Browser::register(&base, "alice@example.test").await;

    // Un script gardé en cache survivrait à une mise à jour.
    let script = reqwest::get(format!("{base}/static/board.js?v=2"))
        .await
        .unwrap();
    assert_eq!(script.headers()["cache-control"], "no-cache");

    // CSRF : un POST sans le bon jeton est refusé.
    let url = format!("{base}/settings/key");
    let forged = alice
        .http
        .post(url)
        .form(&[("key", KEY)])
        .send()
        .await
        .unwrap();
    assert_eq!(forged.status(), 403);

    let (_, body) = alice.post("/settings/key", &[("key", "sk-wrong")]).await;
    assert!(body.contains("Clé refusée") && !body.contains("sk-wrong"));
    let (_, body) = alice.post("/settings/key", &[("key", KEY)]).await;
    assert!(body.contains("Une clé est enregistrée") && !body.contains(KEY));
    let sealed: Vec<u8> = sqlx::query_scalar("select ciphertext from api_keys")
        .fetch_one(&db)
        .await
        .unwrap();
    assert!(!sealed.windows(KEY.len()).any(|w| w == KEY.as_bytes()));

    // Seuls les modèles capables de jouer sont proposés et acceptés.
    let (_, form) = alice.page("/games/new").await;
    assert!(form.contains("fake/good") && !form.contains("fake/mute"));
    let mut mute = new_game("self", false);
    mute[2] = ("model_a", "fake/mute");
    assert_eq!(alice.post("/games", &mute).await.0, 400);

    // Paire classée : le modèle illisible perd les deux manches par forfait.
    let (status, body) = alice.post("/games", &new_game("ai", true)).await;
    assert_eq!(status, 200, "{body}");
    let game = landed_on(&body).to_owned();
    let page = alice.wait_for(&game, "gagnent : forfait").await;
    let (_, rest) = page
        .split_once("Autre manche")
        .map(|(a, _)| (a, a))
        .unwrap();
    let twin = rest
        .rsplit_once("href=\"")
        .unwrap()
        .1
        .split('"')
        .next()
        .unwrap()
        .to_owned();
    alice.wait_for(&twin, "gagnent : forfait").await;
    let (_, board) = alice.page("/leaderboard").await;
    assert!(
        board.contains("fake/good") && board.contains("provisoire"),
        "{board}"
    );
    assert!(board.find("fake/good").unwrap() < board.find("fake/bad").unwrap());
    let (_, events) = alice.page(&format!("{game}/events")).await;
    assert!(events.contains("event: done"));

    // Un autre utilisateur ne voit rien de la partie.
    let bob = Browser::register(&base, "bob@example.test").await;
    assert_eq!(bob.page(&game).await.0, 404);
    assert_eq!(bob.page(&format!("{game}/events")).await.0, 404);
    assert_eq!(bob.post(&format!("{game}/stop"), &[]).await.0, 404);

    // Humain contre IA, puis arrêt.
    let (_, body) = alice.post("/games", &new_game("human", false)).await;
    let game = landed_on(&body).to_owned();
    alice.wait_for(&game, "À vous de jouer").await;
    let moves = format!("{game}/move");
    assert_eq!(alice.post(&moves, &[("mv", "e2e5")]).await.0, 400);
    assert_eq!(alice.post(&moves, &[("mv", "e2e4")]).await.0, 204);
    let page = alice.wait_for(&game, "2 / 2").await;
    // Le texte du modèle est échappé.
    let (_, chat) = alice.page(&format!("{game}/chat")).await;
    assert!(
        chat.contains("script") && !chat.contains("<script>x"),
        "{chat}"
    );
    assert!(page.contains("e2e4"));
    alice.post(&format!("{game}/stop"), &[]).await;
    alice.wait_for(&game, "Annulée").await;
    let (_, replay) = alice.page(&format!("{game}?ply=0")).await;
    assert!(replay.contains("0 / 2"));
}
