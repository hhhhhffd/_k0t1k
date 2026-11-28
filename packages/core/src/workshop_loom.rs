//! Resolve a published Fabric development target and generate a regular, editable Gradle project.
//! Minecraft, Loader and Fabric API are selected from their publishers' metadata, not a launcher
//! table. Only the *build tool* is pinned: this Loom release targets the runner's Gradle 9.8/JDK 25.
use std::collections::BTreeMap;
use std::time::Duration;

use futures::StreamExt;
use reqwest::Url;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha1::{Digest, Sha1};

use crate::{Error, Result};

const LOOM_VERSION: &str = "1.19.6";
const RUNNER_JAVA: u32 = 25;
const MANIFEST: &str = "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";
const FABRIC_META: &str = "https://meta.fabricmc.net/v2/versions/";
// Fabric API's official Modrinth project. Its release records explicitly list compatible game IDs;
// e.g. not all historical releases name Minecraft in the Maven version suffix.
const FABRIC_API: &str = "https://api.modrinth.com/v2/project/P7dR8mSH/version";
const MAX_METADATA: usize = 8 * 1024 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LoomTarget {
    pub minecraft: String,
    pub loader_version: String,
    pub fabric_api: Option<String>,
    /// Early Fabric API releases were published as net.fabricmc:fabric rather than the modern module.
    #[serde(default)]
    pub legacy_api_module: bool,
    pub loom_version: String,
    pub java_major: u32,
    /// True for game distributions which need mapping from development names to intermediary.
    pub remap: bool,
    /// A Yarn v2 version only if Mojang did not publish named mappings for an obfuscated game.
    pub yarn: Option<String>,
}

fn fail(message: impl Into<String>) -> Error {
    Error::Other(message.into())
}

// These values become path segments/Maven versions/Gradle property values, never Gradle code.
fn version_token(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b".+_-".contains(&c))
        && !s.contains("..")
}

fn game_id(s: &str) -> bool {
    // Mojang's older pre-release IDs also contain spaces (e.g. `1.14 Pre-Release 1`).
    s.len() <= 128 && s.trim() == s && version_token(&s.replace(' ', "_"))
}

async fn fetch(client: &reqwest::Client, url: Url) -> Result<Vec<u8>> {
    let http = |source| Error::Http {
        url: url.to_string(),
        source,
    };
    let response = client
        .get(url.clone())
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
        return Err(fail(format!("Metadata exceeds the size limit: {url}")));
    }
    let mut data = Vec::new();
    let mut body = response.bytes_stream();
    while let Some(chunk) = body.next().await {
        let chunk = chunk.map_err(http)?;
        if chunk.len() > MAX_METADATA - data.len() {
            return Err(fail(format!("Metadata exceeds the size limit: {url}")));
        }
        data.extend_from_slice(&chunk);
    }
    Ok(data)
}

async fn json<T: DeserializeOwned>(client: &reqwest::Client, url: Url) -> Result<T> {
    serde_json::from_slice(&fetch(client, url.clone()).await?)
        .map_err(|err| fail(format!("Invalid metadata at {url}: {err}")))
}

fn fabric_url(kind: &str, minecraft: &str) -> Url {
    let mut url = Url::parse(FABRIC_META).expect("constant Fabric URL");
    url.path_segments_mut()
        .expect("https URL")
        .pop_if_empty()
        .push(kind)
        .push(minecraft);
    url
}

#[derive(Deserialize)]
struct GameIndex {
    versions: Vec<GameEntry>,
}
#[derive(Deserialize)]
struct GameEntry {
    id: String,
    url: String,
    sha1: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Game {
    id: String,
    java_version: JavaVersion,
    downloads: Downloads,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct JavaVersion {
    major_version: u32,
}
#[derive(Deserialize)]
struct Downloads {
    client_mappings: Option<serde_json::Value>,
}

fn version_url(entry: &GameEntry) -> Result<Url> {
    let url = Url::parse(&entry.url).map_err(|_| fail("Invalid Mojang version URL"))?;
    if url.scheme() != "https"
        || !matches!(
            url.host_str(),
            Some("piston-meta.mojang.com" | "launchermeta.mojang.com")
        )
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || !url.path().starts_with("/v1/packages/")
        || !url.path().ends_with(".json")
        || entry.sha1.len() != 40
        || !entry.sha1.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err(fail("Invalid entry in Mojang version index"));
    }
    Ok(url)
}

/// Original version document verified against Mojang's index; Forge also needs its client and libraries.
pub(super) async fn game_metadata(client: &reqwest::Client, minecraft: &str) -> Result<Vec<u8>> {
    let manifest: GameIndex =
        json(client, Url::parse(MANIFEST).expect("constant Mojang URL")).await?;
    let entry = manifest
        .versions
        .into_iter()
        .find(|v| v.id == minecraft)
        .ok_or_else(|| {
            fail(format!(
                "Minecraft {minecraft} is not in Mojang's published version index"
            ))
        })?;
    let url = version_url(&entry)?;
    let bytes = fetch(client, url.clone()).await?;
    let actual = hex::encode(Sha1::digest(&bytes));
    if !actual.eq_ignore_ascii_case(&entry.sha1) {
        return Err(Error::HashMismatch {
            url: url.to_string(),
            expected: entry.sha1,
            actual,
        });
    }
    Ok(bytes)
}

async fn game_info(client: &reqwest::Client, minecraft: &str) -> Result<Game> {
    let game: Game = serde_json::from_slice(&game_metadata(client, minecraft).await?)?;
    if game.id != minecraft {
        return Err(fail("Mojang version ID does not match the requested game"));
    }
    Ok(game)
}

#[derive(Deserialize)]
struct LoaderRow {
    loader: FabricVersion,
    intermediary: FabricVersion,
}
#[derive(Deserialize)]
struct FabricVersion {
    version: String,
    stable: bool,
}

fn choose_loader(
    rows: &[LoaderRow],
    minecraft: &str,
    requested: Option<&str>,
) -> Result<(String, bool)> {
    let row = if let Some(version) = requested {
        rows.iter()
            .find(|v| v.loader.version == version)
            .ok_or_else(|| {
                fail(format!(
                    "Fabric Loader {version} is not published for Minecraft {minecraft}"
                ))
            })?
    } else {
        rows.iter()
            .find(|v| v.loader.stable)
            .or_else(|| rows.first())
            .ok_or_else(|| {
                fail(format!(
                    "Fabric has not published a Loader for Minecraft {minecraft}"
                ))
            })?
    };
    if !version_token(&row.loader.version) || !game_id(&row.intermediary.version) {
        return Err(fail("Invalid Fabric Loader metadata"));
    }
    // The Fabric Meta launcher profile uses a placeholder intermediary:0.0.0 for unobfuscated
    // games; unlike parsing `1.x` vs `26.x`, this also handles snapshots and special releases.
    Ok((
        row.loader.version.clone(),
        row.intermediary.version != "0.0.0",
    ))
}

#[derive(Deserialize)]
struct FabricApiRelease {
    version_number: String,
    game_versions: Vec<String>,
    loaders: Vec<String>,
    version_type: String,
    date_published: String,
}

async fn api_version(client: &reqwest::Client, minecraft: &str) -> Result<(Option<String>, bool)> {
    let catalog_game = minecraft.replace(" Pre-Release ", "-pre").replace(' ', "-");
    let mut url = Url::parse(FABRIC_API).expect("constant Modrinth URL");
    url.query_pairs_mut()
        .append_pair("game_versions", &serde_json::to_string(&[&catalog_game])?)
        .append_pair("loaders", "[\"fabric\"]")
        .append_pair("include_changelog", "false");
    let releases: Vec<FabricApiRelease> = json(client, url).await?;
    let selected = releases
        .iter()
        .filter(|r| {
            r.game_versions.contains(&catalog_game) && r.loaders.iter().any(|l| l == "fabric")
        })
        .max_by_key(|r| {
            (
                match r.version_type.as_str() {
                    "release" => 2,
                    "beta" => 1,
                    _ => 0,
                },
                &r.date_published,
            )
        });
    let Some(release) = selected else {
        return Ok((None, false));
    };
    if !version_token(&release.version_number) {
        return Err(fail("Invalid Fabric API release version"));
    }
    // A published game-compatible Modrinth file alone does not guarantee a Gradle artifact.
    let v = &release.version_number;
    for (legacy, path) in [
        (
            false,
            format!("net/fabricmc/fabric-api/fabric-api/{v}/fabric-api-{v}.pom"),
        ),
        (true, format!("net/fabricmc/fabric/{v}/fabric-{v}.pom")),
    ] {
        let pom = format!("https://maven.fabricmc.net/{path}");
        let http = |source| Error::Http {
            url: pom.clone(),
            source,
        };
        let result = client
            .head(&pom)
            .timeout(Duration::from_secs(25))
            .send()
            .await
            .map_err(http)?;
        if result.status() == reqwest::StatusCode::NOT_FOUND {
            continue;
        }
        result.error_for_status().map_err(http)?;
        return Ok((Some(v.clone()), legacy));
    }
    Err(fail(format!(
        "Fabric API {v} for Minecraft {minecraft} has no published development artifact on Fabric Maven"
    )))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct YarnRow {
    game_version: String,
    version: String,
    build: u32,
}

/// Only requests public release metadata. No local JAR, source code or account data is sent.
pub async fn resolve(client: &reqwest::Client, minecraft: &str) -> Result<LoomTarget> {
    resolve_version(client, minecraft, None).await
}

pub(crate) async fn game_java_major(client: &reqwest::Client, minecraft: &str) -> Result<u32> {
    if !game_id(minecraft) {
        return Err(fail("Invalid Minecraft version ID"));
    }
    Ok(game_info(client, minecraft)
        .await?
        .java_version
        .major_version)
}

pub(crate) async fn resolve_version(
    client: &reqwest::Client,
    minecraft: &str,
    requested: Option<&str>,
) -> Result<LoomTarget> {
    if !game_id(minecraft) {
        return Err(fail("Invalid Minecraft version ID"));
    }
    let (game, rows, (fabric_api, legacy_api_module)) = tokio::try_join!(
        game_info(client, minecraft),
        json::<Vec<LoaderRow>>(client, fabric_url("loader", minecraft)),
        api_version(client, minecraft),
    )?;
    let (loader_version, remap) = choose_loader(&rows, minecraft, requested)?;
    let yarn = if remap && game.downloads.client_mappings.is_none() {
        let rows: Vec<YarnRow> = json(client, fabric_url("yarn", minecraft)).await?;
        Some(
            rows.into_iter()
                .filter(|r| r.game_version == minecraft && version_token(&r.version))
                .max_by_key(|r| r.build)
                .ok_or_else(|| {
                    fail(format!(
                        "No Mojang or Yarn mappings published for {minecraft}"
                    ))
                })?
                .version,
        )
    } else {
        None
    };
    let target = LoomTarget {
        minecraft: minecraft.into(),
        loader_version,
        fabric_api,
        legacy_api_module,
        java_major: game.java_version.major_version,
        loom_version: LOOM_VERSION.into(),
        remap,
        yarn,
    };
    target.validate()?;
    Ok(target)
}

impl LoomTarget {
    fn validate(&self) -> Result<()> {
        if !game_id(&self.minecraft)
            || !version_token(&self.loader_version)
            || !version_token(&self.loom_version)
            || self
                .fabric_api
                .iter()
                .chain(self.yarn.iter())
                .any(|v| !version_token(v))
            || (!self.remap && self.yarn.is_some())
        {
            return Err(fail("Invalid dependency version in Gradle project"));
        }
        if !(8..=RUNNER_JAVA).contains(&self.java_major) {
            return Err(fail(format!(
                "Minecraft {} requires Java {}; the build image provides JDK {RUNNER_JAVA}",
                self.minecraft, self.java_major
            )));
        }
        Ok(())
    }
}

const SETTINGS: &str = r#"pluginManagement {
    repositories {
        maven { name = 'Fabric'; url = uri('https://maven.fabricmc.net/') }
        mavenCentral()
        gradlePluginPortal()
    }
}
rootProject.name = 'workshop-mod'
"#;

// Match Fabric's official example project. For old games Loom remaps the jar and its Mixin
// targets with Tiny Remapper; modern unobfuscated games need neither mappings nor a refmap AP.
const BUILD: &str = r#"plugins {
    id '@LOOM@' version "${loom_version}"
}

repositories {
    mavenCentral()
    exclusiveContent {
        forRepository { maven { name = 'Modrinth'; url = uri('https://api.modrinth.com/maven') } }
        filter { includeGroup 'maven.modrinth' }
    }
}

def manifest = new groovy.json.JsonSlurper().parse(file('src/main/resources/fabric.mod.json'))
if (!(manifest.id instanceof String) || !(manifest.id ==~ /[a-z][a-z0-9_-]{1,63}/)) {
    throw new GradleException('Invalid Fabric mod ID in src/main/resources/fabric.mod.json')
}
base { archivesName = manifest.id }

// A published mod JAR loses the distinction between client and common source roots. Compile a
// merged tree by default, but respect normal split-source projects when a client root is present.
if (file('src/client').isDirectory()) {
    loom {
        splitEnvironmentSourceSets()
        mods {
            register(manifest.id) {
                sourceSet sourceSets.main
                sourceSet sourceSets.client
            }
        }
    }
}
if (manifest.accessWidener != null) {
    def resources = file('src/main/resources').toPath().toAbsolutePath().normalize()
    def widener = resources.resolve(manifest.accessWidener as String).normalize()
    if (!widener.startsWith(resources) || !widener.toFile().isFile()) throw new GradleException('Invalid or missing access widener')
    loom.accessWidenerPath.set(widener.toFile())
}

dependencies {
    minecraft "com.mojang:minecraft:${minecraft_version}"
@MAPPINGS@    @MOD_IMPL@ "net.fabricmc:fabric-loader:${loader_version}"
@API@    // Add other Maven coordinates here. Attached libraries are available to compile against,
    // not bundled into the distributable mod. Use Loom's include only for intentional embedding.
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

// Replace known Fabric template tokens literally. Never evaluate imported resource text as Groovy.
def modVersion = project.version.toString()
processResources {
    inputs.property 'modVersion', modVersion
    filteringCharset = 'UTF-8'
    filesMatching('fabric.mod.json') {
        filter { line -> line.replace('${version}', modVersion) }
    }
}
jar {
    from(fileTree(projectDir) { include 'LICENSE', 'LICENSE.*', 'NOTICE', 'NOTICE.*' })
}
"#;

/// Build files only: the caller adds the selected project's sources, metadata and resources.
/// Callers importing a full Gradle project keep its own build files instead of overwriting them.
pub fn scaffold(target: &LoomTarget) -> Result<BTreeMap<String, Vec<u8>>> {
    target.validate()?;
    let plugin = if target.remap {
        "net.fabricmc.fabric-loom-remap"
    } else {
        "net.fabricmc.fabric-loom"
    };
    let (implementation, compile_only) = if target.remap {
        ("modImplementation", "modCompileOnly")
    } else {
        ("implementation", "compileOnly")
    };
    let mappings = match (target.remap, target.yarn.is_some()) {
        (false, _) => "",
        (true, true) => "    mappings \"net.fabricmc:yarn:${yarn_mappings}:v2\"\n",
        (true, false) => "    mappings loom.officialMojangMappings()\n",
    };
    let api = if target.fabric_api.is_some() {
        let module = if target.legacy_api_module {
            "net.fabricmc:fabric"
        } else {
            "net.fabricmc.fabric-api:fabric-api"
        };
        format!("    {implementation} \"{module}:${{fabric_api_version}}\"\n")
    } else {
        String::new()
    };
    let build = BUILD
        .replace("@LOOM@", plugin)
        .replace("@MAPPINGS@", mappings)
        .replace("@API@", &api)
        .replace("@MOD_IMPL@", implementation)
        .replace("@MOD_COMPILE@", compile_only);
    let mut properties = format!(
        "minecraft_version={}\nloader_version={}\nloom_version={}\njava_release={}\nversion=1.0.0\n",
        target.minecraft, target.loader_version, target.loom_version, target.java_major
    );
    if let Some(yarn) = &target.yarn {
        properties.push_str(&format!("yarn_mappings={yarn}\n"));
    }
    if let Some(api) = &target.fabric_api {
        properties.push_str(&format!("fabric_api_version={api}\n"));
    }
    Ok(BTreeMap::from([
        ("settings.gradle".into(), SETTINGS.as_bytes().to_vec()),
        ("gradle.properties".into(), properties.into_bytes()),
        ("build.gradle".into(), build.into_bytes()),
    ]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target() -> LoomTarget {
        LoomTarget {
            minecraft: "1.20.1".into(),
            loader_version: "0.20.1".into(),
            fabric_api: Some("0.92.12+1.20.1".into()),
            legacy_api_module: false,
            loom_version: LOOM_VERSION.into(),
            java_major: 17,
            remap: true,
            yarn: None,
        }
    }
    #[test]
    fn old_and_unobfuscated_targets_get_the_correct_dependency_configurations() {
        let mut t = target();
        let files = scaffold(&t).unwrap();
        let build = std::str::from_utf8(&files["build.gradle"]).unwrap();
        assert!(build.contains("id 'net.fabricmc.fabric-loom-remap'"));
        assert!(build.contains("mappings loom.officialMojangMappings()"));
        assert!(build.contains("modImplementation \"net.fabricmc.fabric-api:fabric-api"));
        assert!(build.contains("modCompileOnly fileTree(dir: 'mod-libs'"));
        assert_eq!(files.len(), 3);
        t.remap = false;
        t.minecraft = "26.3".into();
        t.java_major = 25;
        let files = scaffold(&t).unwrap();
        let build = std::str::from_utf8(&files["build.gradle"]).unwrap();
        assert!(build.contains("id 'net.fabricmc.fabric-loom'"));
        assert!(
            !build.contains("officialMojangMappings()") && !build.contains("modImplementation")
        );
        assert!(build.contains("implementation \"net.fabricmc.fabric-api:fabric-api"));
        assert!(build.contains("compileOnly fileTree(dir: 'mod-libs'"));
        assert!(
            std::str::from_utf8(&files["gradle.properties"])
                .unwrap()
                .contains("minecraft_version=26.3\n")
        );
    }
    #[test]
    fn yarn_fallback_and_no_published_api_are_explicit() {
        let t = LoomTarget {
            yarn: Some("1.14+build.21".into()),
            fabric_api: None,
            ..target()
        };
        let files = scaffold(&t).unwrap();
        let build = std::str::from_utf8(&files["build.gradle"]).unwrap();
        assert!(build.contains("net.fabricmc:yarn:${yarn_mappings}:v2"));
        assert!(!build.contains("net.fabricmc.fabric-api:fabric-api"));
    }
    #[test]
    fn version_data_cannot_introduce_code_or_extra_properties() {
        for bad in [
            "1.0\nrepo=bad",
            "../other",
            "1.0'",
            "${bad}",
            "1.20;foo",
            "",
            "x:y",
        ] {
            assert!(
                scaffold(&LoomTarget {
                    minecraft: bad.into(),
                    ..target()
                })
                .is_err()
            );
            assert!(
                scaffold(&LoomTarget {
                    fabric_api: Some(bad.into()),
                    ..target()
                })
                .is_err()
            );
        }
        assert!(game_id("1.14 Pre-Release 1"));
        assert!(!game_id(".1.20"));
    }
    #[test]
    fn metadata_selects_stable_loader_and_obfuscation_from_the_actual_profile() {
        let rows: Vec<LoaderRow> = serde_json::from_value(serde_json::json!([
            {"loader":{"version":"0.30-beta","stable":false},"intermediary":{"version":"0.0.0","stable":true}},
            {"loader":{"version":"0.20.1","stable":true},"intermediary":{"version":"0.0.0","stable":true}}
        ])).unwrap();
        assert_eq!(
            choose_loader(&rows, "26.3", None).unwrap(),
            ("0.20.1".to_owned(), false)
        );
        assert!(choose_loader(&[], "1.0", None).is_err());
        assert!(choose_loader(&rows, "26.3", Some("not-published")).is_err());
        assert!(
            version_url(&GameEntry {
                id: "x".into(),
                url: "https://elsewhere.invalid/v1/packages/x.json".into(),
                sha1: "a".repeat(40)
            })
            .is_err()
        );
    }
    #[tokio::test]
    #[ignore = "reads current release metadata from Mojang, Fabric and Modrinth"]
    async fn resolves_actual_published_targets_on_both_sides_of_the_mapping_change() {
        let http = crate::download::http_client();
        for (mc, java, remap) in [
            ("1.14", 8, true),
            ("1.20.1", 17, true),
            ("1.21.11", 21, true),
            ("26.3", 25, false),
        ] {
            let target = resolve(&http, mc).await.unwrap();
            assert_eq!(target.minecraft, mc);
            assert_eq!(target.java_major, java);
            assert_eq!(target.remap, remap);
            assert!(target.fabric_api.is_some());
            assert_eq!(target.yarn.is_some(), mc == "1.14");
            assert_eq!(target.legacy_api_module, mc == "1.14");
            let generated = scaffold(&target).unwrap();
            if target.legacy_api_module {
                assert!(
                    std::str::from_utf8(&generated["build.gradle"])
                        .unwrap()
                        .contains("net.fabricmc:fabric:${fabric_api_version}")
                );
            }
            println!(
                "{mc}: loader {}, Fabric API {}, Loom {}, Java {}, remap={}",
                target.loader_version,
                target.fabric_api.unwrap(),
                target.loom_version,
                java,
                remap
            );
        }
    }
}
