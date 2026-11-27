//! Pinned Minecraft compile classpaths for Java workshop builds.
//!
//! These JARs are compiler inputs only. They are never executed or exported.
//! External Minecraft dependencies, Fabric API and Yarn names are not provided.
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use futures::StreamExt;
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

use crate::error::IoContext;
use crate::{Error, Result};

struct Artifact {
    name: &'static str,
    url: &'static str,
    size: u64,
    hash: &'static str,
    sha256: bool,
}
const CLIENT_262: Artifact = Artifact {
    name: "minecraft-26.2-client.jar",
    url: "https://piston-data.mojang.com/v1/objects/2dc72797acbc1b63fc16a11c4ac393605f453754/client.jar",
    size: 39193383,
    hash: "2dc72797acbc1b63fc16a11c4ac393605f453754",
    sha256: false,
};
const CLIENT_12111: Artifact = Artifact {
    name: "minecraft-1.21.11-client.jar",
    url: "https://piston-data.mojang.com/v1/objects/ba2df812c2d12e0219c489c4cd9a5e1f0760f5bd/client.jar",
    size: 31152600,
    hash: "ba2df812c2d12e0219c489c4cd9a5e1f0760f5bd",
    sha256: false,
};
const MAPPINGS: Artifact = Artifact {
    name: "intermediary-1.21.11-v2.jar",
    url: "https://maven.fabricmc.net/net/fabricmc/intermediary/1.21.11/intermediary-1.21.11-v2.jar",
    size: 707972,
    hash: "f45b9530d0becae596fd48743e3ee1733cc2cdc69128cdb7d8d3571de163ab87",
    sha256: true,
};
const REMAPPER: Artifact = Artifact {
    name: "tiny-remapper-0.15.0-fat.jar",
    url: "https://maven.fabricmc.net/net/fabricmc/tiny-remapper/0.15.0/tiny-remapper-0.15.0-fat.jar",
    size: 842817,
    hash: "ca93f562ab05daea928c7b89a355188c068d6154c9f7f485e8704dbaf35bfd44",
    sha256: true,
};

fn fail(message: impl Into<String>) -> Error {
    Error::Other(message.into())
}

/// Namespace of a supported, pinned Minecraft target; all other versions are unsupported.
pub fn namespace(version: &str) -> Option<&'static str> {
    match version {
        "26.2" => Some("official"),
        "1.21.11" => Some("intermediary"),
        _ => None,
    }
}

/// Verified target classpath. For 1.21.11 the remapped JAR is ephemeral, not
/// accepted from the cache, and is removed when this value is dropped.
pub struct MinecraftClasspath {
    version: &'static str,
    major: u32,
    path: PathBuf,
    original: Option<&'static Artifact>,
    _temp: Option<PrivateDir>,
}
impl MinecraftClasspath {
    pub fn version(&self) -> &str {
        self.version
    }
    pub fn java_major(&self) -> u32 {
        self.major
    }
    pub fn namespace(&self) -> &'static str {
        namespace(self.version).expect("classpath has a supported target")
    }
    pub(crate) fn checked_path(&self) -> Result<&Path> {
        if let Some(artifact) = self.original {
            verify_file(&self.path, artifact)?;
        } else if !std::fs::symlink_metadata(&self.path)
            .at(&self.path)?
            .is_file()
        {
            return Err(fail("Remapped classpath missing"));
        }
        Ok(&self.path)
    }
}

/// Acquire only pinned, checksum-verified official artifacts; never run a game.
/// For 1.21.11 `java` must be a separately trusted absolute Java executable.
pub async fn prepare(
    client: &reqwest::Client,
    cache_dir: &Path,
    version: &str,
    java: &Path,
) -> Result<MinecraftClasspath> {
    match version {
        "26.2" => {
            let path = get(client, cache_dir, &CLIENT_262).await?;
            Ok(MinecraftClasspath {
                version: "26.2",
                major: 25,
                path,
                original: Some(&CLIENT_262),
                _temp: None,
            })
        }
        "1.21.11" => {
            if !java.is_absolute() {
                return Err(fail(
                    "An absolute trusted Java path is required for remapping",
                ));
            }
            let java = java.canonicalize().at(java)?;
            if !java.is_file() {
                return Err(fail("Trusted Java executable not found"));
            }
            let game = get(client, cache_dir, &CLIENT_12111).await?;
            let mappings = get(client, cache_dir, &MAPPINGS).await?;
            let remapper = get(client, cache_dir, &REMAPPER).await?;
            tokio::task::spawn_blocking(move || remap(java, game, mappings, remapper))
                .await
                .map_err(|e| fail(format!("Remapper task failed: {e}")))?
        }
        _ => Err(fail(format!(
            "Minecraft {version} has no verified workshop classpath; loader-only is a separate explicit fallback"
        ))),
    }
}

fn verify_file(path: &Path, artifact: &Artifact) -> Result<()> {
    let metadata = std::fs::symlink_metadata(path).at(path)?;
    if !metadata.is_file() || metadata.len() != artifact.size {
        return Err(fail(format!("Invalid cached artifact: {}", artifact.name)));
    }
    let mut file = std::fs::File::open(path).at(path)?;
    let mut sha1 = sha1::Sha1::new();
    let mut sha256 = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = file.read(&mut buf).at(path)?;
        if n == 0 {
            break;
        }
        total = total
            .checked_add(n as u64)
            .ok_or_else(|| fail("Artifact size overflow"))?;
        if total > artifact.size {
            return Err(fail(format!(
                "Invalid cached artifact size: {}",
                artifact.name
            )));
        }
        if artifact.sha256 {
            sha256.update(&buf[..n]);
        } else {
            sha1.update(&buf[..n]);
        }
    }
    let actual = if artifact.sha256 {
        hex::encode(sha256.finalize())
    } else {
        hex::encode(sha1.finalize())
    };
    if total != artifact.size || actual != artifact.hash {
        return Err(fail(format!("Checksum mismatch for {}", artifact.name)));
    }
    Ok(())
}

struct TempFile(PathBuf);
impl Drop for TempFile {
    fn drop(&mut self) {
        if let Err(e) = std::fs::remove_file(&self.0) {
            if e.kind() != std::io::ErrorKind::NotFound {
                tracing::warn!("Cannot remove temporary workshop file: {e}");
            }
        }
    }
}

async fn get(client: &reqwest::Client, cache_dir: &Path, artifact: &Artifact) -> Result<PathBuf> {
    tokio::fs::create_dir_all(cache_dir).await.at(cache_dir)?;
    let dir = cache_dir.canonicalize().at(cache_dir)?;
    let path = dir.join(artifact.name);
    if path.exists() {
        verify_file(&path, artifact)?;
        return Ok(path);
    }
    let response = client
        .get(artifact.url)
        .timeout(Duration::from_secs(180))
        .send()
        .await
        .map_err(|e| fail(format!("Download {}: {e}", artifact.name)))?
        .error_for_status()
        .map_err(|e| fail(format!("Download {}: {e}", artifact.name)))?;
    if response
        .content_length()
        .is_some_and(|n| n != artifact.size)
    {
        return Err(fail(format!(
            "Unexpected download size for {}",
            artifact.name
        )));
    }
    let temp = TempFile(dir.join(format!(".workshop-{}.part", uuid::Uuid::new_v4())));
    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp.0)
        .await
        .at(&temp.0)?;
    let mut stream = response.bytes_stream();
    let mut total = 0u64;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| fail(format!("Download {}: {e}", artifact.name)))?;
        total = total
            .checked_add(chunk.len() as u64)
            .ok_or_else(|| fail("Download size overflow"))?;
        if total > artifact.size {
            return Err(fail(format!(
                "Download exceeds size limit: {}",
                artifact.name
            )));
        }
        file.write_all(&chunk).await.at(&temp.0)?;
    }
    file.flush().await.at(&temp.0)?;
    drop(file);
    verify_file(&temp.0, artifact)?;
    match std::fs::hard_link(&temp.0, &path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => verify_file(&path, artifact)?,
        Err(e) => {
            return Err(Error::Io {
                path: path.clone(),
                source: e,
            });
        }
    }
    Ok(path)
}

struct PrivateDir(PathBuf);
impl PrivateDir {
    fn new() -> Result<Self> {
        let path = std::env::temp_dir().join(format!(
            "k0t1k-minecraft-classpath-{}",
            uuid::Uuid::new_v4()
        ));
        let mut dir = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            dir.mode(0o700);
        }
        dir.create(&path).at(&path)?;
        Ok(Self(path))
    }
}
impl Drop for PrivateDir {
    fn drop(&mut self) {
        if let Err(e) = std::fs::remove_dir_all(&self.0) {
            tracing::warn!("Cannot remove temporary Minecraft classpath: {e}");
        }
    }
}

fn remap(
    java: PathBuf,
    game: PathBuf,
    mappings: PathBuf,
    remapper: PathBuf,
) -> Result<MinecraftClasspath> {
    use std::process::{Command, Stdio};
    verify_file(&game, &CLIENT_12111)?;
    verify_file(&mappings, &MAPPINGS)?;
    verify_file(&remapper, &REMAPPER)?;
    let dir = PrivateDir::new()?;
    let tiny_path = dir.0.join("mappings.tiny");
    let mut archive = zip::ZipArchive::new(std::fs::File::open(&mappings).at(&mappings)?)?;
    let entry = archive.by_name("mappings/mappings.tiny")?;
    if entry.size() > 8 * 1024 * 1024 {
        return Err(fail("Mappings exceed size limit"));
    }
    let mut data = Vec::new();
    entry
        .take(8 * 1024 * 1024 + 1)
        .read_to_end(&mut data)
        .map_err(|e| fail(e.to_string()))?;
    if data.len() > 8 * 1024 * 1024 || !data.starts_with(b"tiny\t2\t0\tofficial\tintermediary\n") {
        return Err(fail("Unexpected mappings format"));
    }
    std::fs::write(&tiny_path, data).at(&tiny_path)?;
    let output = dir.0.join("intermediary.jar");
    let log_path = dir.0.join("remapper.log");
    let log = std::fs::File::create(&log_path).at(&log_path)?;
    let log2 = log.try_clone().at(&log_path)?;
    let mut cmd = Command::new(&java);
    cmd.env_clear()
        .current_dir(&dir.0)
        .args(["-Xmx768m", "-XX:ActiveProcessorCount=2", "-jar"])
        .arg(crate::java_workshop::jdk_argument_path(&remapper)?)
        .arg(crate::java_workshop::jdk_argument_path(&game)?)
        .arg(crate::java_workshop::jdk_argument_path(&output)?)
        .arg(crate::java_workshop::jdk_argument_path(&tiny_path)?)
        .args(["official", "intermediary"])
        .stdin(Stdio::null())
        .stdout(Stdio::from(log))
        .stderr(Stdio::from(log2));
    #[cfg(windows)]
    if let Some(root) = std::env::var_os("SystemRoot") {
        cmd.env("SystemRoot", root);
    }
    let mut child = cmd.spawn().at(&java)?;
    let deadline = Instant::now() + Duration::from_secs(120);
    let status = loop {
        if let Some(status) = child.try_wait().at(&java)? {
            break status;
        }
        if Instant::now() >= deadline {
            child.kill().at(&java)?;
            child.wait().at(&java)?;
            return Err(fail("Minecraft remapping timed out"));
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    if !status.success() {
        let mut data = Vec::new();
        std::fs::File::open(&log_path)
            .at(&log_path)?
            .take(65536)
            .read_to_end(&mut data)
            .at(&log_path)?;
        return Err(fail(format!(
            "Minecraft remapping failed: {}",
            String::from_utf8_lossy(&data)
        )));
    }
    let meta = std::fs::symlink_metadata(&output).at(&output)?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > 128 * 1024 * 1024 {
        return Err(fail("Invalid remapped Minecraft JAR"));
    }
    Ok(MinecraftClasspath {
        version: "1.21.11",
        major: 21,
        path: output,
        original: None,
        _temp: Some(dir),
    })
}
