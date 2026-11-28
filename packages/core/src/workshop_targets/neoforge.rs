//! Editable NeoForge ModDevGradle project, resolved against the publisher's module metadata.
use std::{collections::BTreeMap, time::Duration};

use futures::StreamExt;
use serde::Deserialize;

use crate::{Error, Result, workshop_runner::GradleRuntime};

const MAX_METADATA: usize = 8 * 1024 * 1024;

#[derive(Deserialize)]
struct Module {
    component: Component,
    variants: Vec<Variant>,
}
#[derive(Deserialize)]
struct Component {
    group: String,
    module: String,
    version: String,
}
#[derive(Deserialize)]
struct Variant {
    name: String,
    #[serde(default)]
    dependencies: Vec<Dependency>,
}
#[derive(Deserialize)]
struct Dependency {
    group: String,
    module: String,
    version: RequiredVersion,
}
#[derive(Deserialize)]
struct RequiredVersion {
    requires: String,
}

fn fail(message: impl Into<String>) -> Error {
    Error::Other(message.into())
}

fn token(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b".+_-".contains(&c))
        && !s.contains("..")
}

fn validate_module(bytes: &[u8], minecraft: &str, loader: &str) -> Result<()> {
    let module: Module = serde_json::from_slice(bytes)
        .map_err(|e| fail(format!("Invalid NeoForge module metadata: {e}")))?;
    if module.component.group != "net.neoforged"
        || module.component.module != "neoforge"
        || module.component.version != loader
    {
        return Err(fail(
            "NeoForge module coordinate does not match the selected version",
        ));
    }
    let games: Vec<_> = module
        .variants
        .iter()
        .filter(|v| v.name == "modDevBundle")
        .flat_map(|v| &v.dependencies)
        .filter(|d| d.group == "net.neoforged" && d.module == "neoform")
        .collect();
    if games.len() != 1
        || games[0]
            .version
            .requires
            .rsplit_once('-')
            .map(|(game, _)| game)
            != Some(minecraft)
    {
        return Err(fail(format!(
            "NeoForge {loader} does not provide a ModDev bundle for Minecraft {minecraft}"
        )));
    }
    Ok(())
}

fn scaffold(
    minecraft: &str,
    loader: &str,
    java: u32,
) -> Result<(GradleRuntime, BTreeMap<String, Vec<u8>>)> {
    let runtime = match java {
        17 => GradleRuntime::Gradle8Java17,
        21 => GradleRuntime::Gradle8Java21,
        25 => GradleRuntime::Modern,
        _ => {
            return Err(fail(format!(
                "Unsupported Java version {java} for NeoForge"
            )));
        }
    };
    if !token(minecraft) || !token(loader) {
        return Err(fail("Invalid Minecraft or NeoForge version"));
    }
    let properties = format!(
        "minecraft_version={minecraft}\nneo_version={loader}\njava_release={java}\nversion=1.0.0\n"
    );
    Ok((runtime, BTreeMap::from([
        ("settings.gradle".into(), b"pluginManagement { repositories { gradlePluginPortal() } }\nrootProject.name = 'workshop-mod'\n".to_vec()),
        ("gradle.properties".into(), properties.into_bytes()),
        ("build.gradle".into(), BUILD.as_bytes().to_vec()),
    ])))
}

/// Validate the exact published NeoForge coordinate and its Minecraft dependency before scaffolding.
pub(super) async fn build(
    client: &reqwest::Client,
    minecraft: &str,
    loader_version: &str,
    java_major: u32,
) -> Result<(GradleRuntime, BTreeMap<String, Vec<u8>>)> {
    let result = scaffold(minecraft, loader_version, java_major)?;
    let url = format!(
        "https://maven.neoforged.net/releases/net/neoforged/neoforge/{loader_version}/neoforge-{loader_version}.module"
    );
    let http = |source| Error::Http {
        url: url.clone(),
        source,
    };
    let response = client
        .get(&url)
        .timeout(Duration::from_secs(35))
        .send()
        .await
        .map_err(http)?
        .error_for_status()
        .map_err(http)?;
    if response
        .content_length()
        .is_some_and(|n| n > MAX_METADATA as u64)
    {
        return Err(fail("NeoForge module metadata exceeds the size limit"));
    }
    let mut stream = response.bytes_stream();
    let mut bytes = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(http)?;
        if chunk.len() > MAX_METADATA - bytes.len() {
            return Err(fail("NeoForge module metadata exceeds the size limit"));
        }
        bytes.extend_from_slice(&chunk);
    }
    validate_module(&bytes, minecraft, loader_version)?;
    Ok(result)
}

// ModDevGradle uses the exact NeoForge bundle; source and descriptor belong to the caller.
const BUILD: &str = r#"plugins {
    id 'java-library'
    id 'net.neoforged.moddev' version '2.0.148'
}

base { archivesName = 'workshop-mod' }
neoForge { version = project.neo_version }
repositories { mavenCentral() }
dependencies {
    compileOnly fileTree(dir: 'libs', include: ['*.jar'])
    compileOnly fileTree(dir: 'mod-libs', include: ['*.jar'])
}
java {
    sourceCompatibility = JavaVersion.toVersion(java_release)
    targetCompatibility = JavaVersion.toVersion(java_release)
}
tasks.withType(JavaCompile).configureEach {
    options.encoding = 'UTF-8'
    options.release = Integer.parseInt(java_release)
}
jar {
    from(fileTree(projectDir) { include 'LICENSE', 'LICENSE.*', 'NOTICE', 'NOTICE.*' })
}
"#;

#[cfg(test)]
mod tests {
    use super::*;

    fn module(loader: &str, neoform: &str) -> Vec<u8> {
        serde_json::json!({"component":{"group":"net.neoforged","module":"neoforge","version":loader},"variants":[{"name":"modDevBundle","dependencies":[{"group":"net.neoforged","module":"neoform","version":{"requires":neoform}}]}]}).to_string().into_bytes()
    }

    #[test]
    fn exact_published_game_not_version_prefix_guessing() {
        assert!(
            validate_module(
                &module("21.1.267", "1.21.1-20240808.144430"),
                "1.21.1",
                "21.1.267"
            )
            .is_ok()
        );
        assert!(validate_module(&module("26.2.0.95", "26.2-2"), "26.2", "26.2.0.95").is_ok());
        assert!(validate_module(&module("26.1.2.130", "26.1.2-1"), "26.1", "26.1.2.130").is_err());
        assert!(
            validate_module(
                &module("21.1.267", "1.21.1-20240808.144430"),
                "1.21.1",
                "21.1.268"
            )
            .is_err()
        );
    }

    // Explicit opt-in: downloads a Gradle image and published NeoForge dependencies.
    #[tokio::test]
    #[ignore]
    async fn builds_authored_neoforge_mod_with_dependency() {
        let client = reqwest::Client::new();
        let (runtime, mut files) = build(&client, "1.21.1", "21.1.267", 21).await.unwrap();
        files.get_mut("build.gradle").unwrap().extend_from_slice(
            b"\ndependencies { implementation 'org.apache.commons:commons-lang3:3.14.0' }\n",
        );
        files.insert(
            "src/main/java/example/WorkshopMod.java".into(),
            br#"package example;
import net.neoforged.fml.common.Mod;
import org.apache.commons.lang3.StringUtils;
@Mod("workshoptest")
public class WorkshopMod {
    public WorkshopMod() { if (StringUtils.isBlank("workshop")) throw new IllegalStateException(); }
}
"#
            .to_vec(),
        );
        files.insert(
            "src/main/resources/META-INF/neoforge.mods.toml".into(),
            br#"modLoader="javafml"
loaderVersion="[1,)"
license="MIT"
[[mods]]
modId="workshoptest"
version="1.0.0"
displayName="Workshop Test"
"#
            .to_vec(),
        );
        let workspace = crate::workshop_runner::GradleWorkspace::new().unwrap();
        let (_tx, cancel) = tokio::sync::watch::channel(false);
        let jars = workspace
            .build_with_runtime(runtime, &files, true, cancel, |s| eprintln!("{s}"))
            .await
            .unwrap();
        assert_eq!(jars.len(), 1);
        let mut jar = zip::ZipArchive::new(std::io::Cursor::new(&jars[0])).unwrap();
        assert!(jar.by_name("example/WorkshopMod.class").is_ok());
        assert!(jar.by_name("META-INF/neoforge.mods.toml").is_ok());
    }

    #[test]
    fn rejects_unsafe_versions_and_unknown_runtime() {
        assert!(scaffold("1.21.1", "../evil", 21).is_err());
        assert!(scaffold("1.21.1", "21.1.267", 8).is_err());
        let (_, files) = scaffold("1.21.1", "21.1.267", 21).unwrap();
        let build = std::str::from_utf8(&files["build.gradle"]).unwrap();
        assert!(build.contains("net.neoforged.moddev"));
        assert!(build.contains("mod-libs"));
    }
}
