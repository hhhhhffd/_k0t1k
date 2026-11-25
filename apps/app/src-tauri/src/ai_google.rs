//! Session-only Google Desktop OAuth for official Vertex destinations.
use super::{AiProvider, AiSettings, invalid};
use crate::{error::CommandResult, state::AppState};
use k0t1k_core::ai::google_oauth::{Authorization, OAuthError};
use std::time::{Duration, Instant};
use tauri::{AppHandle, State};
use tauri_plugin_opener::OpenerExt;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub(super) struct Session {
    pub token: String,
    pub expires: Instant,
    /// Disconnecting or replacing this session closes the channel for in-flight catalog requests.
    pub active: tokio::sync::watch::Sender<()>,
}

pub(super) fn trusted_endpoint(endpoint: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(endpoint) else {
        return false;
    };
    if url.scheme() != "https"
        || url.port_or_known_default() != Some(443)
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return false;
    }
    let parts: Vec<_> = url.path().split('/').collect();
    if parts.len() != 10
        || parts[0] != ""
        || parts[1] != "v1"
        || parts[2] != "projects"
        || parts[4] != "locations"
        || parts[6] != "publishers"
        || parts[7] != "google"
        || parts[8] != "models"
    {
        return false;
    }
    let project = parts[3];
    let location = parts[5];
    let Some(model) = parts[9].strip_suffix(":generateContent") else {
        return false;
    };
    let valid = |s: &str| {
        !s.is_empty()
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    };
    if !valid(project)
        || project == "PROJECT"
        || !valid(location)
        || location == "LOCATION"
        || !(valid(model) || model.eq_ignore_ascii_case("%7Bmodel%7D"))
    {
        return false;
    }
    let host = if location == "global" {
        "aiplatform.googleapis.com".to_owned()
    } else {
        if !location
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return false;
        }
        format!("{location}-aiplatform.googleapis.com")
    };
    url.host_str() == Some(host.as_str())
}

fn request_target<'a>(bytes: &'a [u8], authority: &str) -> Option<&'a str> {
    let text = std::str::from_utf8(bytes).ok()?;
    let (headers, _) = text.split_once("\r\n\r\n")?;
    let mut lines = headers.split("\r\n");
    let mut fields = lines.next()?.split(' ');
    let mut hosts = lines
        .filter_map(|line| line.split_once(':'))
        .filter(|(name, _)| name.eq_ignore_ascii_case("host"));
    if hosts.next()?.1.trim() != authority || hosts.next().is_some() {
        return None;
    }
    if fields.next()? != "GET" {
        return None;
    }
    let target = fields.next()?;
    if fields.next()? != "HTTP/1.1"
        || fields.next().is_some()
        || !target.starts_with("/callback?")
        || target.contains('#')
        || target.bytes().any(|b| b.is_ascii_control() || b == b' ')
    {
        return None;
    }
    Some(target)
}

#[tauri::command]
pub async fn ai_google_login(
    app: AppHandle,
    state: State<'_, AppState>,
    client_id: String,
    client_secret: Option<String>,
) -> CommandResult<AiSettings> {
    if client_id.trim().is_empty()
        || client_id.len() > 4096
        || client_secret
            .as_ref()
            .is_some_and(|s| s.len() > 4096 || s.is_empty())
    {
        return Err(invalid("Invalid Google OAuth client"));
    }
    let (generation, mut cancel) = {
        let mut ai = state.ai.lock().unwrap_or_else(|e| e.into_inner());
        if ai.config.provider != AiProvider::GeminiVertex || !trusted_endpoint(&ai.config.endpoint)
        {
            return Err(invalid(
                "Google sign-in requires an official Vertex AI endpoint",
            ));
        }
        ai.cancel_google_login();
        let (tx, rx) = tokio::sync::watch::channel(false);
        ai.google_cancel = Some(tx);
        (ai.google_generation, rx)
    };
    let operation = async {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|_| invalid("Cannot start Google sign-in"))?;
        let authority = listener
            .local_addr()
            .map_err(|_| invalid("Cannot start Google sign-in"))?
            .to_string();
        let redirect = format!("http://{authority}/callback");
        let auth = Authorization::new(client_id, &redirect)
            .map_err(|_| invalid("Invalid Google OAuth client"))?
            .with_client_secret(client_secret);
        {
            let ai = state.ai.lock().unwrap_or_else(|e| e.into_inner());
            if ai.google_generation != generation {
                return Err(invalid("Google sign-in cancelled"));
            }
            app.opener()
                .open_url(auth.authorization_url().as_str(), None::<&str>)
                .map_err(|_| invalid("Cannot open Google sign-in"))?;
        }
        loop {
            let (mut socket, _) = listener
                .accept()
                .await
                .map_err(|_| invalid("Google sign-in failed"))?;
            let mut bytes = Vec::new();
            let mut buf = [0u8; 1024];
            let read = tokio::time::timeout(Duration::from_secs(3), async {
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
            let denied = match auth.validate_callback(&callback) {
                Ok(()) => false,
                Err(OAuthError::Denied) => true,
                Err(_) => continue,
            };
            // Do not reflect any callback data, even on failure.
            let body = if denied {
                "Google sign-in was not approved."
            } else {
                "Return to the launcher to finish Google sign-in."
            };
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            // A closed browser must not prevent the authorized exchange.
            if let Err(error) = socket.write_all(response.as_bytes()).await {
                tracing::debug!(kind = ?error.kind(), "could not respond to Google sign-in browser");
            }
            if denied {
                return Err(invalid("Google sign-in was not approved"));
            }
            return auth
                .exchange(&callback, Duration::from_secs(20))
                .await
                .map_err(|_| invalid("Google sign-in failed"));
        }
    };
    let result = tokio::select! {
        _ = cancel.changed() => Err(invalid("Google sign-in cancelled")),
        result = tokio::time::timeout(Duration::from_secs(120), operation) => match result { Ok(result) => result, Err(_) => Err(invalid("Google sign-in timed out")) },
    };
    let mut ai = state.ai.lock().unwrap_or_else(|e| e.into_inner());
    if ai.google_generation != generation {
        return Err(invalid("Google sign-in cancelled"));
    }
    ai.google_cancel = None;
    let token = result?;
    let expires = Instant::now()
        .checked_add(Duration::from_secs(token.expires_in.saturating_sub(30)))
        .ok_or_else(|| invalid("Google sign-in failed"))?;
    ai.google = Some(Session {
        token: token.access_token,
        expires,
        active: tokio::sync::watch::channel(()).0,
    });
    Ok(ai.settings())
}

#[tauri::command]
pub fn cancel_ai_google_login(state: State<'_, AppState>) {
    state
        .ai
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .cancel_google_login();
}

#[tauri::command]
pub fn disconnect_ai_google(state: State<'_, AppState>) -> AiSettings {
    let mut ai = state.ai.lock().unwrap_or_else(|e| e.into_inner());
    ai.cancel_google_login();
    ai.google = None;
    ai.settings()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn trusted_vertex_only() {
        let good = "https://us-central1-aiplatform.googleapis.com/v1/projects/demo/locations/us-central1/publishers/google/models/gemini:generateContent";
        assert!(trusted_endpoint(good));
        assert!(trusted_endpoint(&good.replace("gemini", "%7Bmodel%7D")));
        assert!(trusted_endpoint(
            &good
                .replace("us-central1-aiplatform", "aiplatform")
                .replace("locations/us-central1", "locations/global")
        ));
        for bad in [
            good.replace("https:", "http:"),
            good.replace(".com/", ".com:444/"),
            good.replace("us-central1-aiplatform", "evil"),
            good.replace("locations/us-central1", "locations/europe-west1"),
            good.replace("/publishers/", "/other/"),
            format!("{good}?x=y"),
            good.replace("demo", "PROJECT"),
        ] {
            assert!(!trusted_endpoint(&bad));
        }
    }
    #[test]
    fn bounded_request_line_parser() {
        assert_eq!(
            request_target(
                b"GET /callback?state=x&code=y HTTP/1.1\r\nHost: 127.0.0.1:3456\r\n\r\n",
                "127.0.0.1:3456"
            ),
            Some("/callback?state=x&code=y")
        );
        assert!(
            request_target(
                b"GET /callback?state=x HTTP/1.1\r\nHost: rebinding.example\r\n\r\n",
                "127.0.0.1:3456"
            )
            .is_none()
        );
        for bad in [
            "POST /callback?x HTTP/1.1",
            "GET http://evil/callback?x HTTP/1.1",
            "GET /callback/other?x HTTP/1.1",
            "GET /callback?x#y HTTP/1.1",
        ] {
            let request = format!("{bad}\r\nHost: 127.0.0.1:3456\r\n\r\n");
            assert!(request_target(request.as_bytes(), "127.0.0.1:3456").is_none());
        }
    }
}
