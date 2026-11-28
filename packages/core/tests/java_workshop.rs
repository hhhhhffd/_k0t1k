use std::io::{Cursor, Write};

use k0t1k_core::java_workshop::{self, SourcePreview};
use zip::{ZipWriter, write::SimpleFileOptions};

fn jar(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in entries {
        zip.start_file(*name, SimpleFileOptions::default()).unwrap();
        zip.write_all(data).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

const METADATA: &[u8] = br#"{"schemaVersion":1,"id":"example","version":"1.0.0","entrypoints":{"main":["demo.Example"]}}"#;

// A valid, empty public class with four constant pool entries; the tests never load it.
fn minimal_class(internal_name: &str) -> Vec<u8> {
    let mut bytes = vec![0xca, 0xfe, 0xba, 0xbe, 0, 0, 0, 52, 0, 5];
    for (index, value) in [(1u16, internal_name), (3, "java/lang/Object")] {
        bytes.push(1);
        bytes.extend((value.len() as u16).to_be_bytes());
        bytes.extend(value.bytes());
        bytes.push(7);
        bytes.extend(index.to_be_bytes());
    }
    for value in [0x21u16, 2, 4, 0, 0, 0, 0] {
        bytes.extend(value.to_be_bytes());
    }
    bytes
}

const MIXIN_MOD: &[u8] = br#"{"schemaVersion":1,"id":"fixture","version":"1.2.0","entrypoints":{"main":["demo.Main"],"client":[{"adapter":"default","value":"demo.Client::setup"}]},"mixins":[{"config":"demo.mixins.json","environment":"client"}],"accessWidener":"demo.accesswidener","jars":[{"file":"META-INF/jars/support.jar"}],"depends":{"minecraft":"~1.20.1","fabric-api":"*"}}"#;
const MIXINS: &[u8] =
    br#"{"required":true,"package":"demo.mixin","client":["Hud"],"refmap":"demo-refmap.json"}"#;

#[test]
fn reviewed_gradle_workspace_preserves_and_checks_an_entire_fabric_mod() {
    let main = minimal_class("demo/Main");
    let client = minimal_class("demo/Client");
    let mixin = minimal_class("demo/mixin/Hud");
    let nested = jar(&[("library.txt", b"authored test library")]);
    let mut entries: Vec<(&str, &[u8])> = vec![
        ("fabric.mod.json", MIXIN_MOD),
        ("demo/Main.class", &main),
        ("demo/Client.class", &client),
        ("demo/mixin/Hud.class", &mixin),
        ("demo.mixins.json", MIXINS),
        ("demo-refmap.json", b"{}"),
        ("demo.accesswidener", b"accessWidener v2 intermediary\n"),
        ("META-INF/jars/support.jar", &nested),
        ("LICENSE", b"Original notice"),
        ("assets/demo/icon.png", b"\x89PNG\0"),
        ("assets/demo/old.txt", b"replace me"),
    ];
    let input = jar(&entries);
    let project = java_workshop::inspect_jar(&input).unwrap();
    assert!(project.bytecode_only);
    assert_eq!(project.entrypoint, "demo.Main");
    assert!(java_workshop::verify_gradle_artifact(&input, "fixture", "1.20.1").is_ok());
    assert!(java_workshop::verify_gradle_artifact(&input, "wrong_id", "1.20.1").is_err());
    assert!(java_workshop::verify_gradle_artifact(&input, "fixture", "1.21.11").is_err());
    for missing in [
        "demo/Client.class",
        "demo/mixin/Hud.class",
        "demo.mixins.json",
        "demo-refmap.json",
        "demo.accesswidener",
        "META-INF/jars/support.jar",
    ] {
        let changed = entries
            .iter()
            .copied()
            .filter(|(name, _)| *name != missing)
            .collect::<Vec<_>>();
        assert!(
            java_workshop::verify_gradle_artifact(&jar(&changed), "fixture", "1.20.1").is_err(),
            "{missing}"
        );
    }
    let mut reviewed = project.initial_sources("1.21.11").unwrap();
    reviewed.retain(|f| !f.path.ends_with("/old.txt"));
    reviewed.push(SourcePreview {
        path: "src/main/java/demo/Main.java".into(),
        content: "package demo; class Main {}".into(),
    });
    let descriptor = reviewed
        .iter_mut()
        .find(|f| f.path == "src/main/resources/fabric.mod.json")
        .unwrap();
    let mut descriptor_json: serde_json::Value = serde_json::from_str(&descriptor.content).unwrap();
    assert_eq!(descriptor_json["depends"]["minecraft"], "1.21.11");
    descriptor_json["depends"]["minecraft"] = "~1.21.11".into();
    descriptor.content = serde_json::to_string(&descriptor_json).unwrap();
    let files = project.workspace_files(&reviewed, "1.21.11").unwrap();
    assert!(!files.contains_key("src/main/resources/assets/demo/old.txt"));
    assert_eq!(
        files["src/main/resources/META-INF/jars/support.jar"],
        nested
    );
    assert_eq!(files["src/main/resources/demo.mixins.json"], MIXINS);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&files["src/main/resources/fabric.mod.json"])
            .unwrap()["depends"]["minecraft"],
        "~1.21.11"
    );
    entries[0].1 = &files["src/main/resources/fabric.mod.json"];
    entries.retain(|(name, _)| *name != "assets/demo/old.txt");
    project
        .check_gradle_artifact(&jar(&entries), &reviewed, "1.21.11")
        .unwrap();
    entries.retain(|(name, _)| *name != "LICENSE");
    assert!(
        project
            .check_gradle_artifact(&jar(&entries), &reviewed, "1.21.11")
            .is_err()
    );
}

#[test]
fn import_gradle_tree_preserves_scripts_resources_and_ignores_private_data() {
    let root = tempfile::tempdir().unwrap();
    let files: Vec<(&str, &[u8])> = vec![
        ("settings.gradle.kts", b"// settings"),
        (
            "build.gradle",
            b"throw new RuntimeException('not executed by import')",
        ),
        ("gradle.properties", b"mod_id=fixture\n"),
        ("gradle/libs.versions.toml", b"[versions]\n"),
        (
            "src/main/resources/fabric.mod.json",
            br#"{"schemaVersion":1,"id":"${mod_id}","version":"${version}"}"#,
        ),
        ("src/main/resources/fixture.mixins.json", MIXINS),
        (
            "src/client/java/demo/Client.java",
            b"package demo; class Client {}",
        ),
        ("src/main/resources/assets/demo/icon.png", b"\0fixture"),
        ("build/stale.gradle", b"stale"),
        (".env", b"private fixture"),
        ("local.properties", b"private fixture"),
        (".gradle/init.gradle", b"private fixture"),
        ("README.md", b"Description"),
        ("LICENSE", b"Author's license"),
    ];
    let zip_dir = tempfile::tempdir().unwrap();
    let zip_path = zip_dir.path().join("sources.zip");
    let wrapped: Vec<_> = files
        .iter()
        .map(|(name, data)| (format!("project-source/{name}"), *data))
        .collect();
    std::fs::write(
        &zip_path,
        jar(&wrapped
            .iter()
            .map(|(n, b)| (n.as_str(), *b))
            .collect::<Vec<_>>()),
    )
    .unwrap();
    for (name, data) in files {
        let path = root.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, data).unwrap();
    }
    let project = java_workshop::import_gradle_project(root.path()).unwrap();
    assert_eq!(project.id, "fixture");
    let reviewed = project.initial_sources("26.2").unwrap();
    let stored = project.workspace_files(&reviewed, "26.2").unwrap();
    let from_zip = java_workshop::import_gradle_project(&zip_path).unwrap();
    assert_eq!(
        from_zip
            .workspace_files(&from_zip.initial_sources("26.2").unwrap(), "26.2")
            .unwrap(),
        stored
    );
    assert!(
        stored.contains_key("build.gradle")
            && stored.contains_key("gradle/libs.versions.toml")
            && stored.contains_key("src/client/java/demo/Client.java")
    );
    assert!(
        std::str::from_utf8(&stored["src/main/resources/fabric.mod.json"])
            .unwrap()
            .contains("${mod_id}")
    );
    assert_eq!(
        stored["src/main/resources/assets/demo/icon.png"],
        b"\0fixture"
    );
    assert!(!reviewed.iter().any(|f| f.path.ends_with(".png")));
    for excluded in [
        ".env",
        "local.properties",
        ".gradle/init.gradle",
        "build/stale.gradle",
    ] {
        assert!(!stored.contains_key(excluded));
    }
    std::fs::write(
        root.path().join("gradle.properties"),
        "mod_id=fixture\nmavenPassword=fixture-secret\n",
    )
    .unwrap();
    assert!(
        java_workshop::import_gradle_project(root.path())
            .unwrap_err()
            .to_string()
            .contains("credential")
    );
}

#[cfg(unix)]
#[test]
fn import_gradle_tree_rejects_links_to_files_outside_project() {
    let parent = tempfile::tempdir().unwrap();
    let root = parent.path().join("project");
    let resources = root.join("src/main/resources");
    std::fs::create_dir_all(&resources).unwrap();
    std::fs::write(root.join("build.gradle"), "//fixture").unwrap();
    std::fs::write(resources.join("fabric.mod.json"), METADATA).unwrap();
    let outside = parent.path().join("notes");
    std::fs::write(&outside, "not project input").unwrap();
    std::os::unix::fs::symlink(&outside, resources.join("external.json")).unwrap();
    assert!(
        java_workshop::import_gradle_project(&root)
            .unwrap_err()
            .to_string()
            .contains("link")
    );
}

#[test]
fn false_class_entries_and_portable_path_collisions_are_not_valid_output() {
    let mut m: serde_json::Value = serde_json::from_slice(METADATA).unwrap();
    m["depends"] = serde_json::json!({"minecraft":"1.21.1"});
    let m = serde_json::to_vec(&m).unwrap();
    let bytes = jar(&[
        ("fabric.mod.json", &m),
        ("demo/Example.class", &minimal_class("demo/OtherClass")),
    ]);
    assert!(java_workshop::verify_gradle_artifact(&bytes, "example", "1.21.1").is_err());
    let mut incomplete = minimal_class("demo/Example");
    incomplete.pop();
    let bytes = jar(&[("fabric.mod.json", &m), ("demo/Example.class", &incomplete)]);
    assert!(java_workshop::verify_gradle_artifact(&bytes, "example", "1.21.1").is_err());
    for paths in [
        ["a/One.java", "A/Two.java"],
        ["build.gradle", "build.gradle/sub.gradle"],
        ["gradle/libs.versions.toml", "Gradle/libs.versions.toml"],
    ] {
        let files = paths.map(|path| SourcePreview {
            path: path.into(),
            content: String::new(),
        });
        assert!(java_workshop::validate_sources(&files).is_err());
    }
    for path in [
        ".git/secret.gradle",
        "src/main/resources/demo.p12",
        "src/main/resources/CON .txt",
        "src/main/resources/COM¹.txt",
    ] {
        assert!(
            java_workshop::validate_sources(&[SourcePreview {
                path: path.into(),
                content: String::new()
            }])
            .is_err(),
            "{path}"
        );
    }
}

#[test]
fn import_sources_and_reject_unsafe_entries() {
    let bytes = jar(&[
        ("fabric.mod.json", METADATA),
        ("demo/Example.java", b"package demo; class Example {}"),
        ("LICENSE", b"license"),
        ("assets/example/readme.txt", b"asset"),
    ]);
    let project = java_workshop::inspect_jar(&bytes).unwrap();
    assert_eq!(project.id, "example");
    assert_eq!(project.entrypoint, "demo.Example");
    assert!(!project.bytecode_only);
    assert!(
        project
            .sources
            .iter()
            .any(|f| f.path == "src/main/java/demo/Example.java")
    );
    let bad = jar(&[("fabric.mod.json", METADATA), ("../evil", b"x")]);
    assert!(java_workshop::inspect_jar(&bad).is_err());
    let embedded_script = jar(&[
        ("fabric.mod.json", METADATA),
        ("build.gradle", b"not a project script"),
    ]);
    let project = java_workshop::inspect_jar(&embedded_script).unwrap();
    let files = project
        .workspace_files(&project.initial_sources("1.20.1").unwrap(), "1.20.1")
        .unwrap();
    assert!(!files.contains_key("build.gradle"));
    assert_eq!(
        files["src/main/resources/build.gradle"],
        b"not a project script"
    );
}

#[test]
fn imported_loader_constraints_require_a_proven_match() {
    let make = |dependency: serde_json::Value| {
        let mut metadata: serde_json::Value = serde_json::from_slice(METADATA).unwrap();
        metadata["depends"] = serde_json::json!({ "fabricloader": dependency });
        java_workshop::inspect_jar(&jar(&[(
            "fabric.mod.json",
            &serde_json::to_vec(&metadata).unwrap(),
        )]))
        .unwrap()
    };
    let project = make(serde_json::json!([">=0.15.0 <0.17.0", ">=0.20.0 <0.21.0"]));
    assert!(project.supports_fabric_loader("0.20.1"));
    assert!(!project.supports_fabric_loader("0.19.0"));
    assert!(!project.supports_fabric_loader("invalid"));
    assert!(!make(serde_json::json!([">=0.15", 42])).supports_fabric_loader("0.20.1"));
    assert!(
        java_workshop::inspect_jar(&jar(&[("fabric.mod.json", METADATA)]))
            .unwrap()
            .supports_fabric_loader("0.20.1")
    );
}

#[test]
fn artifact_loader_check_uses_output_descriptor_and_fails_closed() {
    use k0t1k_core::content::Loader;
    let project = java_workshop::create_project("example", "Example").unwrap();
    let class = minimal_class(&project.entrypoint.replace('.', "/"));
    let class_path = format!("{}.class", project.entrypoint.replace('.', "/"));
    let build = |dependency: Option<&str>, id: &str, minecraft: &str| {
        let mut depends = serde_json::json!({"minecraft": minecraft});
        if let Some(dependency) = dependency {
            depends["fabricloader"] = dependency.into();
        }
        let metadata = serde_json::json!({"schemaVersion": 1, "id": id, "version": "1.0", "entrypoints": {"main": [project.entrypoint]}, "depends": depends}).to_string();
        jar(&[
            ("fabric.mod.json", metadata.as_bytes()),
            (&class_path, &class),
        ])
    };
    let reviewed = project.initial_sources("1.21.1").unwrap();
    let check = |bytes: &[u8], loader, version| {
        project.check_gradle_artifact_for(bytes, &reviewed, "1.21.1", loader, version)
    };
    let good = build(Some(">=0.16.0"), "example", "1.21.1");
    assert!(check(&good, Loader::Fabric, "0.16.5").is_ok());
    assert!(check(&good, Loader::Fabric, "0.15.0").is_err());
    assert!(check(&good, Loader::Quilt, "0.16.5").is_err());
    assert!(check(&build(None, "example", "1.21.1"), Loader::Fabric, "0.16.5").is_err());
    assert!(
        check(
            &build(Some(">=0.16.0"), "other", "1.21.1"),
            Loader::Fabric,
            "0.16.5"
        )
        .is_err()
    );
    assert!(
        check(
            &build(Some(">=0.16.0"), "example", "1.20.1"),
            Loader::Fabric,
            "0.16.5"
        )
        .is_err()
    );
}

#[test]
fn bytecode_only_is_explicit_and_cannot_build_without_sources() {
    let bytes = jar(&[
        ("fabric.mod.json", METADATA),
        ("demo/Example.class", b"bytecode"),
    ]);
    let project = java_workshop::inspect_jar(&bytes).unwrap();
    assert!(project.bytecode_only);
    let files = project.initial_sources("1.21.1").unwrap();
    assert!(project.needs_sources(&files));
    assert!(project.workspace_files(&files, "1.21.1").is_err());
}

#[test]
#[ignore = "requires trusted Java and verified Vineflower"]
fn decompiles_authored_bytecode_for_review() {
    let java = std::path::PathBuf::from(std::env::var_os("WORKSHOP_TEST_JAVA").unwrap());
    let decompiler =
        std::path::PathBuf::from(std::env::var_os("WORKSHOP_TEST_DECOMPILER").unwrap());
    let bytes = jar(&[
        ("fabric.mod.json", METADATA),
        ("demo/Example.class", &minimal_class("demo/Example")),
    ]);
    let imported = java_workshop::inspect_jar(&bytes).unwrap();
    let mut reviewed = imported.initial_sources("1.21.1").unwrap();
    assert!(imported.needs_sources(&reviewed));
    let recovered = java_workshop::decompile(&imported, &java, &decompiler).unwrap();
    assert!(recovered.iter().any(
        |f| f.path == "src/main/java/demo/Example.java" && f.content.contains("class Example")
    ));
    reviewed.extend(recovered);
    assert!(!imported.needs_sources(&reviewed));
    assert!(imported.workspace_files(&reviewed, "1.21.1").is_ok());
}

#[test]
fn new_projects_use_distinct_safe_ids_and_packages() {
    let a = java_workshop::create_project("my-mod", "My Mod").unwrap();
    let b = java_workshop::create_project("my_mod", "My Other Mod").unwrap();
    let c = java_workshop::create_project("my_2dmod", "Another Mod").unwrap();
    assert_ne!(a.entrypoint, b.entrypoint);
    assert_ne!(a.entrypoint, c.entrypoint);
    assert_eq!(a.id, "my-mod");
    assert_eq!(a.name, "My Mod");
    assert!(a.sources[0].path.starts_with("src/main/java/workshop/"));
    assert!(a.sources[0].content.contains("package workshop."));
    for id in ["a", "1mod", "Upper", "a/b", "a.b"] {
        assert!(java_workshop::create_project(id, "Name").is_err(), "{id}");
    }
    assert!(java_workshop::create_project("valid", "\n").is_err());
}

#[test]
fn validates_sources_and_case_collisions() {
    let file = |path: &str| SourcePreview {
        path: path.into(),
        content: "class A {}".into(),
    };
    assert!(java_workshop::validate_sources(&[file("a/A.java")]).is_ok());
    assert!(java_workshop::validate_sources(&[file("../A.java")]).is_err());
    assert!(java_workshop::validate_sources(&[file("a/A.java"), file("a/a.java")]).is_err());
}
