//! Portable, bounded snapshots of already imported workshop inputs.
use super::*;
use std::io::Write;

const MAX_CHECKPOINT_BYTES: usize = 300 * 1024 * 1024;
// Includes descriptor metadata and up to MAX_FILES original source paths.
const MAX_MANIFEST_BYTES: usize = 16 * 1024 * 1024;

fn checkpoint_path(path: &str) -> bool {
    path == "manifest.json"
        || ["sources/", "resources/", "classes/"]
            .iter()
            .any(|prefix| path.strip_prefix(prefix).is_some_and(safe_archive_path))
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    version: u32,
    loader: Loader,
    id: String,
    name: String,
    entrypoint: String,
    descriptor: String,
    gradle_project: bool,
    bytecode_only: bool,
    metadata: serde_json::Value,
    source_order: Vec<String>,
}

impl JavaProject {
    /// Save the sanitized project inputs without executing project code.
    pub fn checkpoint(&self) -> crate::Result<Vec<u8>> {
        self.validate_tree()?;
        let count = self
            .sources
            .len()
            .checked_add(self.resources.len())
            .and_then(|n| n.checked_add(self.original_bytecode.len()))
            .ok_or_else(|| invalid("Checkpoint contains too many entries"))?;
        if count > MAX_ENTRIES {
            return Err(invalid("Checkpoint contains too many entries"));
        }
        let mut total = 0usize;
        for size in self
            .sources
            .iter()
            .map(|s| s.content.len())
            .chain(self.resources.values().map(Vec::len))
            .chain(self.original_bytecode.values().map(Vec::len))
        {
            if size > MAX_JAR_BYTES || size > MAX_PROJECT_BYTES - total {
                return Err(invalid("Checkpoint exceeds size limit"));
            }
            total += size;
        }
        let manifest = Manifest {
            version: 1,
            loader: self.loader,
            id: self.id.clone(),
            name: self.name.clone(),
            entrypoint: self.entrypoint.clone(),
            descriptor: self.descriptor.clone(),
            gradle_project: self.gradle_project,
            bytecode_only: self.bytecode_only,
            metadata: self.metadata.clone(),
            source_order: self.sources.iter().map(|s| s.path.clone()).collect(),
        };
        let metadata = serde_json::to_vec(&manifest)?;
        if metadata.len() > MAX_MANIFEST_BYTES {
            return Err(invalid("Checkpoint metadata exceeds size limit"));
        }
        let mut archive = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        archive.start_file(
            "manifest.json",
            options.compression_method(zip::CompressionMethod::Deflated),
        )?;
        archive
            .write_all(&metadata)
            .map_err(|e| invalid(e.to_string()))?;
        for (prefix, files) in [
            (
                "sources/",
                self.sources
                    .iter()
                    .map(|f| (f.path.as_str(), f.content.as_bytes()))
                    .collect::<Vec<_>>(),
            ),
            (
                "resources/",
                self.resources
                    .iter()
                    .map(|(p, b)| (p.as_str(), b.as_slice()))
                    .collect(),
            ),
            (
                "classes/",
                self.original_bytecode
                    .iter()
                    .map(|(p, b)| (p.as_str(), b.as_slice()))
                    .collect(),
            ),
        ] {
            for (path, data) in files {
                archive.start_file(format!("{prefix}{path}"), options)?;
                archive
                    .write_all(data)
                    .map_err(|e| invalid(e.to_string()))?;
            }
        }
        let bytes = archive.finish()?.into_inner();
        // Apply exactly the same validation when writing and reading a snapshot.
        Self::from_checkpoint(&bytes)?;
        Ok(bytes)
    }

    /// Restore a checkpoint as untrusted data, without host paths or external tools.
    pub fn from_checkpoint(bytes: &[u8]) -> crate::Result<JavaProject> {
        if bytes.len() > MAX_CHECKPOINT_BYTES {
            return Err(invalid("Checkpoint exceeds size limit"));
        }
        let mut archive = zip::ZipArchive::new(Cursor::new(bytes))?;
        if archive.len() > MAX_ENTRIES + 1 {
            return Err(invalid("Checkpoint contains too many entries"));
        }
        for i in 0..archive.len() {
            let file = archive.by_index(i)?;
            let name = file.name()?;
            if (name == "manifest.json" && file.size() > MAX_MANIFEST_BYTES as u64)
                || (name.starts_with("sources/") && file.size() > MAX_FILE_BYTES as u64)
            {
                return Err(invalid("Checkpoint text entry exceeds size limit"));
            }
        }
        drop(archive);
        let mut entries = read_zip_entries_bounded(
            bytes,
            |_| true,
            MAX_CHECKPOINT_BYTES,
            MAX_PROJECT_BYTES + MAX_MANIFEST_BYTES,
            MAX_ENTRIES + 1,
            checkpoint_path,
        )?;
        let raw = entries
            .remove("manifest.json")
            .ok_or_else(|| invalid("Missing checkpoint manifest"))?;
        if raw.len() > MAX_MANIFEST_BYTES {
            return Err(invalid("Checkpoint metadata exceeds size limit"));
        }
        entries.values().try_fold(0usize, |total, data| {
            total
                .checked_add(data.len())
                .filter(|size| *size <= MAX_PROJECT_BYTES)
                .ok_or_else(|| invalid("Checkpoint project exceeds size limit"))
        })?;
        let manifest: Manifest = serde_json::from_slice(&raw)?;
        if manifest.version != 1 {
            return Err(invalid("Unsupported checkpoint version"));
        }
        let mut project = JavaProject {
            loader: manifest.loader,
            id: manifest.id,
            name: manifest.name,
            entrypoint: manifest.entrypoint,
            sources: Vec::new(),
            bytecode_only: manifest.bytecode_only,
            metadata: manifest.metadata,
            resources: BTreeMap::new(),
            original_bytecode: BTreeMap::new(),
            descriptor: manifest.descriptor,
            gradle_project: manifest.gradle_project,
        };
        let mut source_paths = BTreeSet::new();
        let mut resource_paths = BTreeSet::new();
        for (name, data) in entries {
            if let Some(path) = name.strip_prefix("sources/") {
                validate_path(path).map_err(|e| invalid(e.to_string()))?;
                source_paths.insert(path.to_owned());
                project.add_input(path.to_owned(), data)?;
            } else if let Some(path) = name.strip_prefix("resources/") {
                if !safe_archive_path(path) || private_path(path) || !permitted_input(path) {
                    return Err(invalid("Invalid checkpoint resource path"));
                }
                resource_paths.insert(path.to_owned());
                project.add_input(path.to_owned(), data)?;
            } else if let Some(path) = name.strip_prefix("classes/") {
                if !safe_archive_path(path) || !path.ends_with(".class") {
                    return Err(invalid("Invalid checkpoint class path"));
                }
                project.original_bytecode.insert(path.to_owned(), data);
            } else {
                return Err(invalid("Unknown checkpoint entry"));
            }
        }
        if project
            .sources
            .iter()
            .map(|s| &s.path)
            .ne(source_paths.iter())
            || project.resources.keys().ne(resource_paths.iter())
        {
            return Err(invalid("Checkpoint input kind does not match its content"));
        }
        let mut sources: BTreeMap<_, _> = project
            .sources
            .into_iter()
            .map(|s| (s.path.clone(), s))
            .collect();
        project.sources = manifest
            .source_order
            .into_iter()
            .map(|path| {
                sources
                    .remove(&path)
                    .ok_or_else(|| invalid("Invalid checkpoint source order"))
            })
            .collect::<Result<Vec<_>>>()?;
        if !sources.is_empty() {
            return Err(invalid("Incomplete checkpoint source order"));
        }
        project.validate_tree()?;
        // A reconstructed JAR must retain its original-class and resource checks after restart.
        // Only an imported Gradle project has an actual build root in its original inputs.
        let build_root = GRADLE_ROOT_FILES.iter().any(|path| {
            project.sources.iter().any(|file| file.path == *path)
                || project.resources.contains_key(*path)
        });
        if project.gradle_project != build_root
            || (build_root && !project.original_bytecode.is_empty())
        {
            return Err(invalid(
                "Checkpoint project format does not match its inputs",
            ));
        }
        check_file_tree(project.original_bytecode.keys().map(String::as_str))
            .map_err(|e| invalid(e.to_string()))?;
        if project.bytecode_only != project.needs_sources(&project.sources) {
            return Err(invalid("Invalid checkpoint bytecode state"));
        }
        let descriptor = project
            .sources
            .iter()
            .find(|s| s.path == project.descriptor)
            .ok_or_else(|| invalid("Missing checkpoint descriptor"))?;
        let relative = descriptors::source_name(&project.descriptor)
            .ok_or_else(|| invalid("Invalid checkpoint descriptor path"))?;
        let properties = gradle_properties(
            project
                .sources
                .iter()
                .find(|s| s.path == "gradle.properties")
                .map(|s| s.content.as_str()),
        );
        let (loader, metadata) =
            descriptors::parse(relative, descriptor.content.as_bytes(), &properties)?;
        let (id, name, entrypoint) = descriptors::identity(&metadata, loader, &properties)?;
        let class_entrypoint = descriptors::mod_class(&project.original_bytecode, loader, &id)
            .map(|path| path.trim_end_matches(".class").replace('/', "."));
        let mut candidates = project.sources.iter().filter_map(|source| {
            let (_, kind, relative) = source_root(&source.path)?;
            (kind == "java" && source.content.contains("@Mod("))
                .then(|| {
                    relative
                        .strip_suffix(".java")
                        .map(|name| name.replace('/', "."))
                })
                .flatten()
        });
        let source_entrypoint = match (candidates.next(), candidates.next()) {
            (Some(candidate), None) if matches!(loader, Loader::Forge | Loader::NeoForge) => {
                Some(candidate)
            }
            _ => None,
        };
        if loader != project.loader
            || id != project.id
            || name != project.name
            || metadata != project.metadata
            || (project.entrypoint != entrypoint
                && class_entrypoint.as_ref() != Some(&project.entrypoint)
                && source_entrypoint.as_ref() != Some(&project.entrypoint))
            || project.entrypoint.len() > 1024
            || project.entrypoint.chars().any(char::is_control)
        {
            return Err(invalid("Checkpoint identity does not match descriptor"));
        }
        Ok(project)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zip(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, data) in files {
            zip.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    fn roundtrip(project: &JavaProject) {
        let restored = JavaProject::from_checkpoint(&project.checkpoint().unwrap()).unwrap();
        assert_eq!(restored.loader, project.loader);
        assert_eq!(restored.id, project.id);
        assert_eq!(restored.name, project.name);
        assert_eq!(restored.entrypoint, project.entrypoint);
        assert_eq!(restored.sources, project.sources);
        assert_eq!(restored.metadata, project.metadata);
        assert_eq!(restored.resources, project.resources);
        assert_eq!(restored.original_bytecode, project.original_bytecode);
        assert_eq!(restored.descriptor, project.descriptor);
        assert_eq!(restored.gradle_project, project.gradle_project);
        assert_eq!(restored.bytecode_only, project.bytecode_only);
    }

    #[test]
    fn starters_and_imports_roundtrip() {
        roundtrip(&new_project());
        for loader in [
            Loader::Fabric,
            Loader::Quilt,
            Loader::Forge,
            Loader::NeoForge,
        ] {
            roundtrip(
                &create_project_for(loader, "testmod", "Test Mod", "1.20.1", "1.0.0").unwrap(),
            );
        }
        let descriptor = br#"{"schemaVersion":1,"id":"testmod","name":"Test Mod","version":"1.0","license":"MIT"}"#;
        let jar = zip(&[
            ("fabric.mod.json", descriptor),
            ("demo/Test.class", b"class bytes"),
            ("assets/testmod/image.png", b"\x89PNG"),
            ("LICENSE", b"MIT"),
        ]);
        let mut imported = inspect_jar(&jar).unwrap();
        roundtrip(&imported);
        imported.gradle_project = true;
        assert!(imported.checkpoint().is_err());
        let gradle = zip(&[
            ("build.gradle", b"plugins {}"),
            ("src/main/resources/fabric.mod.json", descriptor),
            ("src/main/resources/assets/testmod/image.png", b"\x89PNG"),
            ("LICENSE", b"MIT"),
        ]);
        roundtrip(&import_gradle_archive(&gradle).unwrap());
    }

    #[test]
    fn checkpoint_preserves_maximum_length_imported_paths() {
        let descriptor = br#"{"schemaVersion":1,"id":"testmod","version":"1.0"}"#;
        let mut path = format!(
            "src/main/resources/{}/{}/",
            "a".repeat(240),
            "b".repeat(240)
        );
        path.push_str(&"c".repeat(512 - path.len() - 4));
        path.push_str(".png");
        assert_eq!(path.len(), 512);
        let gradle = zip(&[
            ("build.gradle", b"plugins {}"),
            ("src/main/resources/fabric.mod.json", descriptor),
            (&path, b"binary"),
        ]);
        roundtrip(&import_gradle_archive(&gradle).unwrap());
    }

    #[test]
    fn zip_limits_are_independent_and_inclusive() {
        let archive = zip(&[("one", b"ab"), ("two", b"cd")]);
        let read = |max_archive, max_expanded, max_entries| {
            read_zip_entries_bounded(
                &archive,
                |_| true,
                max_archive,
                max_expanded,
                max_entries,
                safe_archive_path,
            )
        };
        assert!(read(archive.len(), 4, 2).is_ok());
        assert!(read(archive.len() - 1, 4, 2).is_err());
        assert!(read(archive.len(), 3, 2).is_err());
        assert!(read(archive.len(), 4, 1).is_err());
    }

    #[test]
    fn rejects_unsafe_and_corrupt_checkpoints() {
        let original = new_project().checkpoint().unwrap();
        let mut entries = jar_entries(&original).unwrap();
        entries.insert("sources/../evil.java".into(), b"bad".to_vec());
        let refs = entries
            .iter()
            .map(|(n, b)| (n.as_str(), b.as_slice()))
            .collect::<Vec<_>>();
        assert!(JavaProject::from_checkpoint(&zip(&refs)).is_err());
        assert!(JavaProject::from_checkpoint(&original[..original.len() / 2]).is_err());
        let mut duplicate = zip(&[("manifest.json", b"{}"), ("manifest.jsoN", b"{}")]);
        let needle = b"manifest.jsoN";
        for index in (0..duplicate.len() - needle.len()).rev() {
            if &duplicate[index..index + needle.len()] == needle {
                duplicate[index + needle.len() - 1] = b'n';
            }
        }
        assert!(JavaProject::from_checkpoint(&duplicate).is_err());
        let mut entries = jar_entries(&original).unwrap();
        entries.insert(
            "sources/gradle.properties".into(),
            b"password=secret".to_vec(),
        );
        let refs = entries
            .iter()
            .map(|(n, b)| (n.as_str(), b.as_slice()))
            .collect::<Vec<_>>();
        assert!(JavaProject::from_checkpoint(&zip(&refs)).is_err());
        let mut entries = jar_entries(&original).unwrap();
        let manifest = entries.get_mut("manifest.json").unwrap();
        let mut json: serde_json::Value = serde_json::from_slice(manifest).unwrap();
        json["id"] = "other".into();
        *manifest = serde_json::to_vec(&json).unwrap();
        let refs = entries
            .iter()
            .map(|(n, b)| (n.as_str(), b.as_slice()))
            .collect::<Vec<_>>();
        assert!(JavaProject::from_checkpoint(&zip(&refs)).is_err());
        assert!(
            JavaProject::from_checkpoint(&zip(&[
                ("manifest.json", b"{}"),
                ("MANIFEST.JSON", b"{}")
            ]))
            .is_err()
        );
    }
}
