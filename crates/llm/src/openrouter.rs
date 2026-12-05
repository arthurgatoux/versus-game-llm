use std::future::Future;

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const DEFAULT_BASE_URL: &str = "https://openrouter.ai/api/v1";

#[derive(Debug, Clone, Serialize)]
pub struct Message {
    pub role: &'static str,
    pub content: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ChatRequest {
    pub model: String,
    pub messages: Vec<Message>,
    pub max_tokens: u32,
    pub response_format: Value,
    pub provider: Provider,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct Provider {
    /// Sans cela, un fournisseur peut ignorer silencieusement le schéma de réponse.
    pub require_parameters: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Completion {
    pub content: String,
    pub reasoning: Option<String>,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    /// Montant facturé, en dollars.
    pub cost: f64,
}

/// Échec côté API : la partie est annulée sans pénaliser le modèle.
#[derive(Debug, Clone, thiserror::Error)]
#[error("{message}")]
pub struct LlmError {
    pub status: Option<u16>,
    pub message: String,
}

pub trait LlmClient: Send + Sync {
    fn complete(
        &self,
        request: &ChatRequest,
    ) -> impl Future<Output = Result<Completion, LlmError>> + Send;
}

#[derive(Debug, Clone, Deserialize)]
pub struct Model {
    pub id: String,
    pub name: String,
    #[serde(default)]
    supported_parameters: Option<Vec<String>>,
    #[serde(default)]
    architecture: Option<Architecture>,
    #[serde(default)]
    endpoints: Option<Vec<String>>,
}

#[derive(Debug, Clone, Deserialize)]
struct Architecture {
    #[serde(default)]
    output_modalities: Option<Vec<String>>,
}

impl Model {
    /// Un modèle peut jouer s'il répond en texte, en direct, avec un schéma imposé.
    /// Les routeurs et alias sont écartés : le modèle derrière change.
    pub fn can_play(&self) -> bool {
        let has = |list: &Option<Vec<String>>, wanted: &str| {
            list.as_ref().is_some_and(|l| l.iter().any(|v| v == wanted))
        };
        let outputs = self
            .architecture
            .as_ref()
            .and_then(|a| a.output_modalities.as_ref());
        outputs.is_some_and(|o| o.len() == 1 && o[0] == "text")
            && has(&self.supported_parameters, "structured_outputs")
            && has(&self.supported_parameters, "max_tokens")
            && (self.endpoints.is_none() || has(&self.endpoints, "/api/v1/chat/completions"))
            && !self.id.ends_with(":batch")
            && !self.id.starts_with("openrouter/")
            && !self.id.starts_with('~')
    }
}

/// Ne dérive volontairement pas `Debug` : contient la clé.
pub struct OpenRouter {
    http: reqwest::Client,
    base: String,
    key: String,
}

impl OpenRouter {
    pub fn new(http: reqwest::Client, base: impl Into<String>, key: impl Into<String>) -> Self {
        Self {
            http,
            base: base.into(),
            key: key.into(),
        }
    }

    async fn send(&self, request: reqwest::RequestBuilder) -> Result<Value, LlmError> {
        let network = |e: reqwest::Error| LlmError {
            status: None,
            message: format!("réseau : {}", e.without_url()),
        };
        let response = request
            .bearer_auth(&self.key)
            .send()
            .await
            .map_err(network)?;
        let status = response.status().as_u16();
        let body = response.text().await.map_err(network)?;
        read_body(status, &body).map_err(|mut e| {
            if !self.key.is_empty() {
                e.message = e.message.replace(&self.key, "***");
            }
            e
        })
    }

    /// Vérifie que la clé est acceptée par OpenRouter.
    pub async fn check_key(&self) -> Result<(), LlmError> {
        let url = format!("{}/key", self.base);
        self.send(self.http.get(url)).await.map(drop)
    }

    pub async fn models(&self) -> Result<Vec<Model>, LlmError> {
        #[derive(Deserialize)]
        struct List {
            data: Vec<Model>,
        }
        let url = format!("{}/models", self.base);
        let value = self.send(self.http.get(url)).await?;
        let list: List = serde_json::from_value(value).map_err(|e| LlmError {
            status: None,
            message: format!("liste des modèles illisible : {e}"),
        })?;
        Ok(list.data)
    }
}

impl LlmClient for OpenRouter {
    async fn complete(&self, request: &ChatRequest) -> Result<Completion, LlmError> {
        let url = format!("{}/chat/completions", self.base);
        let value = self.send(self.http.post(url).json(request)).await?;
        read_completion(&value)
    }
}

/// OpenRouter peut signaler une erreur avec un statut HTTP 200.
fn read_body(status: u16, body: &str) -> Result<Value, LlmError> {
    let value: Option<Value> = serde_json::from_str(body).ok();
    let error = value.as_ref().and_then(|v| {
        v.get("error")
            .or_else(|| v.pointer("/choices/0/error"))
            .filter(|e| !e.is_null())
    });
    let fail = |detail: &str| LlmError {
        status: Some(status),
        message: format!(
            "OpenRouter {status} : {}",
            detail.chars().take(300).collect::<String>()
        ),
    };
    if let Some(error) = error {
        let detail = error.get("message").and_then(Value::as_str);
        return Err(fail(detail.unwrap_or("erreur sans détail")));
    }
    if !(200..300).contains(&status) {
        return Err(fail("requête refusée"));
    }
    value.ok_or_else(|| fail("réponse non JSON"))
}

fn read_completion(value: &Value) -> Result<Completion, LlmError> {
    let Some(choice) = value.pointer("/choices/0") else {
        return Err(LlmError {
            status: None,
            message: "réponse sans choix".into(),
        });
    };
    if choice.get("finish_reason").and_then(Value::as_str) == Some("error") {
        return Err(LlmError {
            status: None,
            message: "génération interrompue par le fournisseur".into(),
        });
    }
    let text = |path| value.pointer(path).and_then(Value::as_str);
    let count = |path| value.pointer(path).and_then(Value::as_u64).unwrap_or(0);
    Ok(Completion {
        content: text("/choices/0/message/content")
            .unwrap_or_default()
            .to_owned(),
        reasoning: text("/choices/0/message/reasoning").map(str::to_owned),
        prompt_tokens: count("/usage/prompt_tokens"),
        completion_tokens: count("/usage/completion_tokens"),
        cost: value
            .pointer("/usage/cost")
            .and_then(Value::as_f64)
            .unwrap_or(0.0),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_usage_and_cost() {
        let body = r#"{"choices":[{"finish_reason":"stop","message":{"content":"x","reasoning":"r"}}],
            "usage":{"prompt_tokens":10,"completion_tokens":3,"cost":0.0012}}"#;
        let c = read_completion(&read_body(200, body).unwrap()).unwrap();
        assert_eq!(
            (c.prompt_tokens, c.completion_tokens, c.cost),
            (10, 3, 0.0012)
        );
        assert_eq!(c.reasoning.as_deref(), Some("r"));
    }

    #[test]
    fn only_playable_models_are_kept() {
        let model = |id: &str, params: &str, output: &str, endpoint: &str| -> Model {
            serde_json::from_str(&format!(
                r#"{{"id":"{id}","name":"n","supported_parameters":[{params}],
                    "architecture":{{"output_modalities":[{output}]}},"endpoints":["{endpoint}"]}}"#
            ))
            .unwrap()
        };
        let ok = r#""structured_outputs","max_tokens""#;
        let chat = "/api/v1/chat/completions";
        assert!(model("a/b", ok, r#""text""#, chat).can_play());
        assert!(!model("a/b", r#""max_tokens""#, r#""text""#, chat).can_play());
        assert!(!model("a/b", ok, r#""text","image""#, chat).can_play());
        assert!(!model("a/b:batch", ok, r#""text""#, "/api/v1/batches").can_play());
        assert!(!model("openrouter/free", ok, r#""text""#, chat).can_play());
        let bare: Model = serde_json::from_str(r#"{"id":"a","name":"n"}"#).unwrap();
        assert!(!bare.can_play());
    }

    #[test]
    fn errors_are_detected_even_with_status_200() {
        for (status, body) in [
            (200, r#"{"error":{"code":502,"message":"down"}}"#),
            (200, r#"{"choices":[{"error":{"message":"down"}}]}"#),
            (429, r#"{"error":{"code":429,"message":"quota"}}"#),
            (502, "<html>"),
        ] {
            assert!(read_body(status, body).is_err(), "{status} {body}");
        }
    }
}
