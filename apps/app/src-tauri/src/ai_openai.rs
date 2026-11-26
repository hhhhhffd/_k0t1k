//! Session-only OpenAI account authorization.
use crate::{
    ai::{AiProvider, AiSettings, invalid},
    error::CommandResult,
    state::AppState,
};
use k0t1k_core::ai::openai_oauth::{AccessToken, Authorization};
use serde::{Deserialize, Serialize};
use std::{
    io::Read,
    sync::Arc,
    time::{Duration, Instant},
};
use tauri::{AppHandle, State};
use tauri_plugin_opener::OpenerExt;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub(super) const CHAT_ENDPOINT: &str = "https://api.openai.com/v1/chat/completions";
const RESPONSES_ENDPOINT: &str = "https://api.openai.com/v1/responses";

pub(super) struct Session {
    pub token: Arc<AccessToken>,
    pub expires: Instant,
}

pub(super) fn trusted_endpoint(provider: AiProvider, endpoint: &str) -> bool {
    provider == AiProvider::OpenAiCompatible
        && matches!(endpoint, CHAT_ENDPOINT | RESPONSES_ENDPOINT)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Identity {
    host_id: String,
    client_id: Option<String>,
    subject: Option<String>,
}

fn identity(paths: &k0t1k_core::paths::Paths) -> CommandResult<Identity> {
    let path = paths.root().join(k0t1k_core::ai::OPENAI_IDENTITY_FILE);
    match std::fs::symlink_metadata(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Identity {
            host_id: k0t1k_core::ai::create_openai_host_id(),
            client_id: None,
            subject: None,
        }),
        Ok(info) if info.is_file() => {
            let mut bytes = Vec::new();
            std::fs::File::open(path)
                .and_then(|file| file.take(8193).read_to_end(&mut bytes))
                .map_err(|_| invalid("Cannot read OpenAI identity"))?;
            if bytes.len() > 8192 {
                return Err(invalid("Invalid OpenAI identity"));
            }
            serde_json::from_slice(&bytes).map_err(|_| invalid("Invalid OpenAI identity"))
        }
        _ => Err(invalid("Cannot read OpenAI identity")),
    }
}

fn request_target<'a>(bytes: &'a [u8], authority: &str) -> Option<&'a str> {
    let text = std::str::from_utf8(bytes).ok()?;
    let (headers, _) = text.split_once("\r\n\r\n")?;
    let mut lines = headers.split("\r\n");
    let mut fields = lines.next()?.split(' ');
    let mut hosts = lines
        .filter_map(|line| line.split_once(':'))
        .filter(|(name, _)| name.eq_ignore_ascii_case("host"));
    if hosts.next()?.1.trim() != authority || hosts.next().is_some() || fields.next()? != "GET" {
        return None;
    }
    let target = fields.next()?;
    if fields.next()? != "HTTP/1.1"
        || fields.next().is_some()
        || !target.starts_with("/auth/callback?")
        || target.contains('#')
        || target.bytes().any(|b| b.is_ascii_control() || b == b' ')
    {
        return None;
    }
    Some(target)
}

#[tauri::command]
pub async fn ai_openai_login(
    app: AppHandle,
    state: State<'_, AppState>,
) -> CommandResult<AiSettings> {
    let (generation, mut cancel, proxy) = {
        let mut ai = state.ai.lock().unwrap_or_else(|e| e.into_inner());
        if !trusted_endpoint(ai.config.provider, &ai.config.endpoint) {
            return Err(invalid("OpenAI sign-in requires the official endpoint"));
        }
        ai.cancel_openai_login();
        let (tx, rx) = tokio::sync::watch::channel(false);
        ai.openai_cancel = Some(tx);
        (ai.openai_generation, rx, ai.proxy.clone())
    };
    let operation = async {
        let mut identity = identity(&state.paths)?;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|_| invalid("Cannot start OpenAI sign-in"))?;
        let address = listener
            .local_addr()
            .map_err(|_| invalid("Cannot start OpenAI sign-in"))?;
        let authority = address.to_string();
        let auth = Authorization::new(
            &identity.host_id,
            identity.client_id.as_deref(),
            address.port(),
        )
        .map_err(|_| invalid("Invalid OpenAI identity"))?;
        {
            let ai = state.ai.lock().unwrap_or_else(|e| e.into_inner());
            if ai.openai_generation != generation {
                return Err(invalid("OpenAI sign-in cancelled"));
            }
            app.opener()
                .open_url(auth.auth_url(), None::<&str>)
                .map_err(|_| invalid("Cannot open OpenAI sign-in"))?;
        }
        loop {
            let (mut socket, _) = listener
                .accept()
                .await
                .map_err(|_| invalid("OpenAI sign-in failed"))?;
            let mut bytes = Vec::new();
            let read = tokio::time::timeout(Duration::from_secs(3), async {
                let mut buf = [0u8; 1024];
                while bytes.len() < 8192 {
                    let n = socket.read(&mut buf).await.map_err(|_| ())?;
                    if n == 0 {
                        return Err(());
                    }
                    bytes.extend_from_slice(&buf[..n]);
                    if bytes.len() > 8192 {
                        return Err(());
                    }
                    if bytes.windows(4).any(|w| w == b"\r\n\r\n") {
                        return Ok(());
                    }
                }
                Err(())
            })
            .await;
            if !matches!(read, Ok(Ok(()))) {
                continue;
            }
            let Some(target) = request_target(&bytes, &authority) else {
                continue;
            };
            let callback = format!("http://{authority}{target}");
            if auth.validate_callback(&callback).is_err() {
                continue;
            }
            let body = "Return to the launcher to finish OpenAI sign-in.";
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            if let Err(error) = socket.write_all(response.as_bytes()).await {
                tracing::debug!(kind = ?error.kind(), "could not respond to OpenAI sign-in browser");
            }
            let token = auth
                .exchange_callback(&callback, identity.subject.as_deref(), proxy)
                .await
                .map_err(|error| {
                    if error == "account subject mismatch" {
                        invalid("This launcher is linked to another ChatGPT account; disconnect it before switching accounts")
                    } else {
                        invalid("OpenAI sign-in failed")
                    }
                })?;
            identity.client_id = Some(token.client_id.clone());
            identity.subject = Some(token.subject.clone());
            return Ok((token, identity));
        }
    };
    let result = tokio::select! {
        _ = cancel.changed() => Err(invalid("OpenAI sign-in cancelled")),
        result = tokio::time::timeout(Duration::from_secs(120), operation) => match result { Ok(result) => result, Err(_) => Err(invalid("OpenAI sign-in timed out")) },
    };
    let mut ai = state.ai.lock().unwrap_or_else(|e| e.into_inner());
    if ai.openai_generation != generation {
        return Err(invalid("OpenAI sign-in cancelled"));
    }
    ai.openai_cancel = None;
    let (token, identity) = result?;
    let expires = Instant::now()
        .checked_add(Duration::from_secs(token.expires_in.saturating_sub(30)))
        .ok_or_else(|| invalid("OpenAI sign-in failed"))?;
    k0t1k_core::ai::write_openai_identity(&state.paths, &identity)
        .map_err(|_| invalid("Cannot save OpenAI identity"))?;
    let previous_endpoint = std::mem::replace(&mut ai.config.endpoint, RESPONSES_ENDPOINT.into());
    if k0t1k_core::ai::write_settings(&state.paths, &ai.config).is_err() {
        ai.config.endpoint = previous_endpoint;
        return Err(invalid("Cannot save AI settings"));
    }
    ai.key = None;
    ai.openai = Some(Session {
        token: Arc::new(token),
        expires,
    });
    Ok(ai.settings())
}

#[tauri::command]
pub fn cancel_ai_openai_login(state: State<'_, AppState>) {
    state
        .ai
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .cancel_openai_login();
}

#[tauri::command]
pub fn disconnect_ai_openai(state: State<'_, AppState>) -> CommandResult<AiSettings> {
    let mut ai = state.ai.lock().unwrap_or_else(|e| e.into_inner());
    if !trusted_endpoint(ai.config.provider, &ai.config.endpoint) {
        return Err(invalid("Select the official OpenAI connection first"));
    }
    ai.cancel_openai_login();
    let mut identity = identity(&state.paths)?;
    if identity.client_id.take().is_some() || identity.subject.is_some() {
        identity.subject = None;
        k0t1k_core::ai::write_openai_identity(&state.paths, &identity)
            .map_err(|_| invalid("Cannot disconnect the saved ChatGPT account"))?;
    }
    if ai.config.endpoint == RESPONSES_ENDPOINT {
        ai.config.endpoint = CHAT_ENDPOINT.into();
        if k0t1k_core::ai::write_settings(&state.paths, &ai.config).is_err() {
            ai.config.endpoint = RESPONSES_ENDPOINT.into();
            return Err(invalid("Cannot save AI settings"));
        }
    }
    ai.openai = None;
    Ok(ai.settings())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn official_endpoints_only() {
        assert!(trusted_endpoint(
            AiProvider::OpenAiCompatible,
            CHAT_ENDPOINT
        ));
        assert!(trusted_endpoint(
            AiProvider::OpenAiCompatible,
            RESPONSES_ENDPOINT
        ));
        for bad in [
            "https://api.openai.com/v1/responses?x=y",
            "https://api.openai.com.evil/v1/responses",
            "http://api.openai.com/v1/responses",
            "https://api.openai.com:444/v1/responses",
        ] {
            assert!(!trusted_endpoint(AiProvider::OpenAiCompatible, bad));
        }
        assert!(!trusted_endpoint(AiProvider::Ollama, CHAT_ENDPOINT));
    }

    #[test]
    fn callback_requires_exact_host_and_path() {
        let authority = "127.0.0.1:1234";
        assert_eq!(
            request_target(
                b"GET /auth/callback?state=x HTTP/1.1\r\nHost: 127.0.0.1:1234\r\n\r\n",
                authority
            ),
            Some("/auth/callback?state=x")
        );
        for request in [
            "GET /auth/callback?x HTTP/1.1\r\nHost: evil\r\n\r\n",
            "GET /auth/callback/other?x HTTP/1.1\r\nHost: 127.0.0.1:1234\r\n\r\n",
            "GET /auth/callback?x HTTP/1.1\r\nHost: 127.0.0.1:1234\r\nHost: evil\r\n\r\n",
        ] {
            assert!(request_target(request.as_bytes(), authority).is_none());
        }
    }
}
