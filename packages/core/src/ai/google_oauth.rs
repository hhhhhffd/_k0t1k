//! Google Desktop OAuth for Vertex AI. The caller owns the loopback listener
//! and browser; this module neither opens a browser nor stores tokens.

use std::time::Duration;

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use thiserror::Error;
use uuid::Uuid;

const AUTH_ENDPOINT: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const TOKEN_ENDPOINT: &str = "https://oauth2.googleapis.com/token";
const SCOPE: &str = "https://www.googleapis.com/auth/cloud-platform";
const MAX_TOKEN_RESPONSE: usize = 64 * 1024;

#[derive(Debug, Error)]
pub enum OAuthError {
    #[error("invalid OAuth configuration")]
    Configuration,
    #[error("invalid OAuth callback")]
    InvalidCallback,
    #[error("Google sign-in was not approved")]
    Denied,
    #[error("OAuth transport failed")]
    Transport,
    #[error("OAuth token endpoint returned HTTP {0}")]
    HttpStatus(u16),
    #[error("invalid OAuth token response")]
    InvalidTokenResponse,
}

/// An individual authorization attempt. Not Clone, Debug, or serializable.
/// Exchanging consumes the attempt even on validation or network failure.
pub struct Authorization {
    client_id: String,
    client_secret: Option<String>,
    redirect: reqwest::Url,
    verifier: String,
    state: String,
}

/// In-memory OAuth token; intentionally not Debug, Clone or serializable.
#[derive(Deserialize)]
pub struct AccessToken {
    pub access_token: String,
    pub expires_in: u64,
    pub token_type: String,
}

impl Authorization {
    /// Redirect must be an HTTP URL using a literal loopback IP and explicit port.
    /// Bind the listener first, then pass its actual port here.
    pub fn new(client_id: String, redirect_uri: &str) -> Result<Self, OAuthError> {
        let redirect = reqwest::Url::parse(redirect_uri).map_err(|_| OAuthError::Configuration)?;
        let loopback = redirect
            .host_str()
            .unwrap_or_default()
            .trim_matches(['[', ']'])
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
        if client_id.trim().is_empty()
            || redirect.scheme() != "http"
            || !loopback
            || redirect.port().is_none()
            || !redirect.username().is_empty()
            || redirect.password().is_some()
            || redirect.query().is_some()
            || redirect.fragment().is_some()
        {
            return Err(OAuthError::Configuration);
        }
        Ok(Self {
            client_id,
            client_secret: None,
            redirect,
            verifier: random_value(),
            state: random_value(),
        })
    }

    pub fn with_client_secret(mut self, secret: Option<String>) -> Self {
        self.client_secret = secret;
        self
    }

    pub fn authorization_url(&self) -> reqwest::Url {
        let mut url = reqwest::Url::parse(AUTH_ENDPOINT).expect("constant URL");
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(self.verifier.as_bytes()));
        url.query_pairs_mut()
            .append_pair("client_id", &self.client_id)
            .append_pair("redirect_uri", self.redirect.as_str())
            .append_pair("response_type", "code")
            .append_pair("scope", SCOPE)
            .append_pair("state", &self.state)
            .append_pair("code_challenge", &challenge)
            .append_pair("code_challenge_method", "S256");
        url
    }

    pub fn validate_callback(&self, callback: &str) -> Result<(), OAuthError> {
        self.callback_code(callback).map(|_| ())
    }

    fn callback_code(&self, callback: &str) -> Result<String, OAuthError> {
        let callback = reqwest::Url::parse(callback).map_err(|_| OAuthError::InvalidCallback)?;
        if callback.scheme() != self.redirect.scheme()
            || callback.host() != self.redirect.host()
            || callback.port() != self.redirect.port()
            || callback.path() != self.redirect.path()
            || !callback.username().is_empty()
            || callback.password().is_some()
            || callback.fragment().is_some()
        {
            return Err(OAuthError::InvalidCallback);
        }
        let mut state = None;
        let mut code = None;
        let mut denied = false;
        for (key, value) in callback.query_pairs() {
            match key.as_ref() {
                "state" if state.is_none() => state = Some(value.into_owned()),
                "code" if code.is_none() => code = Some(value.into_owned()),
                "error" if !denied && !value.is_empty() => denied = true,
                "state" | "code" | "error" => return Err(OAuthError::InvalidCallback),
                _ => {}
            }
        }
        if state.as_deref() != Some(self.state.as_str()) || (code.is_some() && denied) {
            return Err(OAuthError::InvalidCallback);
        }
        if denied {
            return Err(OAuthError::Denied);
        }
        code.filter(|c| !c.is_empty())
            .ok_or(OAuthError::InvalidCallback)
    }

    /// Validate the exact callback and exchange its code once at Google's fixed endpoint.
    pub async fn exchange(
        self,
        callback: &str,
        timeout: Duration,
    ) -> Result<AccessToken, OAuthError> {
        let code = self.callback_code(callback)?;
        if timeout.is_zero() {
            return Err(OAuthError::Configuration);
        }
        let client = reqwest::Client::builder()
            .timeout(timeout)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| OAuthError::Transport)?;
        let mut form = vec![
            ("client_id", self.client_id.as_str()),
            ("code", code.as_str()),
            ("code_verifier", self.verifier.as_str()),
            ("grant_type", "authorization_code"),
            ("redirect_uri", self.redirect.as_str()),
        ];
        if let Some(secret) = self.client_secret.as_deref() {
            form.push(("client_secret", secret));
        }
        let mut response = client
            .post(TOKEN_ENDPOINT)
            .form(&form)
            .send()
            .await
            .map_err(|_| OAuthError::Transport)?;
        if !response.status().is_success() {
            return Err(OAuthError::HttpStatus(response.status().as_u16()));
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| OAuthError::Transport)? {
            if chunk.len() > MAX_TOKEN_RESPONSE.saturating_sub(body.len()) {
                return Err(OAuthError::InvalidTokenResponse);
            }
            body.extend_from_slice(&chunk);
        }
        let token: AccessToken =
            serde_json::from_slice(&body).map_err(|_| OAuthError::InvalidTokenResponse)?;
        if token.access_token.is_empty()
            || !token.token_type.eq_ignore_ascii_case("bearer")
            || token.expires_in == 0
        {
            return Err(OAuthError::InvalidTokenResponse);
        }
        Ok(token)
    }
}

// UUID v4 obtains random bits from the OS. Two independent UUIDs provide 244 random bits.
fn random_value() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_has_unique_state_and_s256_challenge() {
        let auth = Authorization::new("client".into(), "http://127.0.0.1:43917/callback").unwrap();
        let other = Authorization::new("client".into(), "http://127.0.0.1:43917/callback").unwrap();
        assert_ne!(auth.state, other.state);
        assert_ne!(auth.verifier, other.verifier);
        let url = auth.authorization_url();
        assert_eq!(url.as_str().split('?').next().unwrap(), AUTH_ENDPOINT);
        let params: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
        assert_eq!(params["client_id"], "client");
        assert_eq!(params["redirect_uri"], "http://127.0.0.1:43917/callback");
        assert_eq!(params["code_challenge_method"], "S256");
        assert_eq!(
            params["code_challenge"],
            URL_SAFE_NO_PAD.encode(Sha256::digest(auth.verifier.as_bytes()))
        );
        assert_eq!(params["scope"], SCOPE);
    }

    #[test]
    fn callback_requires_exact_redirect_single_state_and_code() {
        let auth = Authorization::new("client".into(), "http://127.0.0.1:43917/callback").unwrap();
        let callback = format!(
            "http://127.0.0.1:43917/callback?code=abc&state={}",
            auth.state
        );
        assert_eq!(auth.callback_code(&callback).unwrap(), "abc");
        let denied = callback.replace("code=abc", "error=access_denied");
        assert!(matches!(
            auth.validate_callback(&denied),
            Err(OAuthError::Denied)
        ));
        assert!(matches!(
            auth.validate_callback(&denied.replace(&auth.state, "spoofed")),
            Err(OAuthError::InvalidCallback)
        ));
        for bad in [
            callback.replace("43917", "43918"),
            callback.replace("/callback?", "/other?"),
            callback.replace(&auth.state, "wrong"),
            format!("{callback}&state=wrong"),
            format!("{callback}&code=other"),
            format!("{callback}&error=access_denied"),
        ] {
            assert!(auth.callback_code(&bad).is_err());
        }
        assert!(Authorization::new("client".into(), "http://localhost:1234/").is_err());
        assert!(Authorization::new("client".into(), "http://192.168.1.1:1234/").is_err());
    }
}
