//! Loader-specific development kits. The public identity is shared by the editor, agent, build
//! and installer; only the scripts and pinned toolchain differ. No project-supplied image runs.
mod forge;
mod neoforge;
mod quilt;

use crate::content::Loader;
use crate::workshop_loom as loom;
use crate::workshop_runner::GradleRuntime;
use crate::{Error, Result};
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkshopTarget {
    pub loader: Loader,
    pub minecraft: String,
    pub loader_version: String,
    pub java_major: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fabric_api: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub loom_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remap: Option<bool>,
    #[serde(skip)]
    pub runtime: GradleRuntime,
    #[serde(skip)]
    pub build_files: BTreeMap<String, Vec<u8>>,
}

fn version_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 96
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-+".contains(&b))
        && !s.contains("..")
}

/// Resolve the exact pair chosen in the UI using public metadata, not a mod filename or a
/// prefix guess. The legacy absence of a loader version means the recommended Fabric version.
pub async fn resolve(
    client: &reqwest::Client,
    minecraft: &str,
    loader: Loader,
    requested: Option<&str>,
) -> Result<WorkshopTarget> {
    if !version_ok(minecraft) || requested.is_some_and(|v| !version_ok(v)) {
        return Err(Error::Other(
            "Invalid Minecraft or mod loader version".into(),
        ));
    }
    if loader == Loader::Fabric {
        let env = loom::resolve_version(client, minecraft, requested).await?;
        let build_files = loom::scaffold(&env)?;
        return Ok(WorkshopTarget {
            loader,
            minecraft: env.minecraft,
            loader_version: env.loader_version,
            java_major: env.java_major,
            fabric_api: env.fabric_api,
            loom_version: Some(env.loom_version),
            remap: Some(env.remap),
            runtime: GradleRuntime::Modern,
            build_files,
        });
    }
    let version = requested.ok_or_else(|| {
        Error::Other(format!(
            "Choose a {} version for Minecraft {minecraft}",
            loader.modrinth_id()
        ))
    })?;
    let major = loom::game_java_major(client, minecraft).await?;
    let (runtime, build_files) = match loader {
        Loader::Forge => forge::build(client, minecraft, version, major).await?,
        Loader::NeoForge => neoforge::build(client, minecraft, version, major).await?,
        Loader::Quilt => quilt::build(client, minecraft, version, major).await?,
        Loader::Fabric => unreachable!(),
    };
    Ok(WorkshopTarget {
        loader,
        minecraft: minecraft.into(),
        loader_version: version.into(),
        java_major: major,
        fabric_api: None,
        loom_version: None,
        remap: None,
        runtime,
        build_files,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn gradle_property_values_are_not_code_or_paths() {
        for bad in ["", "../1", "a..b", "bad/version", "a\nb", "' + x", "${foo}"] {
            assert!(!version_ok(bad));
        }
        for good in ["1.21.11", "21.1.210", "0.29.1-beta.1", "1.20.1-47.4.0"] {
            assert!(version_ok(good));
        }
    }
}
