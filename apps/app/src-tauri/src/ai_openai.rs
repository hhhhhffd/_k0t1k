//! Browser authorization and renewal of the launcher's own saved ChatGPT account.
use crate::{
    ai::{AiProvider, AiSettings, invalid},
    error::CommandResult,
    state::AppState,
};
use k0t1k_core::ai::openai_oauth::{AccessToken, Authorization};
use serde::{Deserialize, Serialize};
use std::{io::Read, sync::Arc, time::Duration};
use tauri::{AppHandle, State};
use tauri_plugin_opener::OpenerExt;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub(super) const CHAT_ENDPOINT: &str = "https://api.openai.com/v1/chat/completions";
pub(super) const RESPONSES_ENDPOINT: &str = "https://api.openai.com/v1/responses";

pub(super) type Session = Arc<AccessToken>;
static RENEW: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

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
        crate::accounts::check_restart()?;
        ai.require_no_login()?;
        ai.openai_generation = ai.openai_generation.wrapping_add(1);
        let (tx, rx) = tokio::sync::watch::channel(false);
        ai.openai_cancel = Some(tx);
        (ai.openai_generation, rx, ai.proxy.clone())
    };
    let operation = async {
        let mut identity = identity(&state.paths)?;
        identity.host_id = k0t1k_core::ai::openai_oauth::host_uri(&identity.host_id)
            .ok_or_else(|| invalid("Invalid saved ChatGPT host ID"))?;
        {
            let ai = state.ai.lock().unwrap_or_else(|e| e.into_inner());
            if ai.openai_generation != generation {
                return Err(invalid("OpenAI sign-in cancelled"));
            }
            k0t1k_core::ai::write_openai_identity(&state.paths, &identity)
                .map_err(|_| invalid("Cannot save the ChatGPT host ID"))?;
        }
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
                        crate::error::AppError::new(format!("ChatGPT: {error}"))
                    }
                })?;
            identity.client_id = Some(token.client_id.clone());
            identity.subject = Some(token.subject.clone());
            return Ok((token, identity));
        }
    };
    let result = tokio::select! {
        _ = cancel.changed() => Err(invalid("OpenAI sign-in cancelled")),
        result = tokio::time::timeout(Duration::from_secs(300), operation) => match result { Ok(result) => result, Err(_) => Err(invalid("OpenAI sign-in timed out")) },
    };
    let mut ai = state.ai.lock().unwrap_or_else(|e| e.into_inner());
    if ai.openai_generation != generation {
        return Err(invalid("OpenAI sign-in cancelled"));
    }
    ai.openai_cancel = None;
    let (token, identity) = result?;
    k0t1k_core::ai::write_openai_identity(&state.paths, &identity)
        .map_err(|_| invalid("Cannot save OpenAI identity"))?;
    let previous_endpoint = std::mem::replace(&mut ai.config.endpoint, RESPONSES_ENDPOINT.into());
    if k0t1k_core::ai::write_settings(&state.paths, &ai.config).is_err() {
        ai.config.endpoint = previous_endpoint;
        return Err(invalid("Cannot save AI settings"));
    }
    token
        .save(&state.paths)
        .map_err(|_| invalid("Cannot save the ChatGPT account on this device"))?;
    ai.key = None;
    ai.openai = Some(Arc::new(token));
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

pub(super) async fn renew_if_needed(state: &AppState) -> CommandResult<()> {
    if !state
        .ai
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .active_chatgpt()
        .is_some_and(|t| t.needs_refresh())
    {
        return Ok(());
    }
    let _guard = RENEW.lock().await;
    let (old, proxy) = {
        let ai = state.ai.lock().unwrap_or_else(|e| e.into_inner());
        let Some(old) = ai.active_chatgpt().filter(|t| t.needs_refresh()) else {
            return Ok(());
        };
        (old.clone(), ai.proxy.clone())
    };
    let result = old.refresh(proxy).await;
    let mut ai = state.ai.lock().unwrap_or_else(|e| e.into_inner());
    if !ai.openai.as_ref().is_some_and(|t| Arc::ptr_eq(t, &old)) {
        return Err(invalid("ChatGPT account changed; try again"));
    }
    match result {
        Ok(new) => {
            // A successful refresh invalidates the old refresh token even if a disk write fails.
            let saved = new.save(&state.paths);
            ai.openai = Some(Arc::new(new));
            saved.map_err(|_| invalid("Cannot save the renewed ChatGPT session"))
        }
        Err(k0t1k_core::ai::openai_oauth::RefreshError::Reauthorize) => {
            ai.openai = None;
            AccessToken::clear(&state.paths)?;
            Err(invalid("ChatGPT session expired. Sign in again."))
        }
        Err(e) => Err(crate::error::AppError::new(e.to_string())),
    }
}

#[tauri::command]
pub async fn disconnect_ai_openai(state: State<'_, AppState>) -> CommandResult<AiSettings> {
    let _guard = RENEW.lock().await;
    let (old, proxy, settings) = {
        let mut ai = state.ai.lock().unwrap_or_else(|e| e.into_inner());
        if !trusted_endpoint(ai.config.provider, &ai.config.endpoint) {
            return Err(invalid("Select the official OpenAI connection first"));
        }
        ai.require_no_login()?;
        let mut identity = identity(&state.paths)?;
        identity.client_id = None;
        identity.subject = None;
        k0t1k_core::ai::write_openai_identity(&state.paths, &identity)?;
        AccessToken::clear(&state.paths)?;
        (ai.openai.take(), ai.proxy.clone(), ai.settings())
    };
    if let Some(token) = old
        && token.revoke(proxy).await.is_err()
    {
        return Err(invalid(
            "Signed out on this device. Remote revocation was not confirmed; check ChatGPT Settings → Usage.",
        ));
    }
    Ok(settings)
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
