use std::time::{Duration, Instant};

use game_core::{Game, Outcome, Side};
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::protocol::{self, truncate};
use crate::{ChatRequest, LlmClient, Provider};

pub const MAX_ATTEMPTS: u32 = 3;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    pub move_timeout_secs: u64,
    pub max_plies: u32,
    pub budget_usd: f64,
    pub max_tokens: u32,
}

impl Settings {
    /// Paramètres figés des parties classées.
    pub fn standard(max_plies: u32) -> Self {
        Self {
            move_timeout_secs: 120,
            max_plies,
            budget_usd: 1.0,
            max_tokens: 8000,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Player {
    Llm(String),
    Human,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    Illegal,
    Unreadable,
    Timeout,
}

impl Failure {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Illegal => "illegal",
            Self::Unreadable => "unreadable",
            Self::Timeout => "timeout",
        }
    }
}

/// Une réponse d'un joueur ; `mv` est renseigné si le coup a été joué.
#[derive(Debug, Clone)]
pub struct Attempt {
    pub ply: u32,
    pub side: Side,
    pub mv: Option<String>,
    pub failure: Option<Failure>,
    pub error: Option<String>,
    pub message: Option<String>,
    pub thoughts: Option<String>,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub cost: f64,
    pub latency_ms: u64,
}

impl Attempt {
    fn new(ply: u32, side: Side) -> Self {
        Self {
            ply,
            side,
            mv: None,
            failure: None,
            error: None,
            message: None,
            thoughts: None,
            prompt_tokens: 0,
            completion_tokens: 0,
            cost: 0.0,
            latency_ms: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum End {
    Win(Side, String),
    Draw(String),
    /// Partie sans résultat : ne compte pour personne.
    Cancelled(String),
}

enum Turn {
    Played,
    Over(End),
}

struct Match<'a, C> {
    client: &'a C,
    settings: &'a Settings,
    stop: CancellationToken,
    events: mpsc::Sender<Attempt>,
    chat: Vec<(Side, String)>,
    spent: f64,
}

/// Joue la partie jusqu'au bout. `players` est dans l'ordre [blancs, noirs].
pub async fn play<C: LlmClient>(
    client: &C,
    game: &mut dyn Game,
    players: &[Player; 2],
    settings: &Settings,
    human: &mut mpsc::Receiver<String>,
    stop: CancellationToken,
    events: mpsc::Sender<Attempt>,
) -> End {
    let mut state = Match {
        client,
        settings,
        stop,
        events,
        chat: Vec::new(),
        spent: 0.0,
    };
    loop {
        match game.outcome() {
            Some(Outcome::Win(side, why)) => return End::Win(side, why.into()),
            Some(Outcome::Draw(why)) => return End::Draw(why.into()),
            None => {}
        }
        if game.history().len() >= settings.max_plies as usize {
            return End::Draw("limite de coups".into());
        }
        if state.stop.is_cancelled() {
            return stopped();
        }
        let player = match game.turn() {
            Side::White => &players[0],
            Side::Black => &players[1],
        };
        let turn = match player {
            Player::Human => state.human_turn(game, human).await,
            Player::Llm(model) => state.llm_turn(game, model).await,
        };
        if let Turn::Over(end) = turn {
            return end;
        }
    }
}

fn stopped() -> End {
    End::Cancelled("arrêtée par l'utilisateur".into())
}

fn ply_of(game: &dyn Game) -> u32 {
    u32::try_from(game.history().len()).unwrap_or(u32::MAX)
}

impl<C: LlmClient> Match<'_, C> {
    async fn record(&mut self, attempt: Attempt) {
        // Un récepteur fermé n'interrompt pas la partie.
        let _ = self.events.send(attempt).await;
    }

    async fn human_turn(
        &mut self,
        game: &mut dyn Game,
        human: &mut mpsc::Receiver<String>,
    ) -> Turn {
        let mut attempt = Attempt::new(ply_of(game), game.turn());
        loop {
            let received = tokio::select! {
                () = self.stop.cancelled() => return Turn::Over(stopped()),
                received = human.recv() => received,
            };
            let Some(mv) = received else {
                return Turn::Over(stopped());
            };
            if game.play(&mv).is_ok() {
                attempt.mv = Some(mv);
                self.record(attempt).await;
                return Turn::Played;
            }
        }
    }

    async fn llm_turn(&mut self, game: &mut dyn Game, model: &str) -> Turn {
        let side = game.turn();
        let mut last_error: Option<String> = None;
        for _ in 0..MAX_ATTEMPTS {
            if self.spent >= self.settings.budget_usd {
                return Turn::Over(End::Cancelled("plafond de dépense atteint".into()));
            }
            let request = ChatRequest {
                model: model.to_owned(),
                messages: protocol::messages(game, &self.chat, last_error.as_deref()),
                max_tokens: self.settings.max_tokens,
                response_format: protocol::response_format(&game.legal_moves()),
                provider: Provider {
                    require_parameters: true,
                },
            };
            let limit = Duration::from_secs(self.settings.move_timeout_secs);
            let started = Instant::now();
            let response = tokio::select! {
                () = self.stop.cancelled() => return Turn::Over(stopped()),
                response = tokio::time::timeout(limit, self.client.complete(&request)) => response,
            };
            let mut attempt = Attempt::new(ply_of(game), side);
            attempt.latency_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
            let failure = match response {
                Err(_) => (Failure::Timeout, "délai dépassé".to_owned()),
                Ok(Err(e)) => {
                    return Turn::Over(End::Cancelled(format!("erreur API : {e}")));
                }
                Ok(Ok(completion)) => {
                    self.spent += completion.cost;
                    attempt.prompt_tokens = completion.prompt_tokens;
                    attempt.completion_tokens = completion.completion_tokens;
                    attempt.cost = completion.cost;
                    attempt.thoughts = completion.reasoning.map(|r| truncate(&r, 4000));
                    match protocol::parse_reply(&completion.content) {
                        Err(e) => (Failure::Unreadable, truncate(&e, 200)),
                        Ok(reply) => {
                            attempt.thoughts = reply.thoughts.or(attempt.thoughts.take());
                            let found = game.resolve(&reply.mv);
                            match found.filter(|mv| game.play(mv).is_ok()) {
                                None => (
                                    Failure::Illegal,
                                    format!("coup illégal : {}", truncate(&reply.mv, 40)),
                                ),
                                Some(played) => {
                                    if let Some(message) = &reply.message {
                                        self.chat.push((side, message.clone()));
                                    }
                                    attempt.message = reply.message;
                                    attempt.mv = Some(played);
                                    self.record(attempt).await;
                                    return Turn::Played;
                                }
                            }
                        }
                    }
                }
            };
            attempt.failure = Some(failure.0);
            attempt.error = Some(failure.1.clone());
            last_error = Some(failure.1);
            self.record(attempt).await;
        }
        Turn::Over(End::Win(
            side.other(),
            format!("forfait : {MAX_ATTEMPTS} essais ratés"),
        ))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::Mutex;

    use game_core::GameKind;

    use super::*;
    use crate::{Completion, LlmError};

    enum Step {
        Say(String),
        ApiError,
        Hang,
    }

    #[derive(Default)]
    struct Fake {
        steps: Mutex<VecDeque<Step>>,
        prompts: Mutex<Vec<String>>,
        formats: Mutex<Vec<serde_json::Value>>,
    }

    impl LlmClient for Fake {
        async fn complete(&self, request: &ChatRequest) -> Result<Completion, LlmError> {
            self.prompts
                .lock()
                .unwrap()
                .push(request.messages[1].content.clone());
            assert!(request.provider.require_parameters);
            self.formats
                .lock()
                .unwrap()
                .push(request.response_format.clone());
            let step = self.steps.lock().unwrap().pop_front();
            match step.expect("script épuisé") {
                Step::Say(content) => Ok(Completion {
                    content,
                    prompt_tokens: 10,
                    completion_tokens: 2,
                    cost: 0.1,
                    ..Completion::default()
                }),
                Step::ApiError => Err(LlmError {
                    status: Some(429),
                    message: "quota".into(),
                }),
                Step::Hang => std::future::pending().await,
            }
        }
    }

    fn mv(m: &str) -> Step {
        Step::Say(format!(r#"{{"move":"{m}"}}"#))
    }

    async fn run(steps: Vec<Step>, settings: Settings) -> (End, Vec<Attempt>, Vec<String>) {
        let fake = Fake {
            steps: Mutex::new(steps.into()),
            ..Fake::default()
        };
        let mut game = GameKind::Chess.new_game();
        let (tx, mut rx) = mpsc::channel(100);
        let (_human_tx, mut human) = mpsc::channel(1);
        let players = [Player::Llm("a".into()), Player::Llm("b".into())];
        let end = play(
            &fake,
            game.as_mut(),
            &players,
            &settings,
            &mut human,
            CancellationToken::new(),
            tx,
        )
        .await;
        let mut attempts = Vec::new();
        while let Ok(a) = rx.try_recv() {
            attempts.push(a);
        }
        (end, attempts, fake.prompts.into_inner().unwrap())
    }

    fn settings() -> Settings {
        Settings {
            budget_usd: 100.0,
            ..Settings::standard(200)
        }
    }

    #[tokio::test]
    async fn full_game_to_checkmate_with_chat() {
        let steps = vec![
            Step::Say(r#"{"move":"f2f3","message":"bonjour","thoughts":"plan"}"#.into()),
            mv("e7e5"),
            mv("g2g4"),
            mv("d8h4"),
        ];
        let (end, attempts, prompts) = run(steps, settings()).await;
        assert_eq!(end, End::Win(Side::Black, "échec et mat".into()));
        assert_eq!(attempts.len(), 4);
        assert_eq!(attempts[0].thoughts.as_deref(), Some("plan"));
        assert!(prompts[1].contains("bonjour"));
    }

    #[tokio::test]
    async fn schema_lists_exactly_the_legal_moves_and_san_is_accepted() {
        let fake = Fake {
            steps: Mutex::new(vec![mv("e4"), Step::ApiError].into()),
            ..Fake::default()
        };
        let mut game = GameKind::Chess.new_game();
        let legal = game.legal_moves();
        let (tx, mut rx) = mpsc::channel(10);
        let (_human_tx, mut human) = mpsc::channel(1);
        let players = [Player::Llm("a".into()), Player::Llm("b".into())];
        let stop = CancellationToken::new();
        play(
            &fake,
            game.as_mut(),
            &players,
            &settings(),
            &mut human,
            stop,
            tx,
        )
        .await;
        assert_eq!(rx.recv().await.unwrap().mv.as_deref(), Some("e2e4"));
        let formats = fake.formats.into_inner().unwrap();
        let moves = &formats[0]["json_schema"]["schema"]["properties"]["move"]["enum"];
        assert_eq!(*moves, serde_json::json!(legal));
    }

    #[tokio::test]
    async fn three_failures_forfeit() {
        let steps = vec![mv("e2e5"), Step::Say("n'importe quoi".into()), mv("a1a1")];
        let (end, attempts, prompts) = run(steps, settings()).await;
        assert!(matches!(end, End::Win(Side::Black, _)));
        let kinds: Vec<_> = attempts.iter().map(|a| a.failure).collect();
        assert_eq!(
            kinds,
            [
                Some(Failure::Illegal),
                Some(Failure::Unreadable),
                Some(Failure::Illegal)
            ]
        );
        assert!(prompts[1].contains("refusée"));
    }

    #[tokio::test]
    async fn retry_then_success_resets_the_count() {
        let steps = vec![mv("zz"), mv("zz"), mv("e2e4"), mv("zz"), Step::ApiError];
        let (end, attempts, _) = run(steps, settings()).await;
        assert!(matches!(end, End::Cancelled(r) if r.contains("quota")));
        assert_eq!(attempts.len(), 4);
    }

    #[tokio::test(start_paused = true)]
    async fn timeouts_count_as_attempts() {
        let (end, attempts, _) = run(vec![Step::Hang, Step::Hang, Step::Hang], settings()).await;
        assert!(matches!(end, End::Win(Side::Black, _)));
        assert!(attempts.iter().all(|a| a.failure == Some(Failure::Timeout)));
    }

    #[tokio::test]
    async fn budget_cap_cancels() {
        let s = Settings {
            budget_usd: 0.15,
            ..settings()
        };
        let (end, attempts, _) = run(vec![mv("e2e4"), mv("e7e5")], s).await;
        assert!(matches!(end, End::Cancelled(r) if r.contains("plafond")));
        assert_eq!(attempts.len(), 2);
    }

    #[tokio::test]
    async fn ply_limit_is_a_draw() {
        let s = Settings {
            max_plies: 2,
            ..settings()
        };
        let (end, _, _) = run(vec![mv("e2e4"), mv("e7e5")], s).await;
        assert_eq!(end, End::Draw("limite de coups".into()));
    }

    #[tokio::test]
    async fn human_moves_and_stop_button() {
        let fake = Fake {
            steps: Mutex::new(vec![mv("e7e5")].into()),
            ..Fake::default()
        };
        let (tx, mut rx) = mpsc::channel(10);
        let (human_tx, mut human) = mpsc::channel(4);
        let stop = CancellationToken::new();
        let token = stop.clone();
        let task = tokio::spawn(async move {
            let mut game = GameKind::Chess.new_game();
            let players = [Player::Human, Player::Llm("b".into())];
            play(
                &fake,
                game.as_mut(),
                &players,
                &settings(),
                &mut human,
                token,
                tx,
            )
            .await
        });
        human_tx.send("illégal".into()).await.unwrap();
        human_tx.send("e2e4".into()).await.unwrap();
        assert_eq!(rx.recv().await.unwrap().mv.as_deref(), Some("e2e4"));
        assert_eq!(rx.recv().await.unwrap().mv.as_deref(), Some("e7e5"));
        stop.cancel();
        assert_eq!(task.await.unwrap(), stopped());
    }
}
