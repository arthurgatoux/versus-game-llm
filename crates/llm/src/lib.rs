//! Client OpenRouter, protocole des coups et orchestrateur de partie.

pub mod openrouter;
pub mod orchestrator;
pub mod protocol;

pub use openrouter::{
    ChatRequest, Completion, LlmClient, LlmError, Message, Model, OpenRouter, Provider,
};
pub use orchestrator::{Attempt, End, Failure, Player, Settings, play};
