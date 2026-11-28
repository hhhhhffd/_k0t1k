//! Native Quilt Loader projects. Use Quilt's remapping plugin and published intermediary-v2
//! mappings for obfuscated games, or its no-remap plugin for official-name distributions.
use std::collections::BTreeMap;
use std::time::Duration;

use futures::StreamExt;
use serde::Deserialize;

use super::version_ok as token;
use crate::content::{Loader as ModLoader, modcompat};
use crate::workshop_runner::GradleRuntime;
use crate::{Error, Result};

const META: &str = "https://meta.quiltmc.org/v3/versions/";
const MAX_METADATA: usize = 8 * 1024 * 1024;

#[derive(Deserialize)]
struct LoaderRow {
    loader: Loader,
    intermediary: Option<Intermediary>,
    hashed: Option<Intermediary>,
}
#[derive(Deserialize)]
struct Loader {
    version: String,
}
#[derive(Deserialize)]
struct Intermediary {
    version: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Mapping {
    game_version: String,
    version: String,
    build: u32,
}

/// Quilt Meta deliberately omits intermediary and hashed artifacts for unobfuscated games.
/// Distinguish that from an unavailable combination: the chosen loader and actual game must
/// still be published, and older loaders cannot start such a game. Quilt Loader added the
/// modern MinecraftGameProvider rule in 0.30.0-beta.4 (upstream commit 0f604468d67e).
fn remap(minecraft: &str, loader_version: &str, rows: &[LoaderRow]) -> Result<bool> {
    let row = rows
        .iter()
        .find(|r| r.loader.version == loader_version)
        .ok_or_else(|| {
            Error::Other(format!(
                "Quilt Meta does not publish Loader {loader_version} for Minecraft {minecraft}"
            ))
        })?;
    if let Some(intermediary) = &row.intermediary {
        if intermediary.version == minecraft {
            return Ok(true);
        }
        return Err(Error::Other(format!(
            "Quilt intermediary metadata does not match Minecraft {minecraft}"
        )));
    }
    let modern = minecraft
        .split('.')
        .next()
        .and_then(|major| major.parse::<u32>().ok())
        .is_some_and(|major| major > 25)
        || minecraft.contains("unobfuscated");
    if !modern || row.hashed.is_some() {
        return Err(Error::Other(format!(
            "Quilt has no compatible intermediary mappings for Minecraft {minecraft}"
        )));
    }
    if modcompat::satisfies(
        ModLoader::Quilt,
        &[">=0.30.0-beta.4".into()],
        loader_version,
    ) != Some(true)
    {
        return Err(Error::Other(format!(
            "Minecraft {minecraft} needs Quilt Loader 0.30.0-beta.4 or later for official game names"
        )));
    }
    Ok(false)
}

fn scaffold(
    minecraft: &str,
    loader_version: &str,
    java_major: u32,
    rows: &[LoaderRow],
    mappings: &[Mapping],
) -> Result<(GradleRuntime, BTreeMap<String, Vec<u8>>)> {
    if !token(minecraft) || !token(loader_version) || !(8..=25).contains(&java_major) {
        return Err(Error::Other(
            "Invalid Quilt target or unsupported Java version".into(),
        ));
    }
    let mapping = if remap(minecraft, loader_version, rows)? {
        Some(
            mappings
                .iter()
                .filter(|m| m.game_version == minecraft && token(&m.version))
                .max_by_key(|m| m.build)
                .ok_or_else(|| {
                    Error::Other(format!(
                        "Quilt has not published development mappings for Minecraft {minecraft}"
                    ))
                })?,
        )
    } else {
        None
    };
    let settings = r#"pluginManagement {
    repositories {
        maven { name = 'Quilt'; url = uri('https://maven.quiltmc.org/repository/release') }
        maven { name = 'Fabric'; url = uri('https://maven.fabricmc.net/') }
        gradlePluginPortal()
    }
}
rootProject.name = 'workshop-mod'
"#;
    let build = r#"plugins {
    id '@QUILT_LOOM@' version '1.15.1'
}

repositories {
    maven { name = 'Quilt'; url = uri('https://maven.quiltmc.org/repository/release') }
    maven { name = 'Fabric'; url = uri('https://maven.fabricmc.net/') }
    mavenCentral()
}

def manifest = new groovy.json.JsonSlurper().parse(file('src/main/resources/quilt.mod.json'))
def modId = manifest.quilt_loader?.id
if (!(modId instanceof String) || !(modId ==~ /[a-z][a-z0-9_-]{1,63}/)) {
    throw new GradleException('Invalid Quilt mod ID in src/main/resources/quilt.mod.json')
}
base { archivesName = modId }
if (file('src/client').isDirectory()) {
    loom {
        splitEnvironmentSourceSets()
        mods { register(modId) { sourceSet sourceSets.main; sourceSet sourceSets.client } }
    }
} else {
    loom { mods { register(modId) { sourceSet sourceSets.main } } }
}

dependencies {
    minecraft "com.mojang:minecraft:${minecraft_version}"
@MAPPINGS@    @MOD_IMPL@ "org.quiltmc:quilt-loader:${loader_version}"
    compileOnly fileTree(dir: 'libs', include: ['*.jar'])
    @MOD_COMPILE@ fileTree(dir: 'mod-libs', include: ['*.jar'])
}
java {
    sourceCompatibility = JavaVersion.toVersion(java_release)
    targetCompatibility = JavaVersion.toVersion(java_release)
}
tasks.withType(JavaCompile).configureEach {
    options.encoding = 'UTF-8'
    options.release = Integer.parseInt(java_release)
}
processResources {
    inputs.property 'modVersion', project.version.toString()
    filteringCharset = 'UTF-8'
    filesMatching('quilt.mod.json') {
        filter { line -> line.replace('${version}', project.version.toString()) }
    }
}
jar { from(fileTree(projectDir) { include 'LICENSE', 'LICENSE.*', 'NOTICE', 'NOTICE.*' }) }
"#;
    let build = if mapping.is_some() {
        build
            .replace("@QUILT_LOOM@", "org.quiltmc.loom.remap")
            .replace(
                "@MAPPINGS@",
                "    mappings \"org.quiltmc:quilt-mappings:${quilt_mappings}:intermediary-v2\"\n",
            )
            .replace("@MOD_IMPL@", "modImplementation")
            .replace("@MOD_COMPILE@", "modCompileOnly")
    } else {
        build
            .replace("@QUILT_LOOM@", "org.quiltmc.loom.no_remap")
            .replace("@MAPPINGS@", "")
            .replace("@MOD_IMPL@", "implementation")
            .replace("@MOD_COMPILE@", "compileOnly")
    };
    let mut properties = format!(
        "minecraft_version={minecraft}\nloader_version={loader_version}\njava_release={java_major}\nversion=1.0.0\n"
    );
    if let Some(mapping) = mapping {
        properties.push_str(&format!("quilt_mappings={}\n", mapping.version));
    }
    Ok((
        GradleRuntime::Modern,
        BTreeMap::from([
            ("settings.gradle".into(), settings.as_bytes().to_vec()),
            ("build.gradle".into(), build.as_bytes().to_vec()),
            ("gradle.properties".into(), properties.into_bytes()),
        ]),
    ))
}

pub(super) async fn build(
    client: &reqwest::Client,
    minecraft: &str,
    loader_version: &str,
    java_major: u32,
) -> Result<(GradleRuntime, BTreeMap<String, Vec<u8>>)> {
    if !token(minecraft) || !token(loader_version) || !(8..=25).contains(&java_major) {
        return Err(Error::Other(
            "Invalid Quilt target or unsupported Java version".into(),
        ));
    }
    let loader_url = format!("{META}loader/{minecraft}");
    let rows: Vec<LoaderRow> = serde_json::from_slice(&fetch(client, &loader_url).await?)?;
    let mappings = if remap(minecraft, loader_version, &rows)? {
        serde_json::from_slice::<Vec<Mapping>>(
            &fetch(client, &format!("{META}quilt-mappings/{minecraft}")).await?,
        )?
    } else {
        Vec::new()
    };
    scaffold(minecraft, loader_version, java_major, &rows, &mappings)
}

async fn fetch(client: &reqwest::Client, url: &str) -> Result<Vec<u8>> {
    let http = |source| Error::Http {
        url: url.into(),
        source,
    };
    let response = client
        .get(url)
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
        return Err(Error::Other("Quilt metadata exceeds the size limit".into()));
    }
    let mut bytes = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(http)?;
        if chunk.len() > MAX_METADATA - bytes.len() {
            return Err(Error::Other("Quilt metadata exceeds the size limit".into()));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_loader_and_gradle_values() {
        let rows: Vec<LoaderRow> = serde_json::from_str(
            r#"[{"loader":{"version":"0.26.3"},"intermediary":{"version":"1.20.6"}}]"#,
        )
        .unwrap();
        let mappings: Vec<Mapping> = serde_json::from_str(
            r#"[{"gameVersion":"1.20.6","version":"1.20.6+build.6","build":6},{"gameVersion":"1.20.6","version":"1.20.6+build.4","build":4},{"gameVersion":"other","version":"bad","build":999}]"#,
        )
        .unwrap();
        let (runtime, files) = scaffold("1.20.6", "0.26.3", 21, &rows, &mappings).unwrap();
        assert_eq!(runtime, GradleRuntime::Modern);
        let gradle = std::str::from_utf8(&files["build.gradle"]).unwrap();
        assert!(gradle.contains("org.quiltmc:quilt-loader"));
        assert!(gradle.contains("org.quiltmc:quilt-mappings"));
        assert!(!gradle.contains("fabric.mod.json"));
        assert!(
            std::str::from_utf8(&files["gradle.properties"])
                .unwrap()
                .contains("quilt_mappings=1.20.6+build.6\n")
        );
        for bad in ["0.26.4", "0.26.3\ninjected=true", "../x"] {
            assert!(scaffold("1.20.6", bad, 21, &rows, &mappings).is_err());
        }
        assert!(scaffold("1.20.1", "0.26.3", 17, &rows, &mappings).is_err());
    }

    #[test]
    fn official_names_need_no_mapping_artifact_and_a_compatible_native_loader() {
        let rows: Vec<LoaderRow> = serde_json::from_str(
            r#"[{"loader":{"version":"0.30.2"}},{"loader":{"version":"0.29.2"}}]"#,
        )
        .unwrap();
        let (_, files) = scaffold("26.3", "0.30.2", 25, &rows, &[]).unwrap();
        let script = std::str::from_utf8(&files["build.gradle"]).unwrap();
        assert!(script.contains("id 'org.quiltmc.loom.no_remap'"));
        assert!(script.contains("implementation \"org.quiltmc:quilt-loader:${loader_version}\""));
        assert!(!script.contains("org.quiltmc:quilt-mappings"));
        assert!(scaffold("26.3", "0.29.2", 25, &rows, &[]).is_err());
        assert!(scaffold("1.21.11", "0.30.2", 21, &rows, &[]).is_err());
    }

    #[tokio::test]
    #[ignore = "requires Quilt Meta network access"]
    async fn resolves_published_quilt_targets() {
        let client = crate::download::http_client();
        for (game, loader, java) in [
            ("1.20.1", "0.26.3", 17),
            ("1.20.6", "0.26.3", 21),
            ("1.21.11", "0.29.1", 21),
            ("26.3", "0.30.2", 25),
        ] {
            let (_, files) = build(&client, game, loader, java).await.unwrap();
            assert!(
                std::str::from_utf8(&files["gradle.properties"])
                    .unwrap()
                    .contains(&format!("minecraft_version={game}\n"))
            );
        }
    }

    #[tokio::test]
    #[ignore = "requires network and Docker to build a native Quilt fixture"]
    async fn builds_native_quilt_mod() {
        build_fixture("1.20.6", "0.26.3", 21).await;
    }

    #[tokio::test]
    #[ignore = "requires network and Docker for a native Quilt no-remap build"]
    async fn builds_official_names_quilt_mod() {
        build_fixture("26.3", "0.30.2", 25).await;
    }

    async fn build_fixture(minecraft: &str, loader: &str, java: u32) {
        let client = crate::download::http_client();
        let (runtime, mut files) = build(&client, minecraft, loader, java).await.unwrap();
        let manifest = serde_json::json!({"schema_version":1,"quilt_loader":{"group":"example","id":"workshop_test","version":"1.0.0","intermediate_mappings":"net.fabricmc:intermediary","metadata":{"name":"Workshop Test"},"entrypoints":{"pre_launch":"example.WorkshopTest"},"depends":[{"id":"quilt_loader","versions":loader},{"id":"minecraft","versions":minecraft}]}});
        files.insert(
            "src/main/resources/quilt.mod.json".into(),
            manifest.to_string().into_bytes(),
        );
        files.insert("src/main/java/example/WorkshopTest.java".into(), b"package example;\nimport org.quiltmc.loader.api.ModContainer;\nimport org.quiltmc.loader.api.entrypoint.PreLaunchEntrypoint;\npublic class WorkshopTest implements PreLaunchEntrypoint { public void onPreLaunch(ModContainer mod) {} public static Class<?> serverType() { return net.minecraft.server.MinecraftServer.class; } }\n".to_vec());
        let workspace = crate::workshop_runner::GradleWorkspace::new().unwrap();
        let (_tx, cancel) = tokio::sync::watch::channel(false);
        let jars = workspace
            .build_with_runtime(runtime, &files, true, cancel, |line| eprintln!("{line}"))
            .await
            .unwrap();
        assert_eq!(jars.len(), 1);
        let project = crate::java_workshop::inspect_jar(&jars[0]).unwrap();
        assert_eq!(project.loader, ModLoader::Quilt);
        project
            .check_gradle_artifact_for(
                &jars[0],
                &project.sources,
                minecraft,
                ModLoader::Quilt,
                loader,
            )
            .unwrap();
        let mut jar = zip::ZipArchive::new(std::io::Cursor::new(&jars[0])).unwrap();
        let checked: serde_json::Value =
            serde_json::from_reader(jar.by_name("quilt.mod.json").unwrap()).unwrap();
        assert_eq!(checked["quilt_loader"]["id"], "workshop_test");
        assert_eq!(checked["quilt_loader"]["depends"][1]["versions"], minecraft);
        let mut class = Vec::new();
        std::io::Read::read_to_end(
            &mut jar.by_name("example/WorkshopTest.class").unwrap(),
            &mut class,
        )
        .unwrap();
        assert!(class.starts_with(b"\xca\xfe\xba\xbe"));
        for symbol in [
            b"org/quiltmc/loader/api/entrypoint/PreLaunchEntrypoint".as_slice(),
            b"net/minecraft/server/MinecraftServer",
        ] {
            assert!(class.windows(symbol.len()).any(|b| b == symbol));
        }
        assert!(jar.by_name("fabric.mod.json").is_err());
    }
}
