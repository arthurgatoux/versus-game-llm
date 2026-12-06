//! Joue une partie en terminal. `--demo` n'appelle aucune API.

use game_core::{GameKind, Side};
use llm::openrouter::DEFAULT_BASE_URL;
use llm::{ChatRequest, Completion, End, LlmClient, LlmError, OpenRouter, Player, Settings};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

const USAGE: &str = "usage : versus <chess|draughts|connect4|kuhn> --demo\n        \
                     versus <chess|draughts|connect4> <modèle blanc> <modèle noir>  (OPENROUTER_API_KEY)";

/// Choisit un coup légal au hasard apparent, à partir du prompt.
struct Demo;

impl LlmClient for Demo {
    async fn complete(&self, request: &ChatRequest) -> Result<Completion, LlmError> {
        let prompt = request.messages.last().map_or("", |m| m.content.as_str());
        let moves: Vec<&str> = prompt
            .lines()
            .find_map(|l| l.strip_prefix("Coups légaux : "))
            .map(|l| l.split(", ").collect())
            .unwrap_or_default();
        let pick = moves.get((prompt.len() * 31) % moves.len().max(1));
        Ok(Completion {
            content: format!(r#"{{"move":"{}"}}"#, pick.copied().unwrap_or("")),
            ..Completion::default()
        })
    }
}

async fn run<C: LlmClient + 'static>(
    client: C,
    kind: GameKind,
    white: String,
    black: String,
) -> End {
    let (tx, mut rx) = mpsc::channel::<llm::Attempt>(16);
    let (_human_tx, mut human) = mpsc::channel(1);
    let stop = CancellationToken::new();
    let token = stop.clone();
    tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            token.cancel();
        }
    });
    let printer = tokio::spawn(async move {
        while let Some(a) = rx.recv().await {
            let what = a.mv.or(a.error).unwrap_or_default();
            println!(
                "{:>3}. {} {what}  ({} ms, {:.5} $)",
                a.ply + 1,
                a.side.label(),
                a.latency_ms,
                a.cost
            );
            if let Some(message) = a.message {
                println!("     « {message} »");
            }
        }
    });
    let mut game = kind.new_game();
    // Donnes tirées au hasard (l'horloge suffit pour ce CLI).
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos() as usize);
    let mut n = nanos;
    for mv in kind.random_opening(|k| {
        n = n / 7 + 3;
        n % k
    }) {
        if game.play(&mv).is_err() {
            eprintln!("ouverture invalide : {mv}");
        }
    }
    let players = [Player::Llm(white), Player::Llm(black)];
    let settings = Settings::standard(kind.default_max_plies());
    let end = llm::play(
        &client,
        game.as_mut(),
        &players,
        &settings,
        &mut human,
        stop,
        tx,
    )
    .await;
    if printer.await.is_err() {
        eprintln!("affichage interrompu");
    }
    println!("{}", game.position());
    end
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let kind = args.first().and_then(|a| GameKind::from_id(a));
    let end = match (kind, args.get(1..)) {
        (Some(kind), Some([flag])) if flag == "--demo" => {
            run(Demo, kind, "démo".into(), "démo".into()).await
        }
        (Some(kind), Some([white, black])) => {
            let Ok(key) = std::env::var("OPENROUTER_API_KEY") else {
                eprintln!("OPENROUTER_API_KEY manquante\n{USAGE}");
                std::process::exit(2);
            };
            let client = OpenRouter::new(reqwest::Client::new(), DEFAULT_BASE_URL, key);
            run(client, kind, white.clone(), black.clone()).await
        }
        _ => {
            eprintln!("{USAGE}");
            std::process::exit(2);
        }
    };
    match end {
        End::Win(side, why) => {
            let name = if side == Side::White {
                "Blancs"
            } else {
                "Noirs"
            };
            println!("{name} gagnent : {why}");
        }
        End::Draw(why) => println!("Nulle : {why}"),
        End::Cancelled(why) => println!("Annulée : {why}"),
    }
}
