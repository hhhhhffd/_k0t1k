//! One isolated Gradle workbench per open draft. Project paths are never host mounts:
//! the reviewed snapshot enters a fresh Linux container over stdin; JARs leave over stdout.
use std::collections::{BTreeMap, HashSet};
use std::ffi::OsString;
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;
use tokio::sync::{Mutex, watch};
use tokio::time::{Instant, timeout};
use uuid::Uuid;

use crate::{Error, Result};

/// Published multi-architecture digest, not a floating tag. No wrapper from the project is run.
pub const GRADLE_IMAGE: &str =
    "gradle:9.8.2-jdk25@sha256:e46e15353757ef9c9be0197a243653e88d25ebcd4c3c841057cf839c11fcf898";
// Forge's Mavenizer uses a Java 8 JDK for its access transformer and side stripper, even
// on modern Minecraft. Keep it read-only; do not make downloaded cache entries executable.
const FORGE_JDK8_IMAGE: &str =
    "eclipse-temurin:8-jdk@sha256:238468a6b1e411e775bf264e639189a938eb0e887f16a2dea027c854c616b4f1";
const GRADLE8_JDK21_IMAGE: &str =
    "gradle:8.14.3-jdk21@sha256:21bd311ed01360c189b8870c6b6e988199ff10f72d445d02fb39d3cff9da91d7";
/// Selected by the loader's verified development kit, never an image name supplied by a project.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum GradleRuntime {
    Modern,
    ModernForge,
    ModernForge21,
    Gradle8Java21,
    Gradle8Java17,
}
impl GradleRuntime {
    pub fn image(self) -> &'static str {
        match self {
            Self::Modern | Self::ModernForge | Self::ModernForge21 => GRADLE_IMAGE,
            Self::Gradle8Java21 => GRADLE8_JDK21_IMAGE,
            Self::Gradle8Java17 => {
                "gradle:8.14.3-jdk17@sha256:ce50078d456e497bc86b76d386503e84aa45416d85069ad66bc072bf07566b25"
            }
        }
    }
    fn extra_jdks(self) -> &'static [(u8, &'static str)] {
        match self {
            Self::ModernForge => &[(8, FORGE_JDK8_IMAGE)],
            Self::ModernForge21 => &[(8, FORGE_JDK8_IMAGE), (21, GRADLE8_JDK21_IMAGE)],
            _ => &[],
        }
    }
    fn cache_file(self) -> &'static str {
        match self {
            Self::Modern => "dependencies.tar",
            Self::ModernForge => "forge-gradle9.tar",
            Self::ModernForge21 => "forge-gradle9-java21.tar",
            Self::Gradle8Java21 => "gradle8-jdk21.tar",
            Self::Gradle8Java17 => "gradle8-jdk17.tar",
        }
    }
}
const JOB_LIMIT: Duration = Duration::from_secs(25 * 60);
const CACHE_LIMIT: u64 = 3 * 1024 * 1024 * 1024;
const SNAPSHOT_LIMIT: usize = 192 * 1024 * 1024;
const OUTPUT_LIMIT: usize = 128 * 1024 * 1024;
const MAX_ARTIFACTS: usize = 8;
const LOG_HEAD: usize = 3 * 1024;
const LOG_TAIL: usize = 12 * 1024;
const OWNER_LABEL: &str = "dev.k0t1k.workshop.job";
const JAR: &str = "/opt/java/openjdk/bin/jar";
const CACHE: &str = "/home/gradle/.gradle";

fn fail(s: impl Into<String>) -> Error {
    Error::Other(s.into())
}

/// The cache is an opaque, size-bounded tar belonging only to this draft. It is *never*
/// extracted on the host. No container, daemon, writable mount or credentials are shared
/// between drafts. A failed Java compile can still prime dependencies for an offline repair.
pub struct GradleWorkspace {
    dir: Arc<PrivateDir>,
    gate: Mutex<()>,
}

struct PrivateDir(PathBuf);
impl Drop for PrivateDir {
    fn drop(&mut self) {
        if let Err(e) = std::fs::remove_dir_all(&self.0) {
            tracing::warn!("Could not remove private Gradle work area: {e}");
        }
    }
}

impl GradleWorkspace {
    pub fn new() -> Result<Self> {
        Self::new_in(&dirs::cache_dir().unwrap_or_else(std::env::temp_dir))
    }

    pub fn new_in(base: &Path) -> Result<Self> {
        std::fs::create_dir_all(base)
            .map_err(|e| fail(format!("Cannot prepare the local Gradle work area: {e}")))?;
        let dir = base.join(format!("k0t1k-gradle-{}", Uuid::new_v4().simple()));
        let mut opts = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            opts.mode(0o700);
        }
        opts.create(&dir)
            .map_err(|e| fail(format!("Cannot create a private Gradle work area: {e}")))?;
        Ok(Self {
            dir: Arc::new(PrivateDir(dir)),
            gate: Mutex::new(()),
        })
    }

    pub async fn build<F: Fn(&str) + Send + Sync>(
        &self,
        files: &BTreeMap<String, Vec<u8>>,
        allow_network: bool,
        cancel: watch::Receiver<bool>,
        progress: F,
    ) -> Result<Vec<Vec<u8>>> {
        self.build_with_runtime(
            GradleRuntime::Modern,
            files,
            allow_network,
            cancel,
            progress,
        )
        .await
    }

    pub async fn build_with_runtime<F: Fn(&str) + Send + Sync>(
        &self,
        runtime: GradleRuntime,
        files: &BTreeMap<String, Vec<u8>>,
        allow_network: bool,
        cancel: watch::Receiver<bool>,
        progress: F,
    ) -> Result<Vec<Vec<u8>>> {
        let _guard = self
            .gate
            .try_lock()
            .map_err(|_| fail("Another build is already running for this project"))?;
        if *cancel.borrow() {
            return Err(fail("Build canceled"));
        }
        let docker = Docker::local(&self.dir)?;
        progress("Preparing the reviewed Gradle project");
        let snapshot = snapshot(files)?;
        let nonce = Uuid::new_v4().simple().to_string();
        let name = format!("k0t1k-workshop-{nonce}");
        let mut guard = Container {
            docker,
            name,
            nonce,
            active: true,
        };
        let build = self
            .run_inside(&guard, runtime, snapshot, allow_network, cancel, &progress)
            .await;
        let cleanup = guard.remove().await;
        match (build, cleanup) {
            (Ok(value), Ok(())) => Ok(value),
            (Err(error), Ok(())) | (Ok(_), Err(error)) => Err(error),
            (Err(error), Err(cleanup)) => Err(fail(format!("{error}\n{cleanup}"))),
        }
    }

    async fn run_inside(
        &self,
        guard: &Container,
        runtime: GradleRuntime,
        snapshot: Vec<u8>,
        allow_network: bool,
        mut cancel: watch::Receiver<bool>,
        progress: &(impl Fn(&str) + Send + Sync),
    ) -> Result<Vec<Vec<u8>>> {
        let deadline = Instant::now() + JOB_LIMIT;
        let docker = &guard.docker;
        progress(if allow_network {
            "Starting isolated Gradle (downloading its verified image if needed)"
        } else {
            "Starting isolated Gradle offline"
        });
        for &(major, image) in runtime.extra_jdks() {
            // Docker's --pull handles the main image, not image mounts. Only the explicit
            // network grant permits fetching this public, digest-pinned helper image.
            let inspect = docker
                .call(
                    &strings(&["image", "inspect", "--format", "{{.Id}}", image]),
                    Input::None,
                    Output::Text,
                    "Find Forge Java tool image",
                    &mut cancel,
                    deadline,
                )
                .await?;
            if !inspect.status.success() {
                if !allow_network {
                    return Err(fail(format!(
                        "Forge requires its verified Java {major} tool image. Start local Docker or allow downloading build dependencies for this run.\n{}",
                        inspect.message()
                    )));
                }
                docker
                    .checked(
                        &strings(&["image", "pull", image]),
                        Input::None,
                        Output::Text,
                        "Download Forge Java tool image",
                        &mut cancel,
                        deadline,
                    )
                    .await?;
            }
        }
        let args = sandbox_args(&guard.name, &guard.nonce, runtime, allow_network);
        let result = docker
            .call(
                &args,
                Input::None,
                Output::Text,
                "Start sandbox",
                &mut cancel,
                deadline,
            )
            .await?;
        if !result.status.success() {
            let hint = if allow_network {
                "Start a local Docker engine in Linux-container mode and check its available memory and network."
            } else {
                "Start a local Docker engine in Linux-container mode. The first build needs explicit permission to download the Gradle image and dependencies."
            };
            let image_hint = if !runtime.extra_jdks().is_empty() {
                " ForgeGradle 7 requires read-only image mounts (Docker Engine 28+ with image mounts enabled; stable since 29.7)."
            } else {
                ""
            };
            return Err(fail(format!(
                "Could not start the isolated Gradle build. {hint}{image_hint}\n{}",
                result.message()
            )));
        }
        let id = result.stdout.text()?.trim().to_owned();
        if id.len() != 64 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(fail("Docker returned an invalid container identity"));
        }

        // A prior build may have tainted its caches. Never restore them in a networked
        // container, another draft, or a normal Gradle home. Offline repairs reuse them.
        let cache = self.dir.0.join(runtime.cache_file());
        if !allow_network && cache.is_file() {
            progress("Restoring this draft's Gradle dependencies");
            let args = strings(&[
                "exec",
                "-i",
                "--workdir",
                CACHE,
                &id,
                "/usr/bin/tar",
                "--no-same-owner",
                "-xf",
                "-",
            ]);
            docker
                .checked(
                    &args,
                    Input::File(&cache),
                    Output::Text,
                    "Restore dependencies",
                    &mut cancel,
                    deadline,
                )
                .await?;
        }
        let args = strings(&["exec", "-i", "--workdir", "/work", &id, JAR, "--extract"]);
        docker
            .checked(
                &args,
                Input::Bytes(&snapshot),
                Output::Text,
                "Stage sources",
                &mut cancel,
                deadline,
            )
            .await?;
        drop(snapshot);
        progress("Gradle: assemble");
        let mut args = strings(&[
            "exec",
            "--workdir",
            "/work",
            &id,
            "/opt/gradle/bin/gradle",
            "--gradle-user-home",
            CACHE,
            "--no-daemon",
            "--console=plain",
            "--no-scan",
            "--max-workers=2",
            "-Dorg.gradle.java.installations.auto-download=false",
        ]);
        if !allow_network {
            args.push("--offline".into());
        }
        args.push("assemble".into());
        let compiled = docker
            .call(
                &args,
                Input::None,
                Output::Text,
                "Gradle assemble",
                &mut cancel,
                deadline,
            )
            .await?;
        // Save even on compiler errors, so the next attempt doesn't need network permission.
        if allow_network {
            progress("Saving this draft's isolated dependency cache");
            let pending = TemporaryFile(
                self.dir
                    .0
                    .join(format!("cache-{}.part", Uuid::new_v4().simple())),
            );
            let args = strings(&[
                "exec",
                "--workdir",
                CACHE,
                &id,
                "/usr/bin/tar",
                "--exclude=*.lock",
                "--exclude=*.part",
                "--exclude=groovy-dsl",
                "--exclude=kotlin-dsl",
                "--exclude=build-cache-*",
                "-cf",
                "-",
                "caches",
            ]);
            let saved = docker
                .checked(
                    &args,
                    Input::None,
                    Output::File(&pending.0, CACHE_LIMIT),
                    "Save dependencies",
                    &mut cancel,
                    deadline,
                )
                .await;
            match saved {
                Ok(_) => {
                    // Windows rename cannot replace an existing file. Both paths are private
                    // host-created files, not visible to the build or another draft.
                    #[cfg(windows)]
                    if cache.is_file() {
                        std::fs::remove_file(&cache).map_err(|e| {
                            fail(format!("Cannot replace the old draft cache: {e}"))
                        })?;
                    }
                    std::fs::rename(&pending.0, &cache)
                        .map_err(|e| fail(format!("Cannot store draft dependencies: {e}")))?;
                }
                Err(error) if !compiled.status.success() => {
                    return Err(fail(format!(
                        "Gradle assemble failed:\n{}\nDependency cache was not saved: {error}",
                        compiled.message()
                    )));
                }
                Err(error) => return Err(error),
            }
        }
        if !compiled.status.success() {
            return Err(fail(format!(
                "Gradle assemble failed:\n{}",
                compiled.message()
            )));
        }
        progress("Reading the newly assembled JAR");
        let args = strings(&[
            "exec",
            "--workdir",
            "/work",
            &id,
            "/bin/sh",
            "-ec",
            "exec /usr/bin/find . -xdev \\( -type d \\( -name .gradle -o -name .git -o -name src -o -name buildSrc \\) -prune \\) -o \\( -type f -path '*/build/libs/*.jar' -printf '%P\\0' \\)",
        ]);
        let entries = docker
            .checked(
                &args,
                Input::None,
                Output::Bytes(64 * 1024),
                "Locate built JAR",
                &mut cancel,
                deadline,
            )
            .await?;
        let mut names = Vec::new();
        for raw in entries
            .stdout
            .bytes()?
            .split(|b| *b == 0)
            .filter(|s| !s.is_empty())
        {
            let name =
                std::str::from_utf8(raw).map_err(|_| fail("Invalid filename in build/libs"))?;
            if safe_path(name)
                && let Some((dir, base)) = name.rsplit_once('/')
                && (dir == "build/libs" || dir.ends_with("/build/libs"))
                && production_jar(base)
            {
                names.push(name.to_owned());
            }
        }
        if names.is_empty() {
            return Err(fail(
                "Gradle finished without a production JAR in build/libs",
            ));
        }
        if names.len() > MAX_ARTIFACTS {
            return Err(fail("Too many production JAR candidates in build/libs"));
        }
        names.sort();
        let mut available = OUTPUT_LIMIT;
        let mut jars = Vec::new();
        for path in names {
            // Pin the physical output directory, then open the leaf with O_NOFOLLOW. No
            // container-provided name becomes host I/O, a shell program, or a Docker option.
            let args = strings(&[
                "exec",
                "--workdir",
                "/work",
                &id,
                "/bin/sh",
                "-ec",
                r#"dir=/work/${1%/*}; base=${1##*/}; cd -P "$dir" && test "$PWD" = "$dir" && test -f "$base" && exec /usr/bin/dd "if=$base" iflag=nofollow,nonblock bs=64K status=none"#,
                "read-jar",
                &path,
            ]);
            let result = docker
                .checked(
                    &args,
                    Input::None,
                    Output::Bytes(available),
                    "Read built JAR",
                    &mut cancel,
                    deadline,
                )
                .await?;
            let artifact = result.stdout.bytes()?;
            if !artifact.starts_with(b"PK\x03\x04") {
                return Err(fail("Gradle produced a file that is not a JAR"));
            }
            available -= artifact.len();
            jars.push(artifact);
        }
        if *cancel.borrow() {
            return Err(fail("Build canceled"));
        }
        Ok(jars)
    }
}

struct TemporaryFile(PathBuf);
impl Drop for TemporaryFile {
    fn drop(&mut self) {
        if let Err(e) = std::fs::remove_file(&self.0)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!("Could not remove temporary Gradle cache: {e}");
        }
    }
}

fn strings(args: &[&str]) -> Vec<OsString> {
    args.iter().map(OsString::from).collect()
}
fn sandbox_args(name: &str, nonce: &str, runtime: GradleRuntime, online: bool) -> Vec<OsString> {
    // Every filesystem writable by the project has a hard size limit. In particular,
    // override the image's declared Gradle VOLUME so no unbounded anonymous disk is used.
    let mut args = strings(&[
        "run",
        "--detach",
        "--rm",
        "--init",
        "--name",
        name,
        "--label",
        &format!("{OWNER_LABEL}={nonce}"),
        if online {
            "--pull=missing"
        } else {
            "--pull=never"
        },
        if online {
            "--network=bridge"
        } else {
            "--network=none"
        },
        "--read-only",
        "--cap-drop=ALL",
        "--security-opt=no-new-privileges",
        "--user=1000:1000",
        "--cpus=2",
        "--memory=5g",
        "--memory-swap=5g",
        "--pids-limit=384",
        "--ulimit",
        "core=0:0",
        "--log-driver=none",
        "--tmpfs",
        "/tmp:rw,nosuid,nodev,size=512m,mode=1777",
        "--tmpfs",
        "/work:rw,nosuid,nodev,size=1536m,uid=1000,gid=1000,mode=0700",
        "--tmpfs",
        "/home/gradle/.gradle:rw,nosuid,nodev,size=3072m,uid=1000,gid=1000,mode=0700",
        "--env",
        "HOME=/home/gradle",
        "--env",
        "GRADLE_USER_HOME=/home/gradle/.gradle",
        "--workdir",
        "/work",
    ]);
    for &(major, image) in runtime.extra_jdks() {
        let home = format!("/opt/workshop/jdk{major}");
        let mount =
            format!("type=image,src={image},dst={home},image-subpath=opt/java/openjdk,readonly");
        args.extend(strings(&[
            "--mount",
            &mount,
            "--env",
            &format!("JDK{major}={home}"),
        ]));
    }
    args.extend(strings(&[
        "--entrypoint",
        "/usr/bin/sleep",
        runtime.image(),
        "1800",
    ]));
    args
}

fn safe_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 512
        && !path.contains(['\\', ':', '\0'])
        && path.split('/').all(|part| {
            !part.is_empty() && part != "." && part != ".." && !part.chars().any(char::is_control)
        })
}
fn production_jar(name: &str) -> bool {
    let l = name.to_ascii_lowercase();
    !name.contains('/')
        && !name.starts_with('.')
        && safe_path(name)
        && l.ends_with(".jar")
        && ![
            "-sources.jar",
            "-source.jar",
            "-javadoc.jar",
            "-javadocs.jar",
            "-dev.jar",
            "-dev-shadow.jar",
            "-dev-all.jar",
            "-test.jar",
            "-tests.jar",
            "-test-fixtures.jar",
        ]
        .iter()
        .any(|ending| l.ends_with(ending))
}
fn snapshot(files: &BTreeMap<String, Vec<u8>>) -> Result<Vec<u8>> {
    if files.len() > 8192
        || ![
            "build.gradle",
            "build.gradle.kts",
            "settings.gradle",
            "settings.gradle.kts",
        ]
        .iter()
        .any(|key| files.contains_key(*key))
    {
        return Err(fail(
            "Expected a bounded Gradle project with root build or settings scripts",
        ));
    }
    let mut names = HashSet::new();
    let mut total = 0usize;
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (path, bytes) in files {
        let folded = path.to_ascii_lowercase();
        let reserved = folded
            .split('/')
            .any(|part| part == ".gradle" || part == ".git")
            || folded.starts_with("build/")
            || folded.contains("/build/libs/");
        if !safe_path(path) || reserved || !names.insert(folded) {
            return Err(fail(
                "Invalid, duplicate or prebuilt path in Gradle snapshot",
            ));
        }
        total = total
            .checked_add(bytes.len())
            .filter(|n| *n <= SNAPSHOT_LIMIT)
            .ok_or_else(|| fail("Gradle snapshot exceeds 192 MiB"))?;
        zip.start_file(path.as_str(), options)?;
        zip.write_all(bytes)
            .map_err(|e| fail(format!("Cannot stage Gradle snapshot: {e}")))?;
    }
    Ok(zip.finish()?.into_inner())
}

#[derive(Clone)]
struct Docker {
    binary: Arc<PathBuf>,
    config: Arc<PathBuf>,
    endpoint: Arc<str>,
    // An aborted build future schedules cleanup; the CLI's private config must outlive it.
    _private: Arc<PrivateDir>,
}
impl Docker {
    fn local(private: &Arc<PrivateDir>) -> Result<Self> {
        // Ignore DOCKER_HOST, the active context, Docker Desktop proxy forwarding, credentials
        // and third-party CLI plugins from ~/.docker. Never send source code to a remote daemon.
        #[cfg(target_os = "windows")]
        let candidates: Vec<PathBuf> = ["ProgramW6432", "ProgramFiles"]
            .iter()
            .filter_map(std::env::var_os)
            .map(|p| PathBuf::from(p).join("Docker/Docker/resources/bin/docker.exe"))
            .collect();
        #[cfg(target_os = "macos")]
        let candidates = [
            PathBuf::from("/Applications/Docker.app/Contents/Resources/bin/docker"),
            PathBuf::from("/opt/homebrew/bin/docker"),
            PathBuf::from("/usr/local/bin/docker"),
        ];
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        let candidates = [
            PathBuf::from("/usr/bin/docker"),
            PathBuf::from("/usr/local/bin/docker"),
            PathBuf::from("/snap/bin/docker"),
        ];
        let binary = candidates.iter().find(|p| p.is_absolute() && p.is_file()).ok_or_else(|| fail("Install a local Docker engine in Linux-container mode to build this Gradle project"))?.clone();
        #[cfg(windows)]
        let endpoint = "npipe:////./pipe/docker_engine".to_owned();
        #[cfg(unix)]
        let endpoint = {
            let rootless =
                std::env::var_os("XDG_RUNTIME_DIR").map(|p| PathBuf::from(p).join("docker.sock"));
            let desktop = dirs::home_dir().map(|p| p.join(".docker/run/docker.sock"));
            let socket = [
                rootless,
                Some(PathBuf::from("/var/run/docker.sock")),
                desktop,
            ]
            .into_iter()
            .flatten()
            .find(|p| p.is_absolute() && p.exists())
            .ok_or_else(|| fail("No local Docker socket. Start Docker before building the mod"))?;
            format!(
                "unix://{}",
                socket
                    .to_str()
                    .ok_or_else(|| fail("Invalid Docker socket path"))?
            )
        };
        let config = private.0.join("docker-client");
        std::fs::create_dir_all(&config)
            .map_err(|e| fail(format!("Cannot prepare the isolated Docker client: {e}")))?;
        Ok(Self {
            binary: Arc::new(binary),
            config: Arc::new(config),
            endpoint: endpoint.into(),
            _private: private.clone(),
        })
    }

    fn command(&self, args: &[OsString]) -> Command {
        let mut cmd = Command::new(self.binary.as_ref());
        cmd.env_clear()
            .current_dir(self.config.as_ref())
            .arg("--config")
            .arg(self.config.as_ref())
            .arg("--host")
            .arg(self.endpoint.as_ref())
            .args(args)
            .env("HOME", self.config.as_ref())
            .env("DOCKER_CLI_HINTS", "false")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(windows)]
        {
            if let Some(root) = std::env::var_os("SystemRoot") {
                cmd.env("SystemRoot", &root).env("WINDIR", root);
            }
            cmd.env("USERPROFILE", self.config.as_ref())
                .env("TEMP", self.config.as_ref())
                .env("TMP", self.config.as_ref())
                .creation_flags(0x08000000);
        }
        cmd
    }

    async fn call(
        &self,
        args: &[OsString],
        input: Input<'_>,
        output: Output<'_>,
        phase: &str,
        cancel: &mut watch::Receiver<bool>,
        deadline: Instant,
    ) -> Result<Outcome> {
        if *cancel.borrow() {
            return Err(fail("Build canceled"));
        }
        let mut child = self
            .command(args)
            .spawn()
            .map_err(|e| fail(format!("{phase}: cannot start Docker: {e}")))?;
        let mut stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let stderr = child.stderr.take().expect("piped stderr");
        let send = async move {
            let wrote = match input {
                Input::None => Ok(()),
                Input::Bytes(buf) => stdin.write_all(buf).await,
                Input::File(path) => {
                    let mut file = tokio::fs::File::open(path).await?;
                    if file.metadata().await?.len() > CACHE_LIMIT {
                        return Err(std::io::Error::other("Draft cache exceeds its limit"));
                    }
                    tokio::io::copy(&mut file, &mut stdin).await.map(|_| ())
                }
            };
            match wrote {
                Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => Ok(()),
                other => other,
            }
        };
        let read = async {
            tokio::try_join!(
                send,
                capture(stdout, output),
                capture(stderr, Output::Text),
                child.wait()
            )
        };
        let stopped = async {
            loop {
                if *cancel.borrow_and_update() || cancel.changed().await.is_err() {
                    return;
                }
            }
        };
        let result = tokio::select! {
            result = read => result.map_err(|e| fail(format!("{phase}: {e}"))),
            _ = stopped => Err(fail(format!("{phase}: build canceled"))),
            _ = tokio::time::sleep_until(deadline) => Err(fail(format!("{phase}: build timed out"))),
        };
        match result {
            Ok(((), stdout, stderr, status)) => Ok(Outcome {
                stdout,
                stderr: stderr.text()?,
                status,
            }),
            Err(error) => {
                let _ = child.start_kill();
                let _ = timeout(Duration::from_secs(5), child.wait()).await;
                Err(error)
            }
        }
    }
    async fn checked(
        &self,
        args: &[OsString],
        input: Input<'_>,
        output: Output<'_>,
        phase: &str,
        cancel: &mut watch::Receiver<bool>,
        deadline: Instant,
    ) -> Result<Outcome> {
        let result = self
            .call(args, input, output, phase, cancel, deadline)
            .await?;
        if result.status.success() {
            Ok(result)
        } else {
            Err(fail(format!("{phase} failed:\n{}", result.message())))
        }
    }
}

enum Input<'a> {
    None,
    Bytes(&'a [u8]),
    File(&'a Path),
}
enum Output<'a> {
    Text,
    Bytes(usize),
    File(&'a Path, u64),
}
enum Captured {
    Text(String),
    Bytes(Vec<u8>),
    File,
}
impl Captured {
    fn text(self) -> Result<String> {
        match self {
            Self::Text(s) => Ok(s),
            _ => Err(fail("Expected text from Docker")),
        }
    }
    fn bytes(self) -> Result<Vec<u8>> {
        match self {
            Self::Bytes(b) => Ok(b),
            _ => Err(fail("Expected a binary response from Docker")),
        }
    }
}
struct Outcome {
    stdout: Captured,
    stderr: String,
    status: ExitStatus,
}
impl Outcome {
    fn message(&self) -> String {
        match &self.stdout {
            Captured::Text(s) if !s.is_empty() => format!("{s}\n{}", self.stderr),
            _ => self.stderr.clone(),
        }
    }
}
async fn capture(mut input: impl AsyncRead + Unpin, how: Output<'_>) -> std::io::Result<Captured> {
    let mut buf = [0u8; 16 * 1024];
    match how {
        Output::Text => {
            let mut head = Vec::new();
            let mut tail = Vec::new();
            let mut total = 0usize;
            loop {
                let n = input.read(&mut buf).await?;
                if n == 0 {
                    break;
                }
                total = total.saturating_add(n);
                let first = n.min(LOG_HEAD - head.len());
                head.extend_from_slice(&buf[..first]);
                tail.extend_from_slice(&buf[first..n]);
                if tail.len() > LOG_TAIL {
                    tail.drain(..tail.len() - LOG_TAIL);
                }
            }
            if total > head.len() + tail.len() {
                head.truncate(head.iter().rposition(|c| *c == b'\n').map_or(0, |n| n + 1));
                let skip = tail
                    .iter()
                    .position(|c| *c == b'\n')
                    .map_or(tail.len(), |n| n + 1);
                head.extend_from_slice(b"[build output truncated]\n");
                head.extend_from_slice(&tail[skip..]);
            } else {
                head.extend(tail);
            }
            Ok(Captured::Text(clean_log(&head)))
        }
        Output::Bytes(limit) => {
            let mut bytes = Vec::new();
            loop {
                let n = input.read(&mut buf).await?;
                if n == 0 {
                    break;
                }
                if bytes.len() + n > limit {
                    return Err(std::io::Error::other("Build output exceeds size limit"));
                }
                bytes.extend_from_slice(&buf[..n]);
            }
            Ok(Captured::Bytes(bytes))
        }
        Output::File(path, limit) => {
            let mut out = tokio::fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(path)
                .await?;
            let mut total = 0u64;
            loop {
                let n = input.read(&mut buf).await?;
                if n == 0 {
                    break;
                }
                total += n as u64;
                if total > limit {
                    return Err(std::io::Error::other(
                        "Gradle dependency cache exceeds size limit",
                    ));
                }
                out.write_all(&buf[..n]).await?;
            }
            out.flush().await?;
            Ok(Captured::File)
        }
    }
}
fn clean_log(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let mut out = String::new();
    for line in text.lines() {
        let lower = line.to_ascii_lowercase();
        if [
            "authorization:",
            "bearer ",
            "password",
            "api_key",
            "api-key",
            "access_token",
            "accesstoken",
            "secret=",
        ]
        .iter()
        .any(|s| lower.contains(s))
            || line.split_whitespace().any(|s| {
                s.split_once("://").is_some_and(|(_, rest)| {
                    rest.split('/')
                        .next()
                        .is_some_and(|authority| authority.contains('@'))
                })
            })
        {
            out.push_str("[sensitive line removed]");
        } else {
            out.extend(line.chars().filter(|c| !c.is_control() || *c == '\t'));
        }
        out.push('\n');
    }
    out
}

struct Container {
    docker: Docker,
    name: String,
    nonce: String,
    active: bool,
}
impl Container {
    async fn remove(&mut self) -> Result<()> {
        let result = remove_owned(&self.docker, &self.name, &self.nonce).await;
        if result.is_ok() {
            self.active = false;
        }
        result
    }
}
impl Drop for Container {
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let (docker, name, nonce) =
                (self.docker.clone(), self.name.clone(), self.nonce.clone());
            handle.spawn(async move {
                if let Err(error) = remove_owned(&docker, &name, &nonce).await {
                    tracing::warn!("{error}");
                }
            });
        }
    }
}
async fn remove_owned(docker: &Docker, name: &str, nonce: &str) -> Result<()> {
    let (_live, mut cancel) = watch::channel(false);
    let deadline = Instant::now() + Duration::from_secs(20);
    let format = format!("{{{{.Id}}}} {{{{index .Config.Labels \"{OWNER_LABEL}\"}}}}");
    let inspect = docker
        .call(
            &strings(&["container", "inspect", "--format", &format, name]),
            Input::None,
            Output::Text,
            "Inspect sandbox for cleanup",
            &mut cancel,
            deadline,
        )
        .await?;
    if !inspect.status.success() {
        let msg = inspect.message();
        if msg.to_ascii_lowercase().contains("no such") {
            return Ok(());
        }
        return Err(fail(format!(
            "Cannot verify the build container for cleanup: {msg}"
        )));
    }
    let id_label = inspect.stdout.text()?;
    let Some((id, label)) = id_label.trim().split_once(' ') else {
        return Err(fail("Cannot verify the build container identity"));
    };
    if label != nonce || id.len() != 64 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(fail(
            "Refusing to remove a container not owned by this build",
        ));
    }
    docker
        .checked(
            &strings(&["container", "rm", "--force", "--volumes", id]),
            Input::None,
            Output::Text,
            "Remove build container",
            &mut cancel,
            deadline,
        )
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sandbox_is_local_unprivileged_and_offline_unless_approved() {
        for (online, network, pull) in [
            (false, "--network=none", "--pull=never"),
            (true, "--network=bridge", "--pull=missing"),
        ] {
            let args = sandbox_args("name", "nonce", GradleRuntime::Modern, online)
                .into_iter()
                .map(|a| a.to_str().unwrap().to_owned())
                .collect::<Vec<_>>();
            for flag in [
                network,
                pull,
                "--cap-drop=ALL",
                "--security-opt=no-new-privileges",
                "--read-only",
                "--user=1000:1000",
                GRADLE_IMAGE,
            ] {
                assert!(args.iter().any(|v| v == flag));
            }
            assert!(!args.iter().any(|v| v == "-v"
                || v.starts_with("--mount")
                || v.contains("docker.sock")
                || v == "--privileged"));
        }
    }
    #[test]
    fn the_selected_runtime_controls_the_image_and_dependency_cache() {
        let mut caches = std::collections::HashSet::new();
        for runtime in [
            GradleRuntime::Modern,
            GradleRuntime::ModernForge,
            GradleRuntime::ModernForge21,
            GradleRuntime::Gradle8Java21,
            GradleRuntime::Gradle8Java17,
        ] {
            assert!(caches.insert(runtime.cache_file()));
            let args = sandbox_args("job", "nonce", runtime, false);
            for flag in [
                runtime.image(),
                "--network=none",
                "--pull=never",
                "--read-only",
                "--cap-drop=ALL",
                "--security-opt=no-new-privileges",
                "--user=1000:1000",
                "--memory=5g",
                "--memory-swap=5g",
                "--cpus=2",
            ] {
                assert!(args.iter().any(|value| value == flag));
            }
            assert!(!args.iter().filter_map(|a| a.to_str()).any(|a| a == "-v"
                || a.starts_with("--volume")
                || a == "--privileged"
                || a.contains("docker.sock")));
            let mounts: Vec<_> = args
                .windows(2)
                .filter(|a| a[0] == "--mount")
                .map(|a| a[1].to_str().unwrap())
                .collect();
            let jdk8 = format!(
                "type=image,src={FORGE_JDK8_IMAGE},dst=/opt/workshop/jdk8,image-subpath=opt/java/openjdk,readonly"
            );
            let jdk21 = format!(
                "type=image,src={GRADLE8_JDK21_IMAGE},dst=/opt/workshop/jdk21,image-subpath=opt/java/openjdk,readonly"
            );
            match runtime {
                GradleRuntime::ModernForge => assert_eq!(mounts, [jdk8]),
                GradleRuntime::ModernForge21 => {
                    assert_eq!(mounts, [jdk8, jdk21]);
                    assert!(args.iter().any(|v| v == "JDK21=/opt/workshop/jdk21"));
                }
                _ => assert!(mounts.is_empty()),
            }
        }
    }

    #[test]
    fn no_prebuilt_artifact_or_escaping_path_can_enter_snapshot() {
        for path in [
            "build/libs/fake.jar",
            "fabric/build/libs/fake.jar",
            "module/.gradle/anything",
            "../outside",
            "src/../x",
            "C:/gradle",
            "/tmp/test",
            "a\\b",
            ".gradle/init.gradle",
        ] {
            let files = BTreeMap::from([("build.gradle".into(), vec![]), (path.into(), vec![])]);
            assert!(snapshot(&files).is_err(), "{path}");
        }
        for jar in [
            "base-sources.jar",
            "base-dev.jar",
            "base-dev-shadow.jar",
            "base-javadoc.jar",
            "../../else.jar",
            ".file.jar",
        ] {
            assert!(!production_jar(jar));
        }
        assert!(production_jar("my-layout-1.0+1.20.1.jar"));
    }
    #[tokio::test]
    async fn binary_limits_and_diagnostics_are_bounded() {
        assert!(capture(&b"12345"[..], Output::Bytes(4)).await.is_err());
        let text = format!(
            "start\n{}\nAuthorization: Bearer private\ntail\n",
            "x".repeat(100000)
        );
        let out = capture(text.as_bytes(), Output::Text)
            .await
            .unwrap()
            .text()
            .unwrap();
        assert!(
            out.contains("start")
                && out.contains("tail")
                && out.contains("truncated")
                && !out.contains("private")
        );
    }
}
