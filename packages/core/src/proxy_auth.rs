//! Proxy credentials are separate from settings and never sent back through IPC.

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::paths::Paths;
use crate::settings::ProxySettings;

#[derive(Serialize, Deserialize)]
pub struct ProxyAuth {
    pub username: String,
    pub password: String,
}

impl ProxyAuth {
    pub fn validate(&self) -> Result<()> {
        if !(1..=255).contains(&self.username.len())
            || !(1..=255).contains(&self.password.len())
            || self.username.contains(':')
            || self.username.chars().any(char::is_control)
            || self.password.chars().any(char::is_control)
        {
            return Err(Error::Other("invalid proxy credentials (expected 1–255 bytes per field, without control characters)".into()));
        }
        Ok(())
    }
}

pub const fn supported() -> bool {
    cfg!(windows)
}

#[cfg(windows)]
mod storage {
    use super::*;
    use crate::auth::protect::{protect, unprotect};
    use crate::error::IoContext;
    use crate::settings::write_json_private;
    use base64::{Engine, engine::general_purpose::STANDARD};

    #[derive(Serialize, Deserialize)]
    struct BoundAuth {
        endpoint: String,
        auth: ProxyAuth,
    }

    pub fn load(paths: &Paths, proxy: &ProxySettings) -> Result<Option<ProxyAuth>> {
        let Some(endpoint) = proxy.endpoint()? else {
            return Ok(None);
        };
        let path = paths.root().join("proxy-auth.dpapi.json");
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(err).at(&path),
        };
        let invalid = || Error::Other("the saved proxy credentials could not be read".into());
        let sealed: String = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
        let data = STANDARD.decode(sealed).map_err(|_| invalid())?;
        let plain = unprotect(&data).map_err(|_| invalid())?;
        let record: BoundAuth = serde_json::from_slice(&plain).map_err(|_| invalid())?;
        if record.endpoint != endpoint.as_str() {
            return Ok(None);
        }
        record.auth.validate()?;
        Ok(Some(record.auth))
    }

    pub fn save(paths: &Paths, proxy: &ProxySettings, auth: ProxyAuth) -> Result<()> {
        auth.validate()?;
        let endpoint = proxy
            .endpoint()?
            .ok_or_else(|| Error::Other("save the proxy address first".into()))?;
        let data = serde_json::to_vec(&BoundAuth {
            endpoint: endpoint.to_string(),
            auth,
        })
        .map_err(|_| Error::Other("cannot encode the proxy credentials".into()))?;
        let sealed = protect(&data)
            .map_err(|_| Error::Other("cannot encrypt the proxy credentials".into()))?;
        write_json_private(
            &paths.root().join("proxy-auth.dpapi.json"),
            &STANDARD.encode(sealed),
        )
    }

    pub fn clear(paths: &Paths) -> Result<()> {
        let path = paths.root().join("proxy-auth.dpapi.json");
        match std::fs::remove_file(&path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error).at(&path),
            _ => Ok(()),
        }
    }
}

#[cfg(not(windows))]
mod storage {
    use super::*;

    pub fn load(_: &Paths, _: &ProxySettings) -> Result<Option<ProxyAuth>> {
        Ok(None)
    }
    pub fn save(_: &Paths, _: &ProxySettings, _: ProxyAuth) -> Result<()> {
        Err(unsupported())
    }
    pub fn clear(_: &Paths) -> Result<()> {
        Err(unsupported())
    }

    fn unsupported() -> Error {
        Error::Other("encrypted proxy credentials are only available on Windows".into())
    }
}

pub use storage::{clear, load, save};

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn credentials_are_encrypted_and_bound_to_the_selected_proxy() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::new(dir.path());
        let mut proxy = ProxySettings {
            endpoint: "socks5://127.0.0.1:1080".into(),
            enabled: true,
            pass_to_minecraft: false,
        };
        let auth = ProxyAuth {
            username: "fixture-user".into(),
            password: "fixture-password".into(),
        };
        save(&paths, &proxy, auth).unwrap();
        let file = std::fs::read_to_string(dir.path().join("proxy-auth.dpapi.json")).unwrap();
        assert!(!file.contains("fixture-password"));
        assert_eq!(
            load(&paths, &proxy).unwrap().unwrap().username,
            "fixture-user"
        );
        proxy.endpoint = "socks5://127.0.0.1:1081".into();
        assert!(load(&paths, &proxy).unwrap().is_none());
        clear(&paths).unwrap();
        proxy.endpoint = "socks5://127.0.0.1:1080".into();
        assert!(load(&paths, &proxy).unwrap().is_none());
    }
}
