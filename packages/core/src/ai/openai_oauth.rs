//! Sign in with ChatGPT for the direct Responses API preview.
//!
//! The caller must bind the loopback listener before opening `auth_url`, and
//! keep the returned credentials in memory. Refresh and persistence are not
//! implemented; a new sign-in is required after expiration.

use std::collections::HashSet;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use ring::{
    rand::{SecureRandom, SystemRandom},
    signature,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::{ChatRequest, ModelInfo, Role};

const AUTH: &str = "https://auth.openai.com/api/accounts/authorize";
const TOKEN: &str = "https://auth.openai.com/api/accounts/oauth/token";
const JWKS: &str = "https://auth.openai.com/.well-known/jwks.json";
const RESOURCE: &str = "https://api.openai.com/v1";
const RESPONSES: &str = "https://api.openai.com/v1/responses";
const SCOPE: &str = "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct";
const LIMIT: usize = 4 * 1024 * 1024;

// Deliberately not Debug or Serialize: these values contain secrets.
pub struct Authorization {
    url: String,
    redirect: String,
    state: String,
    nonce: String,
    verifier: String,
    client_id: Option<String>,
}

pub struct AccessToken {
    pub access_token: String,
    pub expires_in: u64,
    pub client_id: String,
    pub subject: String,
}

fn random() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| "secure random generation failed")?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 512
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        && id != "dynamic_agent_client"
}

impl Authorization {
    pub fn new(host_id: &str, client_id: Option<&str>, port: u16) -> Result<Self, String> {
        if !valid_id(host_id) || client_id.is_some_and(|id| !valid_id(id)) || port == 0 {
            return Err("invalid host, client ID, or loopback port".into());
        }
        let state = random()?;
        let nonce = random()?;
        let verifier = random()?;
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        let redirect = format!("http://127.0.0.1:{port}/auth/callback");
        let mut url = reqwest::Url::parse(AUTH).map_err(|_| "invalid authorization endpoint")?;
        {
            let mut q = url.query_pairs_mut();
            q.append_pair("client_id", client_id.unwrap_or("dynamic_agent_client"));
            if client_id.is_none() {
                q.append_pair("agent_name_hint", "k0t1k Launcher");
            }
            q.append_pair("ext_agent_host_id", host_id)
                .append_pair("response_type", "code")
                .append_pair("redirect_uri", &redirect)
                .append_pair("scope", SCOPE)
                .append_pair("resource", RESOURCE)
                .append_pair("state", &state)
                .append_pair("nonce", &nonce)
                .append_pair("code_challenge_method", "S256")
                .append_pair("code_challenge", &challenge);
        }
        Ok(Self {
            url: url.into(),
            redirect,
            state,
            nonce,
            verifier,
            client_id: client_id.map(str::to_owned),
        })
    }

    pub fn auth_url(&self) -> &str {
        &self.url
    }

    /// Checks the callback origin, path and state without consuming this attempt.
    /// OAuth error callbacks can pass this check and are rejected by exchange.
    pub fn validate_callback(&self, callback_url: &str) -> Result<(), String> {
        let callback = reqwest::Url::parse(callback_url).map_err(|_| "invalid callback")?;
        let mut base = callback.clone();
        base.set_query(None);
        if base.as_str() != self.redirect || callback.fragment().is_some() {
            return Err("invalid callback origin or path".into());
        }
        let states: Vec<_> = callback
            .query_pairs()
            .filter(|(key, _)| key == "state")
            .map(|(_, value)| value.into_owned())
            .collect();
        if states.len() != 1 || states[0] != self.state {
            return Err("state mismatch".into());
        }
        Ok(())
    }

    pub async fn exchange_callback(
        self,
        callback_url: &str,
        expected_subject: Option<&str>,
        proxy: Option<reqwest::Proxy>,
    ) -> Result<AccessToken, String> {
        self.validate_callback(callback_url)?;
        let callback = reqwest::Url::parse(callback_url).map_err(|_| "invalid callback")?;
        let mut base = callback.clone();
        base.set_query(None);
        if base.as_str() != self.redirect || callback.fragment().is_some() {
            return Err("invalid callback origin or path".into());
        }
        let mut state = None;
        let mut code = None;
        let mut client_id = None;
        let mut error = None;
        for (key, value) in callback.query_pairs() {
            let slot = match key.as_ref() {
                "state" => &mut state,
                "code" => &mut code,
                "client_id" => &mut client_id,
                "error" => &mut error,
                _ => continue,
            };
            if slot.replace(value.into_owned()).is_some() {
                return Err("duplicate callback parameter".into());
            }
        }
        if state.as_deref() != Some(&self.state) || error.is_some() {
            return Err("authorization failed or state mismatch".into());
        }
        let code = code
            .filter(|s| !s.is_empty() && s.len() <= 4096)
            .ok_or("missing authorization code")?;
        let issued = match (self.client_id, client_id) {
            (Some(expected), Some(actual)) if expected == actual => expected,
            (Some(expected), None) => expected,
            (None, Some(actual)) if valid_id(&actual) => actual,
            _ => return Err("invalid callback client ID".into()),
        };
        let client = client(proxy)?;
        let value = json_response(client.post(TOKEN).form(&[
            ("grant_type", "authorization_code"),
            ("client_id", &issued),
            ("code", &code),
            ("code_verifier", &self.verifier),
            ("redirect_uri", &self.redirect),
            ("resource", RESOURCE),
        ]))
        .await?;
        let access_token = string(&value, "access_token")?;
        let id_token = string(&value, "id_token")?;
        if !string(&value, "token_type")?.eq_ignore_ascii_case("bearer")
            || !string(&value, "scope")?
                .split_whitespace()
                .any(|s| s == "chatgpt.tokens.use.direct")
        {
            return Err("required token type or scope missing".into());
        }
        let expires_in = value
            .get("expires_in")
            .and_then(Value::as_u64)
            .filter(|n| *n > 0)
            .ok_or("invalid token expiration")?;
        let jwks = json_response(client.get(JWKS)).await?;
        let subject = verify_id_token(id_token, &jwks, &issued, &self.nonce)?;
        if expected_subject.is_some_and(|expected| expected != subject) {
            return Err("account subject mismatch".into());
        }
        Ok(AccessToken {
            access_token: access_token.to_owned(),
            expires_in,
            client_id: issued,
            subject,
        })
    }
}

fn client(proxy: Option<reqwest::Proxy>) -> Result<reqwest::Client, String> {
    let mut builder = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(90));
    if let Some(proxy) = proxy {
        builder = builder.proxy(proxy);
    }
    builder
        .build()
        .map_err(|_| "HTTP client initialization failed".into())
}

async fn bytes_response(builder: reqwest::RequestBuilder) -> Result<Vec<u8>, String> {
    let mut response = builder.send().await.map_err(|_| "network request failed")?;
    if !response.status().is_success() {
        return Err(format!("HTTP {}", response.status().as_u16()));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "network response failed")?
    {
        if chunk.len() > LIMIT.saturating_sub(bytes.len()) {
            return Err("response exceeds size limit".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

async fn json_response(builder: reqwest::RequestBuilder) -> Result<Value, String> {
    serde_json::from_slice(&bytes_response(builder).await?)
        .map_err(|_| "invalid JSON response".into())
}

fn string<'a>(value: &'a Value, field: &str) -> Result<&'a str, String> {
    value
        .get(field)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("missing or invalid {field}"))
}

fn verify_id_token(
    token: &str,
    jwks: &Value,
    client_id: &str,
    nonce: &str,
) -> Result<String, String> {
    let mut parts = token.split('.');
    let (Some(header), Some(payload), Some(sig), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err("invalid ID token".into());
    };
    let decode = |s| {
        URL_SAFE_NO_PAD
            .decode(s)
            .map_err(|_| "invalid ID token encoding")
    };
    let header_value: Value =
        serde_json::from_slice(&decode(header)?).map_err(|_| "invalid ID token header")?;
    if string(&header_value, "alg")? != "RS256" {
        return Err("unsupported ID token algorithm".into());
    }
    let kid = string(&header_value, "kid")?;
    let keys = jwks
        .get("keys")
        .and_then(Value::as_array)
        .ok_or("invalid JWKS")?;
    let matching: Vec<_> = keys
        .iter()
        .filter(|k| {
            k.get("kid").and_then(Value::as_str) == Some(kid)
                && k.get("kty").and_then(Value::as_str) == Some("RSA")
                && k.get("use")
                    .and_then(Value::as_str)
                    .is_none_or(|u| u == "sig")
                && k.get("alg")
                    .and_then(Value::as_str)
                    .is_none_or(|a| a == "RS256")
        })
        .collect();
    if matching.len() != 1 {
        return Err("invalid signing key".into());
    }
    let key = matching[0];
    let n = decode(string(key, "n")?)?;
    let e = decode(string(key, "e")?)?;
    signature::RsaPublicKeyComponents { n: &n, e: &e }
        .verify(
            &signature::RSA_PKCS1_2048_8192_SHA256,
            format!("{header}.{payload}").as_bytes(),
            &decode(sig)?,
        )
        .map_err(|_| "invalid ID token signature")?;
    let claims: Value =
        serde_json::from_slice(&decode(payload)?).map_err(|_| "invalid ID token claims")?;
    let audience = claims.get("aud").ok_or("missing audience")?;
    let aud_ok = audience.as_str() == Some(client_id)
        || audience
            .as_array()
            .is_some_and(|a| a.iter().any(|v| v.as_str() == Some(client_id)));
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| "invalid system clock")?
        .as_secs();
    if string(&claims, "iss")? != "https://auth.openai.com"
        || !aud_ok
        || string(&claims, "nonce")? != nonce
        || claims
            .get("exp")
            .and_then(Value::as_u64)
            .is_none_or(|exp| exp <= now)
    {
        return Err("invalid ID token claims".into());
    }
    if audience.as_array().is_some_and(|a| a.len() > 1)
        && claims.get("azp").and_then(Value::as_str) != Some(client_id)
    {
        return Err("invalid authorized party".into());
    }
    Ok(string(&claims, "sub")?.to_owned())
}

/// Lists models available to the signed-in ChatGPT account.
pub async fn list_models(
    token: &AccessToken,
    proxy: Option<reqwest::Proxy>,
) -> Result<Vec<ModelInfo>, String> {
    if token.access_token.is_empty() {
        return Err("invalid access token".into());
    }
    let value = json_response(
        client(proxy)?
            .get("https://api.openai.com/v1/models")
            .bearer_auth(&token.access_token),
    )
    .await?;
    parse_models(&value, &token.access_token)
}

fn parse_models(value: &Value, token: &str) -> Result<Vec<ModelInfo>, String> {
    let entries = value
        .get("models")
        .and_then(Value::as_array)
        .ok_or("invalid models response")?;
    if entries.len() > 10_000 {
        return Err("too many models".into());
    }
    let safe = |s: &str| {
        !s.trim().is_empty()
            && s.len() <= 1024
            && !s.chars().any(char::is_control)
            && (token.is_empty() || !s.contains(token))
    };
    let mut ids = HashSet::new();
    let mut models = Vec::new();
    for entry in entries {
        if entry.get("visibility").and_then(Value::as_str) != Some("list") {
            continue;
        }
        let id = string(entry, "slug")?;
        if !safe(id) {
            return Err("invalid model identifier".into());
        }
        let display_name = match entry.get("display_name") {
            None | Some(Value::Null) => None,
            Some(Value::String(name)) if safe(name) => Some(name.clone()),
            _ => return Err("invalid model display name".into()),
        };
        if ids.insert(id.to_owned()) {
            models.push(ModelInfo {
                id: id.to_owned(),
                display_name,
            });
        }
    }
    Ok(models)
}

/// Sends a text-only, stateless Responses request. No tools are enabled.
pub async fn send(
    token: &AccessToken,
    request: &ChatRequest<'_>,
    proxy: Option<reqwest::Proxy>,
) -> Result<String, String> {
    if request.model.trim().is_empty()
        || request.messages.is_empty()
        || token.access_token.is_empty()
    {
        return Err("invalid chat request".into());
    }
    let instructions = request
        .messages
        .iter()
        .filter(|m| m.role == Role::System)
        .map(|m| m.content.as_str())
        .collect::<Vec<_>>()
        .join("\n\n");
    let input: Vec<_> = request.messages.iter().filter(|m| m.role != Role::System).map(|m| json!({"role": if m.role == Role::Assistant { "assistant" } else { "user" }, "content": m.content})).collect();
    if input.is_empty() {
        return Err("a conversation message is required".into());
    }
    let mut body = json!({"model": request.model, "input": input, "store": false, "stream": true});
    if !instructions.is_empty() {
        body["instructions"] = json!(instructions);
    }
    let response = client(proxy)?
        .post(RESPONSES)
        .bearer_auth(&token.access_token)
        .json(&body)
        .send()
        .await
        .map_err(|_| "network request failed")?;
    read_sse(response).await
}

async fn read_sse(mut response: reqwest::Response) -> Result<String, String> {
    if !response.status().is_success() {
        return Err(format!("HTTP {}", response.status().as_u16()));
    }
    let mut pending = Vec::new();
    let mut total = 0usize;
    let mut line_start = 0usize;
    let mut scan_pos = 0usize;
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "network response failed")?
    {
        total = total
            .checked_add(chunk.len())
            .filter(|n| *n <= LIMIT)
            .ok_or("response exceeds size limit")?;
        pending.extend_from_slice(&chunk);
        let mut i = scan_pos;
        while i < pending.len() {
            if pending[i] == b'\n' {
                let line = &pending[line_start..i];
                if line.is_empty() || line == b"\r" {
                    if let Some(text) = parse_event(&pending[..i + 1])? {
                        return Ok(text);
                    }
                    pending.drain(..i + 1);
                    i = 0;
                    line_start = 0;
                    continue;
                }
                line_start = i + 1;
            }
            i += 1;
        }
        scan_pos = i;
    }
    Err("missing completed event".into())
}

fn parse_event(bytes: &[u8]) -> Result<Option<String>, String> {
    let text = std::str::from_utf8(bytes).map_err(|_| "invalid event stream")?;
    let data = text
        .lines()
        .filter_map(|line| {
            line.strip_prefix("data:")
                .map(|s| s.strip_prefix(' ').unwrap_or(s))
        })
        .collect::<Vec<_>>()
        .join("\n");
    if data.is_empty() || data == "[DONE]" {
        return Ok(None);
    }
    let value: Value = serde_json::from_str(&data).map_err(|_| "invalid event JSON")?;
    let event_type = value.get("type").and_then(Value::as_str);
    if matches!(
        event_type,
        Some("response.failed" | "response.incomplete" | "error")
    ) {
        return Err("response failed or incomplete".into());
    }
    if event_type == Some("response.completed") {
        let response = value.get("response").ok_or("missing response")?;
        if response.get("status").and_then(Value::as_str) != Some("completed") {
            return Err("response not completed".into());
        }
        let output = response
            .get("output")
            .and_then(Value::as_array)
            .ok_or("missing response output")?;
        if output.len() > 64 {
            return Err("too many response outputs".into());
        }
        let mut text = String::new();
        for item in output {
            match item.get("type").and_then(Value::as_str) {
                Some("reasoning") => continue,
                Some("message")
                    if item.get("role").and_then(Value::as_str) == Some("assistant") => {}
                _ => return Err("unexpected response output".into()),
            }
            for part in item
                .get("content")
                .and_then(Value::as_array)
                .ok_or("invalid response content")?
            {
                if part.get("type").and_then(Value::as_str) != Some("output_text") {
                    return Err("unexpected response content".into());
                }
                text.push_str(string(part, "text")?);
            }
        }
        if text.is_empty() {
            return Err("empty response".into());
        }
        return Ok(Some(text));
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn authorization_uses_pkce_and_loopback() {
        let a = Authorization::new("host-id", None, 1455).unwrap();
        let url = reqwest::Url::parse(a.auth_url()).unwrap();
        let params: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
        assert_eq!(params["client_id"], "dynamic_agent_client");
        assert_eq!(
            params["code_challenge"],
            URL_SAFE_NO_PAD.encode(Sha256::digest(a.verifier.as_bytes()))
        );
        assert_eq!(
            params["redirect_uri"],
            "http://127.0.0.1:1455/auth/callback"
        );
    }
    #[test]
    fn validates_callback_without_consuming_attempt() {
        let a = Authorization::new("3812c3d9-f6c2-4fdd-a666-48d20932bb19", None, 1455).unwrap();
        let good = format!(
            "{}?state={}&code=code&client_id=client-id",
            a.redirect, a.state
        );
        assert!(a.validate_callback(&good).is_ok());
        assert!(
            a.validate_callback(&format!("{}&state=other", good))
                .is_err()
        );
        assert!(
            a.validate_callback(&good.replace("127.0.0.1", "localhost"))
                .is_err()
        );
        assert!(
            a.validate_callback(&good.replace(&a.state, "wrong"))
                .is_err()
        );
    }
    #[test]
    fn completed_event_required_and_output_is_text_only() {
        let ok = b"event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"output\":[{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"hello\"}]}]}}\n\n";
        assert_eq!(parse_event(ok).unwrap().as_deref(), Some("hello"));
        assert_eq!(parse_event(b"data: {}\n\n").unwrap(), None);
        assert!(parse_event(b"data: {\"type\":\"response.failed\"}\n\n").is_err());
        assert!(parse_event(b"data: {\"type\":\"response.incomplete\"}\n\n").is_err());
        assert!(parse_event(b"data: {\"type\":\"error\"}\n\n").is_err());
        assert!(parse_event(b"data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"output\":[{\"type\":\"function_call\"}]}}\n\n").is_err());
    }
    #[test]
    fn models_use_visible_slugs_and_safe_labels() {
        let fixture = json!({"models": [
            {"slug":"gpt-one", "display_name":"GPT One", "visibility":"list"},
            {"slug":"hidden", "visibility":"hide"},
            {"slug":"gpt-one", "visibility":"list"},
            {"slug":"gpt-two", "visibility":"list"}
        ]});
        assert_eq!(
            parse_models(&fixture, "secret").unwrap(),
            vec![
                ModelInfo {
                    id: "gpt-one".into(),
                    display_name: Some("GPT One".into())
                },
                ModelInfo {
                    id: "gpt-two".into(),
                    display_name: None
                },
            ]
        );
        assert!(
            parse_models(
                &json!({"models":[{"slug":"secret", "visibility":"list"}]}),
                "secret"
            )
            .is_err()
        );
        assert!(
            parse_models(
                &json!({"models":[{"slug":"ok", "display_name":"secret", "visibility":"list"}]}),
                "secret"
            )
            .is_err()
        );
    }

    #[tokio::test]
    async fn completed_event_returns_before_connection_closes() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0; 2048];
            socket.read(&mut request).await.unwrap();
            socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\ndata: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"output\":[{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"hello\"}]}]}}\r\n").await.unwrap();
            tokio::task::yield_now().await;
            socket.write_all(b"\r\n").await.unwrap();
            std::future::pending::<()>().await;
        });
        let response = client(None)
            .unwrap()
            .get(format!("http://{address}"))
            .send()
            .await
            .unwrap();
        let result = tokio::time::timeout(Duration::from_secs(2), read_sse(response))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(result, "hello");
        server.abort();
    }

    #[test]
    fn rejects_unsigned_or_wrong_algorithm() {
        let token = format!(
            "{}.{}.{}",
            URL_SAFE_NO_PAD.encode(r#"{"alg":"none","kid":"a"}"#),
            URL_SAFE_NO_PAD.encode("{}"),
            URL_SAFE_NO_PAD.encode("signature")
        );
        assert!(verify_id_token(&token, &json!({"keys":[]}), "client", "nonce").is_err());
    }
}
