use crate::error::{AppError, CommandResult};
use k0t1k_core::content::Loader;
use k0t1k_core::java_workshop::{SourcePreview, SourceSet};
use k0t1k_core::workshop_targets::WorkshopTarget;
use std::collections::BTreeMap;

const FORGE_METADATA: &str = "gradle/forge-target.json";
const BUILD_INPUTS: &[&str] = &[
    "build.gradle",
    "build.gradle.kts",
    "settings.gradle",
    "settings.gradle.kts",
    "gradle.properties",
    FORGE_METADATA,
];
const TARGET_KEYS: &[&str] = &[
    "minecraft_version",
    "loader_version",
    "forge_version",
    "neo_version",
    "neoforge_version",
    "quilt_loader_version",
    "loom_version",
    "java_release",
    "fabric_api_version",
    "yarn_mappings",
    "quilt_mappings",
];

fn text(bytes: &[u8]) -> CommandResult<&str> {
    Ok(std::str::from_utf8(bytes)?)
}

/// When a loader changes, a different build plugin is needed. Keep custom scripts in the exported
/// draft as well as in their untouched original folder; never apply a foreign plugin on top of them.
fn keep_script(
    files: &mut BTreeMap<String, String>,
    source: Loader,
    path: &str,
    contents: String,
) -> CommandResult<()> {
    let prefix = format!("gradle/workshop-origin/{}", source.modrinth_id());
    for n in 0..=files.len() {
        let backup = if n == 0 {
            format!("{prefix}/{path}")
        } else {
            format!("{prefix}/{n}/{path}")
        };
        if let Some(previous) = files.get(&backup) {
            if previous == &contents {
                return Ok(());
            }
        } else {
            files.insert(backup, contents);
            return Ok(());
        }
    }
    Err(AppError::new(
        "Cannot preserve a previous Gradle build file",
    ))
}

/// Update canonical target properties without touching mod_version, group, custom dependencies,
/// comments, or line endings of an author's build. Only launcher templates acquire missing keys.
fn properties(current: &str, target: &WorkshopTarget, managed: bool) -> CommandResult<String> {
    let template = target
        .build_files
        .get("gradle.properties")
        .map(|v| text(v))
        .transpose()?
        .unwrap_or("");
    let mut values: BTreeMap<&str, &str> = template
        .lines()
        .filter_map(|l| l.split_once('='))
        .filter(|(key, _)| TARGET_KEYS.contains(key))
        .collect();
    values.insert("minecraft_version", &target.minecraft);
    let mut output = String::new();
    let mut seen = std::collections::BTreeSet::new();
    for line in current.split_inclusive('\n') {
        let body = line.trim_end_matches(['\r', '\n']);
        if let Some((key, _)) = body.split_once('=')
            && let Some(value) = values.get(key.trim())
        {
            output.push_str(key);
            output.push('=');
            output.push_str(value);
            output.push_str(&line[body.len()..]);
            seen.insert(key.trim().to_owned());
        } else {
            output.push_str(line);
        }
    }
    if managed {
        let nl = if current.contains("\r\n") {
            "\r\n"
        } else {
            "\n"
        };
        for (key, value) in values {
            if !seen.contains(key) {
                if !output.is_empty() && !output.ends_with('\n') {
                    output.push_str(nl);
                }
                output.push_str(key);
                output.push('=');
                output.push_str(value);
                output.push_str(nl);
            }
        }
    }
    Ok(output)
}

/// Merge the loader build files into a *copy*. Descriptor/entrypoint changes are handled by the
/// project model. Nothing is written to disk and a failure leaves the original draft intact.
pub(super) fn configure(
    sources: &SourceSet,
    source: Loader,
    previous_managed: Option<&WorkshopTarget>,
    target: &WorkshopTarget,
    managed: bool,
) -> CommandResult<SourceSet> {
    let mut files: BTreeMap<_, _> = sources
        .previews()
        .into_iter()
        .map(|f| (f.path, f.content))
        .collect();
    for &path in BUILD_INPUTS {
        let previous = previous_managed.and_then(|kit| kit.build_files.get(path));
        if source != target.loader || (previous.is_some() && !target.build_files.contains_key(path))
        {
            if let Some(contents) = files.remove(path)
                && !previous.is_some_and(|bytes| bytes.as_slice() == contents.as_bytes())
            {
                keep_script(&mut files, source, path, contents)?;
            }
        }
    }
    // An exported Forge binary project can be opened as ordinary sources. Its Gradle script
    // consumes the public hashes and libraries specific to this target, not just version properties.
    if let Some(metadata) = target.build_files.get(FORGE_METADATA)
        && (managed
            || files
                .get("build.gradle")
                .zip(target.build_files.get("build.gradle"))
                .is_some_and(|(s, b)| s.as_bytes() == b.as_slice()))
        && files
            .get(FORGE_METADATA)
            .is_none_or(|s| s.as_bytes() != metadata.as_slice())
    {
        if let Some(old) = files.remove(FORGE_METADATA)
            && !previous_managed
                .and_then(|kit| kit.build_files.get(FORGE_METADATA))
                .is_some_and(|b| b.as_slice() == old.as_bytes())
        {
            keep_script(&mut files, source, FORGE_METADATA, old)?;
        }
        files.insert(FORGE_METADATA.into(), text(metadata)?.into());
    }
    if managed {
        for (path, bytes) in &target.build_files {
            let current = files.get(path);
            let old = previous_managed.and_then(|env| env.build_files.get(path));
            if current.is_none()
                || current
                    .zip(old)
                    .is_some_and(|(c, b)| c.as_bytes() == b.as_slice())
            {
                files.insert(path.clone(), text(bytes)?.to_owned());
            } else if path == "gradle.properties" {
                files.insert(path.clone(), properties(&files[path], target, true)?);
            }
        }
    } else if let Some(current) = files.get_mut("gradle.properties") {
        *current = properties(current, target, false)?;
    }
    Ok(SourceSet::new(
        files
            .into_iter()
            .map(|(path, content)| SourcePreview { path, content })
            .collect(),
    )?)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use k0t1k_core::workshop_runner::GradleRuntime;
    pub(in crate::java_workbench) fn kit(
        loader: Loader,
        mc: &str,
        version: &str,
    ) -> WorkshopTarget {
        WorkshopTarget {
            loader,
            minecraft: mc.into(),
            loader_version: version.into(),
            java_major: 21,
            runtime: GradleRuntime::Modern,
            fabric_api: None,
            loom_version: None,
            remap: None,
            build_files: BTreeMap::from([
                (
                    "build.gradle".into(),
                    format!("// {} fixture", loader.modrinth_id()).into_bytes(),
                ),
                (
                    "gradle.properties".into(),
                    format!("minecraft_version={mc}\nloader_version={version}\n").into_bytes(),
                ),
            ]),
        }
    }
    #[test]
    fn same_loader_preserves_custom_build_and_project_version() {
        let old = SourceSet::new(vec![
            SourcePreview {
                path: "gradle.properties".into(),
                content: "# mine\r\nminecraft_version=1.20.1\r\nversion=2.3.4\r\n".into(),
            },
            SourcePreview {
                path: "build.gradle".into(),
                content: "// my dependencies".into(),
            },
        ])
        .unwrap();
        let next = configure(
            &old,
            Loader::Fabric,
            None,
            &kit(Loader::Fabric, "26.3", "0.20.1"),
            false,
        )
        .unwrap();
        assert_eq!(
            next.content("gradle.properties"),
            Some("# mine\r\nminecraft_version=26.3\r\nversion=2.3.4\r\n")
        );
        assert_eq!(next.content("build.gradle"), Some("// my dependencies"));
    }
    #[test]
    fn forge_project_reopens_and_retargets_its_pinned_metadata() {
        let mut next = kit(Loader::Forge, "26.3", "66.1.9");
        next.build_files
            .insert(FORGE_METADATA.into(), br#"{"forge":"66.1.9"}"#.to_vec());
        let saved = SourceSet::new(vec![
            SourcePreview {
                path: "build.gradle".into(),
                content: text(&next.build_files["build.gradle"]).unwrap().into(),
            },
            SourcePreview {
                path: FORGE_METADATA.into(),
                content: "old authored metadata".into(),
            },
        ])
        .unwrap();
        let reopened = configure(&saved, Loader::Forge, None, &next, false).unwrap();
        assert_eq!(
            reopened.content(FORGE_METADATA),
            Some(r#"{"forge":"66.1.9"}"#)
        );
        assert_eq!(
            reopened.content("gradle/workshop-origin/forge/gradle/forge-target.json"),
            Some("old authored metadata")
        );
        let quilt = configure(
            &reopened,
            Loader::Forge,
            Some(&next),
            &kit(Loader::Quilt, "26.3", "0.30.2"),
            true,
        )
        .unwrap();
        assert!(quilt.content(FORGE_METADATA).is_none());
    }
    #[test]
    fn cross_loader_preserves_authored_scripts_outside_the_active_build() {
        let old = SourceSet::new(vec![
            SourcePreview {
                path: "build.gradle.kts".into(),
                content: "// author".into(),
            },
            SourcePreview {
                path: "src/main/java/demo/Mod.java".into(),
                content: "package demo; class Mod {}".into(),
            },
        ])
        .unwrap();
        let next = configure(
            &old,
            Loader::Forge,
            None,
            &kit(Loader::Quilt, "1.20.1", "0.26.3"),
            true,
        )
        .unwrap();
        assert_eq!(
            next.content("gradle/workshop-origin/forge/build.gradle.kts"),
            Some("// author")
        );
        assert!(next.content("build.gradle.kts").is_none());
        assert_eq!(next.content("build.gradle"), Some("// quilt fixture"));
        assert_eq!(
            next.content("src/main/java/demo/Mod.java"),
            old.content("src/main/java/demo/Mod.java")
        );
    }
}
