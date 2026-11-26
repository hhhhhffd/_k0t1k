//! Ollama Cloud sign-in is owned by the local Ollama daemon, not the launcher.
use std::time::Duration;

use k0t1k_core::ai::{ModelInfo, Provider, Sender};
use tauri::{AppHandle, State};
use tauri_plugin_opener::OpenerExt;

use crate::{
    ai,
    error::{AppError, CommandResult},
    state::AppState,
};

const STATUS_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_STATUS_BODY: usize = 8192;

fn daemon_url(endpoint: &str) -> CommandResult<reqwest::Url> {
    let mut url =
        reqwest::Url::parse(endpoint).map_err(|_| AppError::new("Invalid Ollama endpoint"))?;
    let host = url.host_str().unwrap_or_default();
    let loopback = host == "localhost"
        || host
            .trim_matches(['[', ']'])
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
    if !matches!(url.scheme(), "http" | "https")
        || !loopback
        || url.path() != "/api/chat"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(AppError::new(
            "Ollama Cloud requires a local Ollama endpoint",
        ));
    }
    url.set_path("/api/me");
    Ok(url)
}

fn approved_signin_url(raw: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(raw) else {
        return false;
    };
    url.scheme() == "https"
        && url.host_str() == Some("ollama.com")
        && url.port_or_known_default() == Some(443)
        && url.path() == "/connect"
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
}

enum AccountStatus {
    Connected,
    Signin(String),
}

async fn account_status(endpoint: &str) -> CommandResult<AccountStatus> {
    let url = daemon_url(endpoint)?;
    let mut builder = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(STATUS_TIMEOUT);
    if url.host_str() == Some("localhost") {
        use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
        builder = builder.resolve_to_addrs(
            "localhost",
            &[
                SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
                SocketAddr::from((Ipv6Addr::LOCALHOST, 0)),
            ],
        );
    }
    let client = builder
        .build()
        .map_err(|_| AppError::new("Cannot initialize Ollama connection"))?;
    let mut response = client
        .post(url)
        .send()
        .await
        .map_err(|_| AppError::new("Cannot contact local Ollama daemon"))?;
    match response.status().as_u16() {
        200 => Ok(AccountStatus::Connected),
        401 => {
            let mut body = Vec::new();
            while let Some(chunk) = response
                .chunk()
                .await
                .map_err(|_| AppError::new("Cannot read Ollama sign-in response"))?
            {
                if chunk.len() > MAX_STATUS_BODY.saturating_sub(body.len()) {
                    return Err(AppError::new("Ollama sign-in response exceeds size limit"));
                }
                body.extend_from_slice(&chunk);
            }
            let value: serde_json::Value = serde_json::from_slice(&body)
                .map_err(|_| AppError::new("Invalid Ollama sign-in response"))?;
            let url = value
                .get("signin_url")
                .and_then(|v| v.as_str())
                .filter(|url| approved_signin_url(url))
                .ok_or_else(|| AppError::new("Invalid Ollama sign-in URL"))?;
            Ok(AccountStatus::Signin(url.to_owned()))
        }
        status => Err(AppError::new(format!(
            "Ollama account status returned HTTP {status}"
        ))),
    }
}

#[tauri::command]
pub async fn ai_ollama_cloud_status(state: State<'_, AppState>) -> CommandResult<bool> {
    let endpoint = ai::ollama_endpoint(&state)?;
    Ok(matches!(
        account_status(&endpoint).await?,
        AccountStatus::Connected
    ))
}

#[tauri::command]
pub async fn ai_ollama_cloud_login(
    app: AppHandle,
    state: State<'_, AppState>,
) -> CommandResult<()> {
    let endpoint = ai::ollama_endpoint(&state)?;
    match account_status(&endpoint).await? {
        AccountStatus::Connected => return Ok(()),
        AccountStatus::Signin(url) => app
            .opener()
            .open_url(&url, None::<&str>)
            .map_err(|_| AppError::new("Cannot open Ollama sign-in"))?,
    }
    tokio::time::timeout(Duration::from_secs(90), async {
        loop {
            tokio::time::sleep(Duration::from_secs(3)).await;
            if ai::ollama_endpoint(&state)? != endpoint {
                return Err(AppError::new("Ollama endpoint changed during sign-in"));
            }
            if matches!(account_status(&endpoint).await?, AccountStatus::Connected) {
                return Ok(());
            }
        }
    })
    .await
    .map_err(|_| AppError::new("Ollama sign-in timed out"))?
}

fn cloud_model(mut model: ModelInfo) -> ModelInfo {
    if !model.id.ends_with(":cloud") {
        model.id.push_str(":cloud");
    }
    model
}

#[tauri::command]
pub async fn list_ai_ollama_cloud_models(
    state: State<'_, AppState>,
) -> CommandResult<Vec<ModelInfo>> {
    let endpoint = ai::ollama_endpoint(&state)?;
    if !matches!(account_status(&endpoint).await?, AccountStatus::Connected) {
        return Err(AppError::new("Sign in to Ollama Cloud first"));
    }
    let proxy = state
        .ai
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .proxy
        .clone();
    let sender = Sender::with_proxy(
        Provider::Ollama,
        "https://ollama.com/api/chat",
        None,
        Duration::from_secs(15),
        proxy,
    )
    .map_err(|_| AppError::new("Cannot initialize Ollama Cloud catalog"))?;
    let models = sender
        .list_models()
        .await
        .map_err(|_| AppError::new("Cannot load Ollama Cloud catalog"))?;
    Ok(models.into_iter().map(cloud_model).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_approved_signin_urls() {
        assert!(approved_signin_url(
            "https://ollama.com/connect?key=example"
        ));
        for url in [
            "http://ollama.com/connect",
            "https://evil.example/connect",
            "https://ollama.com.evil.example/connect",
            "https://ollama.com:444/connect",
            "https://user@ollama.com/connect",
            "https://ollama.com/connect/extra",
            "https://ollama.com/connect#fragment",
        ] {
            assert!(!approved_signin_url(url), "{url}");
        }
    }

    #[test]
    fn only_loopback_daemon_endpoints() {
        for url in [
            "http://localhost:11434/api/chat",
            "http://127.0.0.1:11434/api/chat",
            "https://[::1]/api/chat",
        ] {
            assert!(daemon_url(url).is_ok(), "{url}");
        }
        for url in [
            "http://example.com/api/chat",
            "https://example.com/api/chat",
            "http://127.0.0.1/api/chat?q=x",
            "http://127.0.0.1/api/chat#x",
            "http://user@localhost/api/chat",
            "http://localhost/prefix/api/chat",
        ] {
            assert!(daemon_url(url).is_err(), "{url}");
        }
    }

    #[test]
    fn cloud_ids_keep_exact_variants() {
        for (id, expected) in [
            ("gemma4:31b", "gemma4:31b:cloud"),
            ("gemma4", "gemma4:cloud"),
            ("gemma4:31b:cloud", "gemma4:31b:cloud"),
        ] {
            let model = cloud_model(ModelInfo {
                id: id.into(),
                display_name: None,
            });
            assert_eq!(model.id, expected);
        }
    }
}
