use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use futures::{StreamExt, TryStreamExt, stream};
use sha1::{Digest, Sha1};
use sha2::{Sha256, Sha512};
use tokio::io::AsyncWriteExt;

use crate::error::{Error, IoContext, Result};
use crate::progress::{ProgressEvent, ProgressFn};

const USER_AGENT: &str = concat!("k0t1k-launcher/", env!("CARGO_PKG_VERSION"));
const PARALLEL_DOWNLOADS: usize = 16;

pub fn http_client() -> reqwest::Client {
    http_client_with_proxy(&crate::settings::ProxySettings::default()).expect("static reqwest client configuration is valid")
}

pub fn http_client_with_proxy(proxy: &crate::settings::ProxySettings) -> Result<reqwest::Client> {
    http_client_with_proxy_auth(proxy, None)
}

pub fn http_client_with_proxy_auth(proxy: &crate::settings::ProxySettings, auth: Option<&crate::proxy_auth::ProxyAuth>) -> Result<reqwest::Client> {
    let mut builder = reqwest::Client::builder().user_agent(USER_AGENT);
    if proxy.enabled {
        let endpoint = proxy.endpoint()?.ok_or_else(|| Error::Other("Proxy endpoint is required".into()))?;
        let mut intercept = reqwest::Proxy::all(endpoint.as_str()).map_err(|_| Error::Other("Cannot configure the proxy".into()))?;
        if let Some(auth) = auth {
            auth.validate()?;
            intercept = intercept.basic_auth(&auth.username, &auth.password);
        }
        builder = builder.proxy(intercept);
    }
    builder.build().map_err(|_| Error::Other("Cannot build HTTP client".into()))
}

#[derive(Debug, Clone)]
pub struct DownloadItem {
    pub url: String,
    pub path: PathBuf,
    /// Lowercase hex SHA-1. When present, an existing file with the same hash is not re-downloaded.
    pub sha1: Option<String>,
}

pub async fn get_json<T: serde::de::DeserializeOwned>(
    client: &reqwest::Client,
    url: &str,
) -> Result<T> {
    let http = |source| Error::Http {
        url: url.to_owned(),
        source,
    };
    let response = client.get(url).send().await.map_err(http)?;
    let response = response.error_for_status().map_err(http)?;
    response.json().await.map_err(http)
}

pub async fn sha1_file(path: &Path) -> Result<String> {
    let bytes = tokio::fs::read(path).await.at(path)?;
    Ok(hex::encode(Sha1::digest(&bytes)))
}

/// Expected digest of a downloaded file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Checksum {
    /// Lowercase hex SHA-1.
    Sha1(String),
    /// Lowercase hex SHA-256.
    Sha256(String),
    /// Lowercase hex SHA-512.
    Sha512(String),
}

impl Checksum {
    fn expected(&self) -> &str {
        match self {
            Checksum::Sha1(hex) | Checksum::Sha256(hex) | Checksum::Sha512(hex) => hex,
        }
    }

    fn hasher(&self) -> Hasher {
        match self {
            Checksum::Sha1(_) => Hasher::Sha1(Sha1::new()),
            Checksum::Sha256(_) => Hasher::Sha256(Sha256::new()),
            Checksum::Sha512(_) => Hasher::Sha512(Sha512::new()),
        }
    }
}

enum Hasher {
    Sha1(Sha1),
    Sha256(Sha256),
    Sha512(Sha512),
}

impl Hasher {
    fn update(&mut self, data: &[u8]) {
        match self {
            Hasher::Sha1(hasher) => hasher.update(data),
            Hasher::Sha256(hasher) => hasher.update(data),
            Hasher::Sha512(hasher) => hasher.update(data),
        }
    }

    fn finish(self) -> String {
        match self {
            Hasher::Sha1(hasher) => hex::encode(hasher.finalize()),
            Hasher::Sha256(hasher) => hex::encode(hasher.finalize()),
            Hasher::Sha512(hasher) => hex::encode(hasher.finalize()),
        }
    }
}

async fn file_matches(path: &Path, checksum: &Checksum) -> Result<bool> {
    if !tokio::fs::try_exists(path).await.at(path)? {
        return Ok(false);
    }
    let bytes = tokio::fs::read(path).await.at(path)?;
    let mut hasher = checksum.hasher();
    hasher.update(&bytes);
    Ok(hasher.finish() == checksum.expected())
}

/// Download one file atomically (temp file + rename), verifying SHA-1 when known.
pub async fn download_file(client: &reqwest::Client, item: &DownloadItem) -> Result<()> {
    let checksum = item.sha1.clone().map(Checksum::Sha1);
    download_checked(client, &item.url, &item.path, checksum.as_ref()).await
}

/// Download one file atomically, verifying `checksum` when known. An existing file that already
/// matches the checksum is kept.
pub async fn download_checked(
    client: &reqwest::Client,
    url: &str,
    path: &Path,
    checksum: Option<&Checksum>,
) -> Result<()> {
    if let Some(checksum) = checksum
        && file_matches(path, checksum).await?
    {
        return Ok(());
    }

    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent).await.at(parent)?;
    }

    let http = |source| Error::Http {
        url: url.to_owned(),
        source,
    };
    let response = client.get(url).send().await.map_err(http)?;
    let body = response.error_for_status().map_err(http)?.bytes_stream();

    // Unique per download: the same file may be fetched by several installs at once.
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(format!(".{}.part", uuid::Uuid::new_v4().simple()));
    let tmp = PathBuf::from(tmp);
    let written = write_body(body, &tmp, checksum, url).await;
    if let Err(error) = written {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(error);
    }
    place_file(&tmp, path, checksum).await
}

async fn write_body<B: AsRef<[u8]>>(
    mut body: impl futures::Stream<Item = reqwest::Result<B>> + Unpin,
    tmp: &Path,
    checksum: Option<&Checksum>,
    url: &str,
) -> Result<()> {
    let http = |source| Error::Http {
        url: url.to_owned(),
        source,
    };
    let mut file = tokio::fs::File::create(tmp).await.at(tmp)?;
    let mut hasher = checksum.map(Checksum::hasher);
    while let Some(chunk) = body.next().await {
        let chunk = chunk.map_err(http)?;
        if let Some(hasher) = &mut hasher {
            hasher.update(chunk.as_ref());
        }
        file.write_all(chunk.as_ref()).await.at(tmp)?;
    }
    file.flush().await.at(tmp)?;

    if let (Some(checksum), Some(hasher)) = (checksum, hasher) {
        let actual = hasher.finish();
        if actual != checksum.expected() {
            return Err(Error::HashMismatch {
                url: url.to_owned(),
                expected: checksum.expected().to_owned(),
                actual,
            });
        }
    }
    Ok(())
}

/// Moves the finished temp file into place. When the rename fails because a concurrent download
/// already put the file there (Windows cannot replace a file that is open), the existing file is
/// accepted if it matches `checksum`.
async fn place_file(tmp: &Path, path: &Path, checksum: Option<&Checksum>) -> Result<()> {
    let renamed = tokio::fs::rename(tmp, path).await;
    let Err(error) = renamed else {
        return Ok(());
    };
    let _ = tokio::fs::remove_file(tmp).await;
    if let Some(checksum) = checksum
        && file_matches(path, checksum).await.unwrap_or(false)
    {
        return Ok(());
    }
    Err(error).at(path)
}

/// Download many files in parallel, reporting progress per finished file.
/// Fails on the first error; already finished files stay on disk and are reused next time.
pub async fn download_all(
    client: &reqwest::Client,
    items: Vec<DownloadItem>,
    task: &str,
    stage: &str,
    progress: &ProgressFn,
) -> Result<()> {
    let total = items.len() as u64;
    let done = Arc::new(AtomicU64::new(0));
    let report = |done: u64| {
        progress(ProgressEvent {
            task: task.to_owned(),
            stage: stage.to_owned(),
            done,
            total,
        })
    };
    report(0);

    stream::iter(items)
        .map(|item| {
            let done = done.clone();
            async move {
                download_file(client, &item).await?;
                report(done.fetch_add(1, Ordering::Relaxed) + 1);
                Ok::<_, Error>(())
            }
        })
        .buffer_unordered(PARALLEL_DOWNLOADS)
        .try_collect::<()>()
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn configured_http_proxy_receives_requests_with_auth() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy = crate::settings::ProxySettings { enabled: true, endpoint: format!("http://{}", listener.local_addr().unwrap()), pass_to_minecraft: false };
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0; 2048];
            let n = socket.read(&mut request).await.unwrap();
            let request = String::from_utf8_lossy(&request[..n]);
            assert!(request.starts_with("GET http://example.test/test HTTP/1.1"));
            assert!(request.lines().any(|line| line.split_once(':').is_some_and(|(key, value)| {
                key.eq_ignore_ascii_case("proxy-authorization") && value.trim() == "Basic dGVzdDpleGFtcGxl"
            })));
            socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok").await.unwrap();
        });
        let auth = crate::proxy_auth::ProxyAuth { username: "test".to_owned(), password: "example".to_owned() };
        let response = http_client_with_proxy_auth(&proxy, Some(&auth)).unwrap().get("http://example.test/test").send().await.unwrap();
        assert_eq!(response.text().await.unwrap(), "ok");
        server.await.unwrap();
    }

    #[tokio::test]
    async fn configured_socks5_proxy_receives_requests_with_auth() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy = crate::settings::ProxySettings { enabled: true, endpoint: format!("socks5://{}", listener.local_addr().unwrap()), pass_to_minecraft: false };
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut greeting = [0; 2];
            socket.read_exact(&mut greeting).await.unwrap();
            assert_eq!(greeting[0], 5);
            let mut methods = vec![0; greeting[1] as usize];
            socket.read_exact(&mut methods).await.unwrap();
            assert!(methods.contains(&2));
            socket.write_all(&[5, 2]).await.unwrap();
            let mut credentials = [0; 14];
            socket.read_exact(&mut credentials).await.unwrap();
            assert_eq!(&credentials, b"\x01\x04test\x07example");
            socket.write_all(&[1, 0]).await.unwrap();
            let mut connect = [0; 10];
            socket.read_exact(&mut connect).await.unwrap();
            assert_eq!(&connect[..4], &[5, 1, 0, 1]);
            socket.write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 0]).await.unwrap();
            let mut request = [0; 2048];
            let n = socket.read(&mut request).await.unwrap();
            assert!(String::from_utf8_lossy(&request[..n]).starts_with("GET /test HTTP/1.1"));
            socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok").await.unwrap();
        });
        let auth = crate::proxy_auth::ProxyAuth { username: "test".to_owned(), password: "example".to_owned() };
        let response = http_client_with_proxy_auth(&proxy, Some(&auth)).unwrap().get("http://127.0.0.1:4242/test").send().await.unwrap();
        assert_eq!(response.text().await.unwrap(), "ok");
        server.await.unwrap();
    }

    fn sha1_of(data: &[u8]) -> Checksum {
        Checksum::Sha1(hex::encode(Sha1::digest(data)))
    }

    #[tokio::test]
    async fn write_body_verifies_checksum() {
        let dir = tempfile::tempdir().unwrap();
        let tmp = dir.path().join("a.part");
        let chunks = || stream::iter([Ok::<_, reqwest::Error>(b"he".to_vec()), Ok(b"llo".to_vec())]);

        write_body(chunks(), &tmp, Some(&sha1_of(b"hello")), "u").await.unwrap();
        assert_eq!(std::fs::read(&tmp).unwrap(), b"hello");
        let error = write_body(chunks(), &tmp, Some(&sha1_of(b"other")), "u").await.unwrap_err();
        assert!(matches!(error, Error::HashMismatch { .. }));
    }

    #[tokio::test]
    async fn place_file_replaces_or_fails() {
        let dir = tempfile::tempdir().unwrap();
        let tmp = dir.path().join("a.part");
        // A directory cannot be replaced by a file, which stands in for a failing rename.
        let target = dir.path().join("a");
        std::fs::create_dir(&target).unwrap();
        std::fs::write(&tmp, b"hello").unwrap();
        assert!(place_file(&tmp, &target, Some(&sha1_of(b"hello"))).await.is_err());
        assert!(!tmp.exists());

        // A normal rename replaces the existing file.
        std::fs::remove_dir(&target).unwrap();
        std::fs::write(&target, b"hello").unwrap();
        std::fs::write(&tmp, b"hello").unwrap();
        place_file(&tmp, &target, Some(&sha1_of(b"hello"))).await.unwrap();
    }
}
