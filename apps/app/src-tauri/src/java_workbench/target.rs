use crate::error::CommandResult;
use k0t1k_core::java_workshop::SourceSet;
use k0t1k_core::workshop_loom::{self as loom, LoomTarget};
use std::collections::BTreeMap;

/// Only update managed build logic when it still matches what we supplied. Hand-written scripts
/// stay available to the coding agent; changing the version is not permission to replace them.
pub(super) fn switch(
    files: &SourceSet,
    from: Option<&LoomTarget>,
    to: Option<&LoomTarget>,
    minecraft: &str,
) -> CommandResult<SourceSet> {
    let old = from.map(loom::scaffold).transpose()?.unwrap_or_default();
    let new = to.map(loom::scaffold).transpose()?.unwrap_or_default();
    let mut result = files.previews();
    for f in &mut result {
        if let (Some(before), Some(after)) = (old.get(&f.path), new.get(&f.path))
            && f.content.as_bytes() == before
        {
            f.content = String::from_utf8(after.clone())?;
            continue;
        }
        if f.path == "gradle.properties" {
            let template = new
                .get(&f.path)
                .and_then(|b| std::str::from_utf8(b).ok())
                .unwrap_or("");
            let mut props: BTreeMap<&str, &str> = template
                .lines()
                .filter_map(|line| line.split_once('='))
                .filter(|(k, _)| {
                    matches!(
                        *k,
                        "loader_version"
                            | "loom_version"
                            | "java_release"
                            | "fabric_api_version"
                            | "yarn_mappings"
                    )
                })
                .collect();
            props.insert("minecraft_version", minecraft);
            let contents = f
                .content
                .lines()
                .map(|line| {
                    if let Some((key, _)) = line.split_once('=')
                        && let Some(v) = props.remove(key.trim())
                    {
                        return format!("{key}={v}");
                    }
                    line.to_owned()
                })
                .collect::<Vec<_>>();
            f.content = contents.join("\n");
            f.content.push('\n');
            if from.is_some() {
                for (key, val) in props {
                    f.content.push_str(&format!("{key}={val}\n"));
                }
            }
        } else if f.path.ends_with("/resources/fabric.mod.json") {
            let mut manifest: serde_json::Value = serde_json::from_str(&f.content)?;
            if let Some(deps) = manifest.get_mut("depends").and_then(|v| v.as_object_mut()) {
                let value = deps.get("minecraft");
                if !value
                    .and_then(|v| v.as_str())
                    .is_some_and(|v| v.contains("${"))
                {
                    deps.insert("minecraft".into(), minecraft.into());
                    f.content = serde_json::to_string_pretty(&manifest)?;
                }
            }
        }
    }
    Ok(SourceSet::new(result)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use k0t1k_core::java_workshop::SourcePreview;
    #[test]
    fn switching_target_preserves_custom_build_logic_and_project_version() {
        let old = SourceSet::new(vec![
            SourcePreview {
                path: "gradle.properties".into(),
                content: "# keep me\nminecraft_version=1.20.1\nversion=2.3.4\n".into(),
            },
            SourcePreview {
                path: "build.gradle".into(),
                content: "// custom build logic".into(),
            },
        ])
        .unwrap();
        let files = switch(&old, None, None, "26.3").unwrap().previews();
        assert!(
            files
                .iter()
                .any(|f| f.content == "# keep me\nminecraft_version=26.3\nversion=2.3.4\n")
        );
        assert!(files.iter().any(|f| f.content == "// custom build logic"));
    }
}
