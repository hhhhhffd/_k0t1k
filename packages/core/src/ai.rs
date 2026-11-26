//! Explicit, in-memory text chat transport. Constructing a sender performs no network I/O.
//!
//! Endpoints are complete API URLs. For Gemini this includes the model and
//! `:generateContent`; for other providers the model is sent in the body.
//! Direct requests are non-streaming. Renewable ChatGPT plan credentials are handled by [`openai_oauth`].

pub mod google_oauth;
mod models;
pub mod openai_oauth;
pub use models::ModelInfo;

use std::time::Duration;

use serde::Serialize;
use serde_json::{Value, json};
use thiserror::Error;

const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
pub const SETTINGS_FILE: &str = "k0t1k-ai.json";
pub const OPENAI_IDENTITY_FILE: &str = "k0t1k-ai-openai.json";

pub fn create_openai_host_id() -> String {
    uuid::Uuid::new_v4().urn().to_string()
}

/// Persist a registration identifier, never the account's OAuth tokens.
pub fn write_openai_identity<T: Serialize>(
    paths: &crate::paths::Paths,
    identity: &T,
) -> crate::error::Result<()> {
    crate::settings::write_json_atomic(&paths.root().join(OPENAI_IDENTITY_FILE), identity)
}

/// Atomically persist non-secret AI settings using the shared settings writer.
pub fn write_settings<T: Serialize>(
    paths: &crate::paths::Paths,
    settings: &T,
) -> crate::error::Result<()> {
    crate::settings::write_json_atomic(&paths.root().join(SETTINGS_FILE), settings)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Provider {
    /// `/api/chat`, local without a key or cloud with a bearer API key.
    Ollama,
    /// `/v1/chat/completions`, including OpenAI-compatible services such as Alem.
    OpenAiCompatible,
    /// `/v1/messages` with an Anthropic API key.
    Claude,
    /// `/v1beta/models/{model}:generateContent` with a Gemini API key.
    Gemini,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    System,
    User,
    Assistant,
}

#[derive(Clone, Debug, Serialize)]
pub struct Message {
    pub role: Role,
    pub content: String,
}

pub struct ChatRequest<'a> {
    pub model: &'a str,
    pub messages: &'a [Message],
    /// Required by Claude; ignored by other providers.
    pub max_tokens: u32,
}

#[derive(Debug, Error)]
pub enum ChatError {
    #[error("invalid chat configuration: {0}")]
    Configuration(&'static str),
    #[error("chat transport failed")]
    Transport,
    #[error("chat provider returned HTTP {0}")]
    HttpStatus(u16),
    #[error("chat response exceeds size limit")]
    ResponseTooLarge,
    #[error("invalid or non-text chat response")]
    InvalidResponse,
}

pub struct Sender {
    client: reqwest::Client,
    endpoint: reqwest::Url,
    provider: Provider,
    // Intentionally no Debug or Serialize implementation: keys stay in memory only.
    api_key: Option<String>,
}

impl Sender {
    /// `endpoint` must be HTTPS, except HTTP is allowed for loopback servers.
    /// Redirects are disabled to avoid forwarding credentials to another host.
    pub fn new(
        provider: Provider,
        endpoint: &str,
        api_key: Option<String>,
        timeout: Duration,
    ) -> Result<Self, ChatError> {
        Self::with_proxy(provider, endpoint, api_key, timeout, None)
    }

    /// A configured proxy is used only for remote providers, never for a local daemon.
    pub fn with_proxy(
        provider: Provider,
        endpoint: &str,
        api_key: Option<String>,
        timeout: Duration,
        proxy: Option<reqwest::Proxy>,
    ) -> Result<Self, ChatError> {
        let url = reqwest::Url::parse(endpoint)
            .map_err(|_| ChatError::Configuration("invalid endpoint"))?;
        let host = url.host_str().unwrap_or_default();
        let loopback = host == "localhost"
            || host
                .trim_matches(['[', ']'])
                .parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_loopback());
        if !(url.scheme() == "https" || url.scheme() == "http" && loopback)
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(ChatError::Configuration(
                "endpoint must be HTTPS or loopback HTTP and contain no credentials, query or fragment",
            ));
        }
        if timeout.is_zero() {
            return Err(ChatError::Configuration("timeout must be positive"));
        }
        if api_key.as_deref().is_some_and(str::is_empty)
            || (provider != Provider::Ollama && api_key.is_none())
        {
            return Err(ChatError::Configuration("API key required"));
        }
        let mut builder = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(timeout);
        if loopback {
            builder = builder.no_proxy();
        } else if let Some(proxy) = proxy {
            builder = builder.proxy(proxy);
        }
        if host == "localhost" {
            use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
            builder = builder.resolve_to_addrs(
                "localhost",
                &[
                    SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
                    SocketAddr::from((Ipv6Addr::LOCALHOST, 0)),
                ],
            );
        }
        let client = builder.build().map_err(|_| ChatError::Transport)?;
        Ok(Self {
            client,
            endpoint: url,
            provider,
            api_key,
        })
    }

    /// Sends exactly one non-streaming request; no provider error body is exposed.
    pub async fn send(&self, request: &ChatRequest<'_>) -> Result<String, ChatError> {
        self.send_with_schema(request, None).await
    }

    /// Ollama's local structured-output mode. Other providers keep their normal request format.
    pub async fn send_with_schema(
        &self,
        request: &ChatRequest<'_>,
        schema: Option<&Value>,
    ) -> Result<String, ChatError> {
        let mut body = request_body(self.provider, request)?;
        if self.provider == Provider::Ollama
            && let Some(schema) = schema
        {
            body["format"] = schema.clone();
            body["options"] = json!({"temperature": 0, "num_predict": request.max_tokens});
        }
        let builder = self.client.post(self.endpoint.clone()).json(&body);
        let value = self.json_response(self.auth(builder)).await?;
        response_text(self.provider, &value)
    }

    fn auth(&self, mut builder: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        if let Some(key) = &self.api_key {
            builder = match self.provider {
                Provider::Ollama | Provider::OpenAiCompatible => builder.bearer_auth(key),
                Provider::Claude => builder.header("x-api-key", key),
                Provider::Gemini => builder.header("x-goog-api-key", key),
            };
        }
        if self.provider == Provider::Claude {
            builder = builder.header("anthropic-version", "2023-06-01");
        }
        builder
    }

    async fn json_response(&self, builder: reqwest::RequestBuilder) -> Result<Value, ChatError> {
        let mut response = builder.send().await.map_err(|_| ChatError::Transport)?;
        if !response.status().is_success() {
            return Err(ChatError::HttpStatus(response.status().as_u16()));
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| ChatError::Transport)? {
            if chunk.len() > MAX_RESPONSE_BYTES.saturating_sub(bytes.len()) {
                return Err(ChatError::ResponseTooLarge);
            }
            bytes.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&bytes).map_err(|_| ChatError::InvalidResponse)
    }
}

fn request_body(provider: Provider, request: &ChatRequest<'_>) -> Result<Value, ChatError> {
    if request.model.trim().is_empty() || request.messages.is_empty() {
        return Err(ChatError::Configuration("model and messages are required"));
    }
    let systems: Vec<&str> = request
        .messages
        .iter()
        .filter(|m| m.role == Role::System)
        .map(|m| m.content.as_str())
        .collect();
    let conversation: Vec<&Message> = request
        .messages
        .iter()
        .filter(|m| m.role != Role::System)
        .collect();
    if conversation.is_empty() {
        return Err(ChatError::Configuration(
            "a conversation message is required",
        ));
    }
    Ok(match provider {
        Provider::Ollama => {
            json!({"model": request.model, "messages": request.messages, "stream": false})
        }
        Provider::OpenAiCompatible => {
            json!({"model": request.model, "messages": request.messages, "stream": false})
        }
        Provider::Claude => {
            if request.max_tokens == 0 {
                return Err(ChatError::Configuration("max_tokens must be positive"));
            }
            let mut body = json!({"model": request.model, "messages": conversation, "max_tokens": request.max_tokens});
            if !systems.is_empty() {
                body["system"] = json!(systems.join("\n\n"));
            }
            body
        }
        Provider::Gemini => {
            let contents: Vec<Value> = conversation
                .iter()
                .map(|m| {
                    json!({
                        "role": if m.role == Role::Assistant { "model" } else { "user" },
                        "parts": [{"text": m.content}]
                    })
                })
                .collect();
            let mut body = json!({"contents": contents});
            if !systems.is_empty() {
                body["systemInstruction"] = json!({"parts": [{"text": systems.join("\n\n")}]});
            }
            body
        }
    })
}

fn response_text(provider: Provider, value: &Value) -> Result<String, ChatError> {
    let text = match provider {
        Provider::Ollama => value
            .pointer("/message/content")
            .and_then(Value::as_str)
            .map(str::to_owned),
        Provider::OpenAiCompatible => value
            .pointer("/choices/0/message/content")
            .and_then(Value::as_str)
            .map(str::to_owned),
        Provider::Claude => text_parts(value.get("content"), |part| {
            (part.get("type")?.as_str()? == "text")
                .then(|| part.get("text")?.as_str())
                .flatten()
        }),
        Provider::Gemini => text_parts(value.pointer("/candidates/0/content/parts"), |part| {
            part.get("text")?.as_str()
        }),
    };
    text.filter(|s| !s.is_empty())
        .ok_or(ChatError::InvalidResponse)
}

fn text_parts<'a>(
    value: Option<&'a Value>,
    get_text: impl Fn(&'a Value) -> Option<&'a str>,
) -> Option<String> {
    let parts = value?.as_array()?;
    let text: String = parts.iter().filter_map(get_text).collect();
    (!text.is_empty()).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn provider_fixtures() {
        let messages = vec![
            Message {
                role: Role::System,
                content: "rules".into(),
            },
            Message {
                role: Role::User,
                content: "hello".into(),
            },
            Message {
                role: Role::Assistant,
                content: "hi".into(),
            },
        ];
        let request = ChatRequest {
            model: "test",
            messages: &messages,
            max_tokens: 100,
        };
        let ollama = request_body(Provider::Ollama, &request).unwrap();
        assert_eq!(ollama["stream"], false);
        assert_eq!(ollama["messages"][0]["role"], "system");
        let openai = request_body(Provider::OpenAiCompatible, &request).unwrap();
        assert_eq!(openai["messages"][2]["role"], "assistant");
        let claude = request_body(Provider::Claude, &request).unwrap();
        assert_eq!(claude["system"], "rules");
        assert_eq!(claude["messages"][0]["role"], "user");
        assert_eq!(claude["max_tokens"], 100);
        let gemini = request_body(Provider::Gemini, &request).unwrap();
        assert_eq!(gemini["systemInstruction"]["parts"][0]["text"], "rules");
        assert_eq!(gemini["contents"][1]["role"], "model");
        for (provider, response) in [
            (Provider::Ollama, json!({"message":{"content":"answer"}})),
            (
                Provider::OpenAiCompatible,
                json!({"choices":[{"message":{"content":"answer"}}]}),
            ),
            (
                Provider::Claude,
                json!({"content":[{"type":"text","text":"ans"},{"type":"text","text":"wer"}]}),
            ),
            (
                Provider::Gemini,
                json!({"candidates":[{"content":{"parts":[{"text":"answer"}]}}]}),
            ),
        ] {
            assert_eq!(response_text(provider, &response).unwrap(), "answer");
            assert!(response_text(provider, &json!({})).is_err());
        }
    }

    #[test]
    fn rejects_unsafe_endpoints_and_missing_keys() {
        let timeout = Duration::from_secs(1);
        assert!(
            Sender::new(
                Provider::Ollama,
                "http://example.com/api/chat",
                None,
                timeout
            )
            .is_err()
        );
        assert!(
            Sender::new(
                Provider::Ollama,
                "https://example.com/api?key=secret",
                None,
                timeout
            )
            .is_err()
        );
        assert!(Sender::new(Provider::Gemini, "https://example.com", None, timeout).is_err());
        assert!(
            Sender::new(
                Provider::Ollama,
                "http://127.0.0.1:11434/api/chat",
                None,
                timeout
            )
            .is_ok()
        );
    }

    #[tokio::test]
    async fn remote_models_use_the_launcher_proxy() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy =
            reqwest::Proxy::all(format!("http://{}", listener.local_addr().unwrap())).unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut headers = String::new();
            tokio::io::AsyncBufReadExt::read_line(
                &mut tokio::io::BufReader::new(&mut socket),
                &mut headers,
            )
            .await
            .unwrap();
            assert_eq!(headers, "CONNECT provider.invalid:443 HTTP/1.1\r\n");
            socket
                .write_all(b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\n\r\n")
                .await
                .unwrap();
        });
        let sender = Sender::with_proxy(
            Provider::Ollama,
            "https://provider.invalid/api/chat",
            None,
            Duration::from_secs(3),
            Some(proxy),
        )
        .unwrap();
        assert!(sender.list_models().await.is_err());
        tokio::time::timeout(Duration::from_secs(3), server)
            .await
            .unwrap()
            .unwrap();
    }

    #[tokio::test]
    async fn loopback_chat_stays_direct_even_with_a_launcher_proxy() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!(
            "http://{}/v1/chat/completions",
            listener.local_addr().unwrap()
        );
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut data = Vec::new();
            let mut buf = [0; 4096];
            loop {
                let n = socket.read(&mut buf).await.unwrap();
                assert_ne!(n, 0);
                data.extend_from_slice(&buf[..n]);
                if let Some(end) = data.windows(4).position(|w| w == b"\r\n\r\n") {
                    let headers = String::from_utf8_lossy(&data[..end]);
                    let len: usize = headers
                        .lines()
                        .find_map(|line| {
                            line.to_ascii_lowercase()
                                .strip_prefix("content-length: ")
                                .map(str::to_owned)
                        })
                        .unwrap()
                        .parse()
                        .unwrap();
                    if data.len() >= end + 4 + len {
                        break;
                    }
                }
            }
            let text = String::from_utf8(data).unwrap();
            assert!(
                text.to_ascii_lowercase()
                    .contains("authorization: bearer secret")
            );
            assert!(text.contains("\"stream\":false"));
            let body = r#"{"choices":[{"message":{"content":"ok"}}]}"#;
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            socket.write_all(response.as_bytes()).await.unwrap();
        });
        let sender = Sender::with_proxy(
            Provider::OpenAiCompatible,
            &endpoint,
            Some("secret".into()),
            Duration::from_secs(3),
            Some(reqwest::Proxy::all("http://127.0.0.1:1").unwrap()),
        )
        .unwrap();
        let messages = [Message {
            role: Role::User,
            content: "hello".into(),
        }];
        let answer = sender
            .send(&ChatRequest {
                model: "model",
                messages: &messages,
                max_tokens: 100,
            })
            .await
            .unwrap();
        assert_eq!(answer, "ok");
        server.await.unwrap();
    }
}
