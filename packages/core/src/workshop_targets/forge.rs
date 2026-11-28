use std::{collections::BTreeMap, io::Read, time::Duration};

use crate::{Error, Result, workshop_runner::GradleRuntime};
use sha2::{Digest, Sha256};

const MAX_MDK: usize = 8 * 1024 * 1024;
const MAX_BUILD_FILE: usize = 256 * 1024;

const SETTINGS: &str = r#"pluginManagement {
    repositories {
        maven { url = 'https://maven.minecraftforge.net/' }
        gradlePluginPortal()
        mavenCentral()
    }
}
rootProject.name = 'workshop-mod'
"#;

const BUILD_FG6: &str = r#"plugins {
    id 'java'
    id 'net.minecraftforge.gradle' version '6.0.54'
}
version = '1.0.0'
group = 'workshop'
java.toolchain.languageVersion = JavaLanguageVersion.of(java_release.toInteger())
minecraft {
    mappings channel: 'official', version: minecraft_version
@REOBF_SETTING@}
repositories { mavenCentral() }
dependencies {
    minecraft "net.minecraftforge:forge:${minecraft_version}-${forge_version}"
    compileOnly fileTree(dir: 'libs', include: ['*.jar'])
    compileOnly fileTree(dir: 'mod-libs', include: ['*.jar'])
}
tasks.withType(JavaCompile).configureEach {
    options.encoding = 'UTF-8'
    options.release = java_release.toInteger()
}
sourceSets.main.resources { srcDir 'src/generated/resources' }
@REOBF_TASK@
"#;

const BUILD_FG7: &str = r#"plugins {
    id 'java'
    id 'net.minecraftforge.gradle' version '7.0.41'
}
version = '1.0.0'
group = 'workshop'
java.toolchain.languageVersion = JavaLanguageVersion.of(java_release.toInteger())
minecraft {
    // Mavenizer otherwise starts Vineflower with a 4 GiB minimum heap. Leave room for
    // Gradle, JDK tooling and the private caches in the bounded build container.
    mavenizerArguments.addAll('--decompile-memory', '1792m')
@MAPPINGS@}
repositories {
    minecraft.mavenizer(it)
    maven fg.forgeMaven
    maven fg.minecraftLibsMaven
    mavenCentral()
}
dependencies {
    implementation minecraft.dependency("net.minecraftforge:forge:${minecraft_version}-${forge_version}")
    compileOnly fileTree(dir: 'libs', include: ['*.jar'])
    compileOnly fileTree(dir: 'mod-libs', include: ['*.jar'])
}
tasks.withType(JavaCompile).configureEach {
    options.encoding = 'UTF-8'
    options.release = java_release.toInteger()
}
sourceSets.main.resources { srcDir 'src/generated/resources' }
"#;

fn scaffold(
    minecraft: &str,
    loader_version: &str,
    java_major: u32,
    mdk_build: &str,
) -> Result<(GradleRuntime, BTreeMap<String, Vec<u8>>)> {
    // Restrict inputs before placing them in URLs and Gradle properties.
    let valid = |s: &str| {
        !s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_digit() || b == b'.')
    };
    if !valid(minecraft)
        || !valid(loader_version)
        || minecraft.split('.').any(str::is_empty)
        || loader_version.split('.').any(str::is_empty)
    {
        return Err(Error::Other("Invalid Minecraft or Forge version".into()));
    }
    let lines: Vec<_> = mdk_build
        .lines()
        .map(str::trim)
        .filter(|line| !line.starts_with("//"))
        .collect();
    if let Some(required) = lines.iter().find_map(|line| {
        line.split_once("JavaLanguageVersion.of(")
            .and_then(|(_, rest)| rest.split_once(')'))
            .and_then(|(value, _)| value.trim().parse::<u32>().ok())
    }) {
        if required != java_major {
            return Err(Error::Other(format!(
                "Forge MDK requires Java {required}, but Minecraft {minecraft} selected Java {java_major}"
            )));
        }
    }
    let plugin = lines
        .iter()
        .find(|line| line.contains("id 'net.minecraftforge.gradle'"))
        .copied()
        .unwrap_or("");
    let fg6 = plugin.contains("'[6.") || plugin.contains("'6.");
    let fg7 = plugin.contains("'[7.") || plugin.contains("'7.");
    let srg = lines
        .iter()
        .any(|line| line.contains("id 'net.minecraftforge.renamer'"));
    let no_reobf = lines.iter().any(|line| line.starts_with("reobf = false"));
    let mappings = lines
        .iter()
        .any(|line| line.starts_with("mappings channel:"));
    // FG7 MDKs with SRG need the renamer; FG6 provides the equivalent reobfJar task.
    let (runtime, build) = if fg6 || (fg7 && srg && java_major == 17) {
        let runtime = match java_major {
            17 => GradleRuntime::Gradle8Java17,
            21 => GradleRuntime::Gradle8Java21,
            _ => {
                return Err(Error::Other(format!(
                    "No compatible ForgeGradle 6 runtime for Java {java_major}"
                )));
            }
        };
        let reobf = srg || !no_reobf;
        (
            runtime,
            BUILD_FG6
                .replace(
                    "@REOBF_SETTING@",
                    if reobf { "" } else { "    reobf = false\n" },
                )
                .replace(
                    "@REOBF_TASK@",
                    if reobf {
                        "jar.finalizedBy('reobfJar')"
                    } else {
                        ""
                    },
                ),
        )
    } else if fg7 && !srg && !mappings && java_major == 25 {
        (
            GradleRuntime::Modern,
            include_str!("forge_binary.gradle").into(),
        )
    } else if fg7 && !srg && matches!(java_major, 21 | 25) {
        (
            if java_major == 21 {
                GradleRuntime::ModernForge21
            } else {
                GradleRuntime::ModernForge
            },
            BUILD_FG7.replace(
                "@MAPPINGS@",
                if mappings {
                    "    mappings channel: 'official', version: minecraft_version\n"
                } else {
                    ""
                },
            ),
        )
    } else {
        return Err(Error::Other(format!(
            "No compatible Forge build configuration for Minecraft {minecraft}, Forge {loader_version}, Java {java_major}"
        )));
    };
    let mut properties = format!(
        "minecraft_version={minecraft}\nforge_version={loader_version}\njava_release={java_major}\nnet.minecraftforge.gradle.merge-source-sets=true\n"
    );
    if runtime == GradleRuntime::ModernForge21 {
        properties.push_str("org.gradle.java.installations.fromEnv=JDK21\n");
    }
    Ok((
        runtime,
        BTreeMap::from([
            ("settings.gradle".into(), SETTINGS.as_bytes().to_vec()),
            ("build.gradle".into(), build.into_bytes()),
            ("gradle.properties".into(), properties.into_bytes()),
        ]),
    ))
}

/// Generate only build tooling; sources and Forge metadata belong to the caller.
pub(super) async fn build(
    client: &reqwest::Client,
    minecraft: &str,
    loader_version: &str,
    java_major: u32,
) -> Result<(GradleRuntime, BTreeMap<String, Vec<u8>>)> {
    if [minecraft, loader_version].iter().any(|s| {
        s.is_empty()
            || s.len() > 64
            || !s.bytes().all(|b| b.is_ascii_digit() || b == b'.')
            || s.split('.').any(str::is_empty)
    }) {
        return Err(Error::Other("Invalid Minecraft or Forge version".into()));
    }
    let coordinate = format!("{minecraft}-{loader_version}");
    let url = format!(
        "https://maven.minecraftforge.net/net/minecraftforge/forge/{coordinate}/forge-{coordinate}-mdk.zip"
    );
    let (bytes, _) = verified(client, &url, MAX_MDK).await?;
    let mdk_build = zip_text(&bytes, "build.gradle", MAX_BUILD_FILE)?;
    let (runtime, mut files) = scaffold(minecraft, loader_version, java_major, &mdk_build)?;
    if runtime == GradleRuntime::Modern {
        let target = binary_metadata(client, minecraft, loader_version).await?;
        files.insert(
            "gradle/forge-target.json".into(),
            serde_json::to_vec_pretty(&target)?,
        );
    }
    Ok((runtime, files))
}

fn zip_text(bytes: &[u8], name: &str, limit: usize) -> Result<String> {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes))?;
    let entry = archive.by_name(name)?;
    let mut text = String::new();
    if entry.size() > limit as u64
        || entry
            .take(limit as u64 + 1)
            .read_to_string(&mut text)
            .map_err(|e| Error::Other(format!("Invalid Forge archive entry {name}: {e}")))?
            > limit
    {
        return Err(Error::Other(format!(
            "Forge archive entry {name} exceeds size limit"
        )));
    }
    Ok(text)
}

async fn verified(client: &reqwest::Client, url: &str, limit: usize) -> Result<(Vec<u8>, String)> {
    let checksum = format!("{url}.sha256");
    let (bytes, digest) =
        tokio::try_join!(fetch(client, url, limit), fetch(client, &checksum, 256))?;
    let actual = hex::encode(Sha256::digest(&bytes));
    if !std::str::from_utf8(&digest).is_ok_and(|s| actual.eq_ignore_ascii_case(s.trim())) {
        return Err(Error::Other(format!("Forge SHA-256 mismatch: {url}")));
    }
    Ok((bytes, actual))
}

fn hash_field(v: &serde_json::Value, len: usize) -> Result<&str> {
    v.as_str()
        .map(|s| s.trim_matches('\''))
        .filter(|s| s.len() == len && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or_else(|| Error::Other("Missing or invalid hash in Forge/Mojang metadata".into()))
}

async fn binary_metadata(
    client: &reqwest::Client,
    minecraft: &str,
    forge: &str,
) -> Result<serde_json::Value> {
    use serde_json::{Value, json};
    let coord = format!("{minecraft}-{forge}");
    let url = format!(
        "https://maven.minecraftforge.net/net/minecraftforge/forge/{coord}/forge-{coord}-installer.jar"
    );
    let ((installer, installer_sha), game_bytes) = tokio::try_join!(
        verified(client, &url, 32 << 20),
        crate::workshop_loom::game_metadata(client, minecraft)
    )?;
    let game: Value = serde_json::from_slice(&game_bytes)?;
    let profile: Value =
        serde_json::from_str(&zip_text(&installer, "install_profile.json", 2 << 20)?)?;
    let version: Value = serde_json::from_str(&zip_text(&installer, "version.json", 2 << 20)?)?;
    if game["id"] != minecraft
        || game["downloads"].get("client_mappings").is_some()
        || profile["minecraft"] != minecraft
        || version["inheritsFrom"] != minecraft
    {
        return Err(Error::Other(
            "Forge binary kit does not match this official-name Minecraft version".into(),
        ));
    }
    let client_hash = hash_field(&game["downloads"]["client"]["sha1"], 40)?;
    let data = &profile["data"];
    let patched_hash = hash_field(&data["PATCHED_SHA"]["client"], 40)?;
    if data["BINPATCH"]["client"] != "/data/client.lzma"
        || hash_field(&data["MC_UNPACKED_SHA"]["client"], 40)? != client_hash
        || data["PATCHED"]["client"].as_str()
            != Some(&format!("[net.minecraftforge:forge:{coord}:client]"))
    {
        return Err(Error::Other(
            "Unexpected Forge client binary patch inputs or output".into(),
        ));
    }
    // Never run arbitrary commands from an installer. Recognise the one official client recipe
    // this scaffold implements and fail explicitly if Forge publishes a different procedure.
    let steps: Vec<_> = profile["processors"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|p| {
            p["sides"]
                .as_array()
                .is_none_or(|s| s.iter().any(|s| s == "client"))
        })
        .collect();
    let [patch] = steps.as_slice() else {
        return Err(Error::Other(
            "Unsupported Forge client binary patch pipeline".into(),
        ));
    };
    let patcher = patch["jar"]
        .as_str()
        .and_then(|s| s.strip_prefix("net.minecraftforge:binarypatcher:"))
        .filter(|v| super::version_ok(v))
        .ok_or_else(|| Error::Other("Unexpected Forge binary patcher coordinate".into()))?;
    if patch["args"]
        != json!([
            "--clean",
            "{MINECRAFT_JAR}",
            "--output",
            "{PATCHED}",
            "--apply",
            "{BINPATCH}",
            "--data",
            "--unpatched",
            "--store",
            "--marker",
            ".forge_patched_minecraft"
        ])
        || patch["outputs"]["{PATCHED}"] != "{PATCHED_SHA}"
    {
        return Err(Error::Other(
            "Unsupported Forge client binary patch arguments".into(),
        ));
    }
    let hash_url = format!(
        "https://maven.minecraftforge.net/net/minecraftforge/binarypatcher/{patcher}/binarypatcher-{patcher}-fatjar.jar.sha256"
    );
    let digest = fetch(client, &hash_url, 256).await?;
    let patcher_sha = std::str::from_utf8(&digest).unwrap_or("").trim();
    if patcher_sha.len() != 64 || !patcher_sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Error::Other("Invalid Forge binary patcher SHA-256".into()));
    }
    let mut libraries = BTreeMap::new();
    for list in [&game["libraries"], &version["libraries"]] {
        for lib in list
            .as_array()
            .ok_or_else(|| Error::Other("Missing Minecraft/Forge library list".into()))?
        {
            let name = lib["name"].as_str().unwrap_or("");
            let parts: Vec<_> = name.split(':').collect();
            if !(3..=4).contains(&parts.len()) || !parts.iter().all(|s| super::version_ok(s)) {
                return Err(Error::Other(format!(
                    "Invalid published library coordinate {name}"
                )));
            }
            let classifier = parts.get(3).copied().unwrap_or("");
            if classifier.starts_with("natives-")
                || name == format!("net.minecraftforge:forge:{coord}:client")
            {
                continue;
            }
            let artifact = &lib["downloads"]["artifact"];
            if artifact.is_null() {
                continue;
            }
            let sha = hash_field(&artifact["sha1"], 40)?;
            let file = artifact["path"]
                .as_str()
                .and_then(|p| p.rsplit('/').next())
                .filter(|s| {
                    s.ends_with(".jar")
                        && s.bytes()
                            .all(|c| c.is_ascii_alphanumeric() || b"._-+".contains(&c))
                })
                .ok_or_else(|| Error::Other("Invalid Forge/Minecraft library path".into()))?;
            libraries.insert(
                (parts[0], parts[1], classifier),
                json!({"coordinate":name,"sha1":sha,"file":file}),
            );
        }
    }
    Ok(
        json!({"minecraft":minecraft,"forge":forge,"client":client_hash,"patched":patched_hash,"installerSha256":installer_sha,"patcher":patcher,"patcherSha256":patcher_sha,"libraries":libraries.into_values().collect::<Vec<_>>() }),
    )
}

async fn fetch(client: &reqwest::Client, url: &str, limit: usize) -> Result<Vec<u8>> {
    let http = |source| Error::Http {
        url: url.to_owned(),
        source,
    };
    let mut response = client
        .get(url)
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .map_err(http)?
        .error_for_status()
        .map_err(http)?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(http)? {
        if chunk.len() > limit - bytes.len() {
            return Err(Error::Other("Forge MDK metadata exceeds size limit".into()));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_mappings_reobfuscation_and_runtime() {
        let (runtime, files) = scaffold(
            "1.20.1",
            "47.2.0",
            17,
            "id 'net.minecraftforge.gradle' version '[6.0,6.2)'",
        )
        .unwrap();
        assert_eq!(runtime, GradleRuntime::Gradle8Java17);
        let build = std::str::from_utf8(&files["build.gradle"]).unwrap();
        assert!(build.contains("mappings channel: 'official'"));
        assert!(build.contains("finalizedBy('reobfJar')"));
        assert!(build.contains("mod-libs"));
        let (runtime, files) = scaffold("1.20.1", "47.4.29", 17, "id 'net.minecraftforge.gradle' version '[7.0,8)'\nid 'net.minecraftforge.renamer' version '1.1.8+'").unwrap();
        assert_eq!(runtime, GradleRuntime::Gradle8Java17);
        assert!(
            std::str::from_utf8(&files["build.gradle"])
                .unwrap()
                .contains("reobfJar")
        );
        let (runtime, files) = scaffold(
            "1.21.1",
            "52.0.28",
            21,
            "id 'net.minecraftforge.gradle' version '[6.0,6.2)'\nreobf = false",
        )
        .unwrap();
        assert_eq!(runtime, GradleRuntime::Gradle8Java21);
        assert!(
            std::str::from_utf8(&files["build.gradle"])
                .unwrap()
                .contains("reobf = false")
        );
        let (runtime, files) = scaffold(
            "26.3",
            "66.1.9",
            25,
            "id 'net.minecraftforge.gradle' version '[7.0,8)'",
        )
        .unwrap();
        assert_eq!(runtime, GradleRuntime::Modern);
        let build = std::str::from_utf8(&files["build.gradle"]).unwrap();
        assert!(build.contains("patchMinecraft"));
        assert!(build.contains(".forge_patched_minecraft"));
        assert!(!build.contains("mappings channel:"));
        assert!(!build.contains("reobfJar"));
        assert!(
            std::str::from_utf8(&files["gradle.properties"])
                .unwrap()
                .contains("forge_version=66.1.9\n")
        );
    }

    #[tokio::test]
    #[ignore = "downloads official Forge MDKs"]
    async fn resolves_published_mdk_generations() {
        let client = crate::download::http_client();
        for (mc, forge, java, expected) in [
            ("1.20.1", "47.2.0", 17, GradleRuntime::Gradle8Java17),
            ("1.20.1", "47.4.29", 17, GradleRuntime::Gradle8Java17),
            ("1.21.11", "61.2.5", 21, GradleRuntime::ModernForge21),
            ("26.3", "66.1.9", 25, GradleRuntime::Modern),
        ] {
            let (runtime, files) = build(&client, mc, forge, java).await.unwrap();
            assert_eq!(runtime, expected);
            assert!(
                std::str::from_utf8(&files["gradle.properties"])
                    .unwrap()
                    .contains(&format!("forge_version={forge}\n"))
            );
        }
        assert!(build(&client, "1.20.1", "47.9999.9999", 17).await.is_err());
    }

    #[tokio::test]
    #[ignore = "downloads Forge dependencies and runs an isolated Gradle build"]
    async fn builds_a_real_forge_mod_and_reobfuscates_it() {
        use std::io::{Cursor, Read};
        let client = crate::download::http_client();
        let (runtime, mut files) = build(&client, "1.20.1", "47.2.0", 17).await.unwrap();
        files.insert(
            "src/main/java/workshop/Example.java".into(),
            br#"package workshop;
import net.minecraftforge.fml.common.Mod;
import net.minecraft.world.level.block.Blocks;
@Mod("workshoptest")
public class Example {
    public Example() { Blocks.STONE.defaultBlockState(); }
}
"#
            .to_vec(),
        );
        files.insert(
            "src/main/resources/META-INF/mods.toml".into(),
            br#"modLoader="javafml"
loaderVersion="[47,)"
license="MIT"
[[mods]]
modId="workshoptest"
version="1.0.0"
displayName="Workshop Test"
"#
            .to_vec(),
        );
        let workspace = crate::workshop_runner::GradleWorkspace::new().unwrap();
        let (_sender, cancel) = tokio::sync::watch::channel(false);
        let jars = workspace
            .build_with_runtime(runtime, &files, true, cancel, |_| {})
            .await
            .unwrap();
        assert_eq!(jars.len(), 1);
        let mut archive = zip::ZipArchive::new(Cursor::new(&jars[0])).unwrap();
        assert!(archive.by_name("META-INF/mods.toml").is_ok());
        let mut class = Vec::new();
        archive
            .by_name("workshop/Example.class")
            .unwrap()
            .read_to_end(&mut class)
            .unwrap();
        assert_eq!(&class[..8], &[0xca, 0xfe, 0xba, 0xbe, 0, 0, 0, 61]);
        assert!(
            class
                .windows(b"Lnet/minecraftforge/fml/common/Mod;".len())
                .any(|w| w == b"Lnet/minecraftforge/fml/common/Mod;")
        );
        assert!(
            !class
                .windows(b"defaultBlockState".len())
                .any(|w| w == b"defaultBlockState")
        );
    }

    #[test]
    fn rejects_invalid_and_unsupported_versions() {
        assert!(scaffold("1.20.1", "47.2.0\nmalicious=1", 17, "").is_err());
        assert!(scaffold("1.20.1", "47.2.0", 21, "").is_err());
        assert!(scaffold("1.19.4", "45.0.0", 17, "").is_err());
        assert!(scaffold("1.20.1", "47.2.0", 21, "id 'net.minecraftforge.gradle' version '[6.0,6.2)'\njava.toolchain.languageVersion = JavaLanguageVersion.of(17)").is_err());
        let (runtime, files) = scaffold("1.21.11", "61.2.5", 21, "id 'net.minecraftforge.gradle' version '[7.0,8)'\nmappings channel: 'official', version: '1.21.11'").unwrap();
        assert_eq!(runtime, GradleRuntime::ModernForge21);
        assert!(
            std::str::from_utf8(&files["build.gradle"])
                .unwrap()
                .contains("mappings channel: 'official'")
        );
    }
}
