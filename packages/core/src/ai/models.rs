use std::collections::HashSet;

use serde::Serialize;
use serde_json::Value;

use super::{ChatError, Provider, Sender};

const MAX_MODELS: usize = 10_000;
const MAX_PAGES: usize = 20;
const MAX_FIELD_LEN: usize = 1024;

/// A model identifier and the provider's optional human-readable name.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ModelInfo {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
}

impl Sender {
    /// Lists models from the configured provider without following redirects.
    pub async fn list_models(&self) -> Result<Vec<ModelInfo>, ChatError> {
        let url = listing_url(self.provider, &self.endpoint)?;
        let mut models = Vec::new();
        let mut ids = HashSet::new();
        let mut tokens = HashSet::new();
        let mut token: Option<String> = None;
        for _ in 0..MAX_PAGES {
            let mut request = self.client.get(url.clone());
            if self.provider == Provider::GeminiVertex {
                // Publisher models have no resource project in their URL, so pass the saved quota project.
                let project = self
                    .endpoint
                    .path_segments()
                    .and_then(|mut parts| parts.nth(2))
                    .ok_or(ChatError::Configuration("Vertex project required"))?;
                request = request.header("x-goog-user-project", project);
            }
            if let Some(token) = &token {
                let parameter = match self.provider {
                    Provider::Claude => "after_id",
                    Provider::Gemini | Provider::GeminiVertex => "pageToken",
                    _ => return Err(ChatError::InvalidResponse),
                };
                request = request.query(&[(parameter, token)]);
            }
            let value = self.json_response(self.auth(request)).await?;
            let next = parse_page(
                self.provider,
                &value,
                self.api_key.as_deref(),
                &mut models,
                &mut ids,
            )?;
            match next {
                None => return Ok(models),
                Some(next) if tokens.insert(next.clone()) => token = Some(next),
                Some(_) => return Err(ChatError::InvalidResponse),
            }
        }
        Err(ChatError::ResponseTooLarge)
    }
}

fn listing_url(provider: Provider, endpoint: &reqwest::Url) -> Result<reqwest::Url, ChatError> {
    let path = endpoint.path();
    let listing = match provider {
        Provider::OpenAiCompatible => path
            .strip_suffix("/chat/completions")
            .map(|base| format!("{base}/models")),
        Provider::Claude => path
            .strip_suffix("/messages")
            .map(|base| format!("{base}/models")),
        Provider::Ollama => path
            .strip_suffix("/api/chat")
            .map(|base| format!("{base}/api/tags")),
        Provider::Gemini => path.rsplit_once("/models/").and_then(|(base, model)| {
            (model.ends_with(":generateContent") && !model.contains('/'))
                .then(|| format!("{base}/models"))
        }),
        Provider::GeminiVertex => vertex_publisher_route(endpoint),
    }
    .ok_or(ChatError::Configuration(
        "unrecognized model listing endpoint",
    ))?;
    let mut url = endpoint.clone();
    url.set_path(&listing);
    Ok(url)
}

fn vertex_publisher_route(endpoint: &reqwest::Url) -> Option<String> {
    // Model Garden is a publisher resource, not an endpoint under projects/{project}.
    let parts: Vec<_> = endpoint.path_segments()?.collect();
    let [
        "v1",
        "projects",
        project,
        "locations",
        location,
        "publishers",
        "google",
        "models",
        action,
    ] = parts.as_slice()
    else {
        return None;
    };
    let host = if *location == "global" {
        "aiplatform.googleapis.com".to_owned()
    } else {
        format!("{location}-aiplatform.googleapis.com")
    };
    (endpoint.scheme() == "https"
        && endpoint.port_or_known_default() == Some(443)
        && endpoint.host_str() == Some(host.as_str())
        && !project.is_empty()
        && !location.is_empty()
        && action.ends_with(":generateContent"))
    .then(|| "/v1beta1/publishers/google/models".to_owned())
}

fn safe_field<'a>(value: &'a str, key: Option<&str>) -> Result<&'a str, ChatError> {
    if value.trim().is_empty()
        || value.len() > MAX_FIELD_LEN
        || value.chars().any(char::is_control)
        || key.is_some_and(|key| !key.is_empty() && value.contains(key))
    {
        return Err(ChatError::InvalidResponse);
    }
    Ok(value)
}

fn parse_page(
    provider: Provider,
    value: &Value,
    key: Option<&str>,
    models: &mut Vec<ModelInfo>,
    ids: &mut HashSet<String>,
) -> Result<Option<String>, ChatError> {
    let field = match provider {
        Provider::OpenAiCompatible | Provider::Claude => "data",
        Provider::Ollama | Provider::Gemini => "models",
        Provider::GeminiVertex => "publisherModels",
    };
    // Google repeated fields and Ollama may omit the array when the catalog is empty.
    let empty = Vec::new();
    let entries = match value.get(field) {
        Some(value) => value.as_array().ok_or(ChatError::InvalidResponse)?,
        None if value.is_object()
            && matches!(
                provider,
                Provider::Gemini | Provider::GeminiVertex | Provider::Ollama
            ) =>
        {
            &empty
        }
        None => return Err(ChatError::InvalidResponse),
    };
    if entries.len() > MAX_MODELS {
        return Err(ChatError::ResponseTooLarge);
    }
    let mut entries: Vec<_> = entries.iter().collect();
    if provider == Provider::OpenAiCompatible {
        entries
            .sort_by_key(|entry| std::cmp::Reverse(entry.get("created").and_then(Value::as_u64)));
    }
    for entry in entries {
        if provider == Provider::Claude
            && (entry.get("lifecycle").and_then(Value::as_str) == Some("retired")
                || entry.pointer("/lifecycle/status").and_then(Value::as_str) == Some("retired"))
        {
            continue;
        }
        if provider == Provider::Gemini {
            let methods = entry
                .get("supportedGenerationMethods")
                .and_then(Value::as_array)
                .ok_or(ChatError::InvalidResponse)?;
            if !methods
                .iter()
                .any(|method| method.as_str() == Some("generateContent"))
            {
                continue;
            }
        }
        let id_field = if matches!(
            provider,
            Provider::Ollama | Provider::Gemini | Provider::GeminiVertex
        ) {
            "name"
        } else {
            "id"
        };
        let raw_id = entry
            .get(id_field)
            .and_then(Value::as_str)
            .ok_or(ChatError::InvalidResponse)?;
        let id = match provider {
            Provider::Gemini => raw_id
                .strip_prefix("models/")
                .ok_or(ChatError::InvalidResponse)?,
            Provider::GeminiVertex => {
                let Some(name) = raw_id.strip_prefix("publishers/google/models/") else {
                    continue;
                };
                let name = name.split('@').next().unwrap_or_default();
                // The publisher catalog also contains foundation and embedding models that are not chat models.
                if !name.starts_with("gemini-")
                    || name.starts_with("gemini-embedding")
                    || !name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
                {
                    continue;
                }
                name
            }
            _ => raw_id,
        };
        let id = safe_field(id, key)?;
        let display = match entry.get(
            if matches!(provider, Provider::Gemini | Provider::GeminiVertex) {
                "displayName"
            } else {
                "display_name"
            },
        ) {
            None | Some(Value::Null) => None,
            Some(value) => {
                Some(safe_field(value.as_str().ok_or(ChatError::InvalidResponse)?, key)?.to_owned())
            }
        };
        if ids.insert(id.to_owned()) {
            if models.len() == MAX_MODELS {
                return Err(ChatError::ResponseTooLarge);
            }
            models.push(ModelInfo {
                id: id.to_owned(),
                display_name: display,
            });
        }
    }
    let next = match provider {
        Provider::Claude => match value.get("has_more") {
            Some(Value::Bool(false)) => None,
            Some(Value::Bool(true)) => Some(
                value
                    .get("last_id")
                    .and_then(Value::as_str)
                    .ok_or(ChatError::InvalidResponse)?,
            ),
            _ => return Err(ChatError::InvalidResponse),
        },
        Provider::Gemini | Provider::GeminiVertex => match value.get("nextPageToken") {
            None | Some(Value::Null) => None,
            Some(Value::String(token)) if token.is_empty() => None,
            Some(Value::String(token)) => Some(token.as_str()),
            _ => return Err(ChatError::InvalidResponse),
        },
        _ => None,
    };
    next.map(|token| safe_field(token, key).map(str::to_owned))
        .transpose()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn routes_and_fixtures() {
        for (provider, path, expected) in [
            (
                Provider::OpenAiCompatible,
                "/prefix/v1/chat/completions",
                "/prefix/v1/models",
            ),
            (Provider::Claude, "/prefix/v1/messages", "/prefix/v1/models"),
            (Provider::Ollama, "/prefix/api/chat", "/prefix/api/tags"),
            (
                Provider::Gemini,
                "/v1beta/models/{model}:generateContent",
                "/v1beta/models",
            ),
        ] {
            let url = reqwest::Url::parse(&format!("https://example.org{path}")).unwrap();
            assert_eq!(
                listing_url(provider, &url).unwrap().as_str(),
                format!("https://example.org{expected}")
            );
        }
        let url = reqwest::Url::parse("https://example.org/unknown").unwrap();
        assert!(listing_url(Provider::OpenAiCompatible, &url).is_err());
        assert!(listing_url(Provider::GeminiVertex, &url).is_err());
        let mut models = vec![];
        let mut ids = HashSet::new();
        parse_page(Provider::Gemini, &json!({"models":[
            {"name":"models/a", "displayName":"Alpha", "supportedGenerationMethods":["generateContent"]},
            {"name":"models/a", "supportedGenerationMethods":["generateContent"]},
            {"name":"models/b", "supportedGenerationMethods":["embedContent"]}
        ]}), Some("secret"), &mut models, &mut ids).unwrap();
        assert_eq!(
            models,
            vec![ModelInfo {
                id: "a".into(),
                display_name: Some("Alpha".into())
            }]
        );
        assert_eq!(
            serde_json::to_value(&models[0]).unwrap(),
            json!({"id":"a", "displayName":"Alpha"})
        );
        for value in [
            json!({}),
            json!({"data":[{"id":"secret"}]}),
            json!({"data":[{"id":"a","display_name":"secret leak"}]}),
            json!({"data":"bad"}),
        ] {
            assert!(
                parse_page(
                    Provider::OpenAiCompatible,
                    &value,
                    Some("secret"),
                    &mut vec![],
                    &mut HashSet::new()
                )
                .is_err()
            );
        }
    }

    #[test]
    fn openai_models_with_known_creation_dates_come_first() {
        let mut models = vec![];
        parse_page(
            Provider::OpenAiCompatible,
            &json!({"data":[
                {"id":"unknown"}, {"id":"older", "created":1}, {"id":"newer", "created":2}
            ]}),
            None,
            &mut models,
            &mut HashSet::new(),
        )
        .unwrap();
        assert_eq!(
            models
                .iter()
                .map(|model| model.id.as_str())
                .collect::<Vec<_>>(),
            ["newer", "older", "unknown"]
        );
    }

    #[test]
    fn vertex_catalog_uses_google_origin_and_lists_gemini_aliases() {
        let endpoint = reqwest::Url::parse("https://us-central1-aiplatform.googleapis.com/v1/projects/my-project/locations/us-central1/publishers/google/models/{model}:generateContent").unwrap();
        let listing = listing_url(Provider::GeminiVertex, &endpoint).unwrap();
        assert_eq!(
            listing.as_str(),
            "https://us-central1-aiplatform.googleapis.com/v1beta1/publishers/google/models"
        );
        for other in [
            endpoint.as_str().replace(".com/", ".com.evil.example/"),
            endpoint
                .as_str()
                .replace("/locations/us-central1/", "/locations/global/"),
        ] {
            assert!(
                listing_url(
                    Provider::GeminiVertex,
                    &reqwest::Url::parse(&other).unwrap()
                )
                .is_err()
            );
        }
        let mut models = vec![];
        let token = parse_page(
            Provider::GeminiVertex,
            &json!({"publisherModels":[
            {"name":"publishers/google/models/gemini-fixture@001"},
            {"name":"publishers/google/models/gemini-fixture@002"},
            {"name":"publishers/google/models/gemini-embedding-fixture"},
            {"name":"publishers/google/models/imagen-fixture"}
        ],"nextPageToken":"more"}),
            None,
            &mut models,
            &mut HashSet::new(),
        )
        .unwrap();
        assert_eq!(token.as_deref(), Some("more"));
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].id, "gemini-fixture");
    }

    #[tokio::test]
    async fn requests_use_provider_auth_and_paginate() {
        for (provider, path, expected_path, expected_headers, bodies) in [
            (
                Provider::OpenAiCompatible,
                "/v1/chat/completions",
                "/v1/models",
                vec!["authorization: bearer secret"],
                vec![r#"{"data":[{"id":"anything"}]}"#],
            ),
            (
                Provider::Ollama,
                "/api/chat",
                "/api/tags",
                vec!["authorization: bearer secret"],
                vec![r#"{"models":[{"name":"local"}]}"#],
            ),
            (
                Provider::Claude,
                "/v1/messages",
                "/v1/models",
                vec!["x-api-key: secret", "anthropic-version: 2023-06-01"],
                vec![
                    r#"{"data":[{"id":"a"}],"has_more":true,"last_id":"a"}"#,
                    r#"{"data":[{"id":"b"}],"has_more":false}"#,
                ],
            ),
            (
                Provider::Gemini,
                "/v1beta/models/test:generateContent",
                "/v1beta/models",
                vec!["x-goog-api-key: secret"],
                vec![
                    r#"{"models":[{"name":"models/a","supportedGenerationMethods":["generateContent"]}],"nextPageToken":"next token"}"#,
                    r#"{"models":[{"name":"models/b","supportedGenerationMethods":["generateContent"]}]}"#,
                ],
            ),
        ] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let endpoint = format!("http://{}{path}", listener.local_addr().unwrap());
            let server = tokio::spawn(async move {
                for (index, body) in bodies.iter().enumerate() {
                    let (mut socket, _) = listener.accept().await.unwrap();
                    let mut data = vec![0; 8192];
                    let count = socket.read(&mut data).await.unwrap();
                    let request = String::from_utf8_lossy(&data[..count]).to_lowercase();
                    assert!(request.starts_with(&format!("get {expected_path}")));
                    for header in &expected_headers {
                        assert!(request.contains(header));
                    }
                    if index == 1 {
                        assert!(request.contains(if provider == Provider::Claude {
                            "?after_id=a"
                        } else {
                            "?pagetoken=next+token"
                        }));
                    }
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    socket.write_all(response.as_bytes()).await.unwrap();
                }
            });
            let sender = Sender::new(
                provider,
                &endpoint,
                Some("secret".into()),
                Duration::from_secs(3),
            )
            .unwrap();
            let models = sender.list_models().await.unwrap();
            assert_eq!(
                models.len(),
                if matches!(provider, Provider::Claude | Provider::Gemini) {
                    2
                } else {
                    1
                }
            );
            server.await.unwrap();
        }
    }
}
