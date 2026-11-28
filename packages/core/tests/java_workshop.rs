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

// An actual class-file annotation table, including a lookalike annotation constant when the
// table is disabled. Artifact checks must not accept a string found somewhere in bytecode.
fn fml_class(name: &str, annotation: &str, id: &str, annotated: bool) -> Vec<u8> {
    fn short(out: &mut Vec<u8>, n: u16) {
        out.extend(n.to_be_bytes());
    }
    fn utf(out: &mut Vec<u8>, s: &str) {
        out.push(1);
        short(out, s.len() as u16);
        out.extend_from_slice(s.as_bytes());
    }
    let mut v = vec![0xca, 0xfe, 0xba, 0xbe, 0, 0, 0, 61, 0, 14];
    utf(&mut v, name);
    v.push(7);
    short(&mut v, 1);
    utf(&mut v, "java/lang/Object");
    v.push(7);
    short(&mut v, 3);
    for s in [
        "RuntimeVisibleAnnotations",
        annotation,
        "value",
        id,
        "<init>",
        "()V",
        "Code",
    ] {
        utf(&mut v, s);
    }
    v.push(12);
    short(&mut v, 9);
    short(&mut v, 10);
    v.push(10);
    short(&mut v, 4);
    short(&mut v, 12);
    for s in [0x21, 2, 4, 0, 0, 1, 1, 9, 10, 1, 11] {
        short(&mut v, s);
    } // class + one public constructor
    v.extend(17u32.to_be_bytes());
    v.extend([0, 1, 0, 1, 0, 0, 0, 5, 0x2a, 0xb7, 0, 13, 0xb1, 0, 0, 0, 0]);
    short(&mut v, annotated as u16);
    if annotated {
        short(&mut v, 5);
        v.extend(11u32.to_be_bytes());
        for s in [1, 6, 1, 7] {
            short(&mut v, s);
        }
        v.push(b's');
        short(&mut v, 8);
    }
    v
}

#[test]
fn native_starters_and_jar_import_match_each_loader_and_version() {
    use k0t1k_core::content::Loader::*;
    for (loader, mc, lv, descriptor, marker, ann) in [
        (
            Fabric,
            "1.21.1",
            "0.16.10",
            "fabric.mod.json",
            "net.fabricmc.api.ModInitializer",
            "",
        ),
        (
            Quilt,
            "1.20.1",
            "0.26.3",
            "quilt.mod.json",
            "org.quiltmc.loader.api.entrypoint.PreLaunchEntrypoint",
            "",
        ),
        (
            Forge,
            "1.20.1",
            "47.2.0",
            "META-INF/mods.toml",
            "net.minecraftforge.fml.common.Mod",
            "Lnet/minecraftforge/fml/common/Mod;",
        ),
        (
            NeoForge,
            "1.20.4",
            "20.4.253",
            "META-INF/mods.toml",
            "net.neoforged.fml.common.Mod",
            "Lnet/neoforged/fml/common/Mod;",
        ),
        (
            NeoForge,
            "1.21.1",
            "21.1.267",
            "META-INF/neoforge.mods.toml",
            "net.neoforged.fml.common.Mod",
            "Lnet/neoforged/fml/common/Mod;",
        ),
    ] {
        let p = java_workshop::create_project_for(loader, "native_example", "Display Name", mc, lv)
            .unwrap();
        assert_eq!(p.loader, loader);
        let files = p.initial_sources_for(mc, loader, lv).unwrap();
        assert!(
            files
                .iter()
                .any(|f| f.path.ends_with(".java") && f.content.contains(marker))
        );
        let tree = p.workspace_files_for(&files, mc, loader).unwrap();
        let data = &tree[&format!("src/main/resources/{descriptor}")];
        let internal = p.entrypoint.replace('.', "/");
        let class = format!("{internal}.class");
        let pack = |b: &[u8]| jar(&[(descriptor, data), (&class, b), ("LICENSE", b"Notice")]);
        let b = if ann.is_empty() {
            minimal_class(&internal)
        } else {
            fml_class(&internal, ann, "native_example", true)
        };
        let output = pack(&b);
        p.check_gradle_artifact_for(&output, &files, mc, loader, lv)
            .unwrap();
        let imported = java_workshop::inspect_jar(&output).unwrap();
        assert_eq!(imported.loader, loader);
        assert_eq!(imported.entrypoint, p.entrypoint);
        assert!(imported.supports_loader(loader, lv));
        assert!(
            p.check_gradle_artifact_for(&output, &files, mc, loader, "0.0.1")
                .is_err()
        );
        assert!(
            p.check_gradle_artifact_for(&output, &files, "1.19.4", loader, lv)
                .is_err()
        );
        for other in [Fabric, Quilt, Forge, NeoForge]
            .into_iter()
            .filter(|l| *l != loader)
        {
            assert!(
                p.check_gradle_artifact_for(&output, &files, mc, other, lv)
                    .is_err()
            );
        }
        if !ann.is_empty() {
            for bad in [
                fml_class(&internal, ann, "other_id", true),
                fml_class(&internal, ann, "native_example", false),
                fml_class(&internal, "Lsome/other/Mod;", "native_example", true),
            ] {
                assert!(
                    p.check_gradle_artifact_for(&pack(&bad), &files, mc, loader, lv)
                        .is_err()
                );
            }
        }
    }
}

#[test]
fn a_loader_port_keeps_code_assets_license_and_can_restore_the_original_descriptor() {
    use k0t1k_core::content::Loader::*;
    let original = java_workshop::inspect_jar(&jar(&[
        ("fabric.mod.json", MIXIN_MOD),
        (
            "src/main/java/demo/Main.java",
            b"package demo; class Main { int keep = 27; }",
        ),
        ("LICENSE", b"Notice"),
        ("assets/demo/icon.png", b"\0image"),
    ]))
    .unwrap();
    let initial = original
        .initial_sources_for("1.20.1", Forge, "47.2.0")
        .unwrap();
    let files = original
        .workspace_files_for(&initial, "1.20.1", Forge)
        .unwrap();
    assert!(!files.contains_key("src/main/resources/fabric.mod.json"));
    assert_eq!(files["gradle/workshop-origin/fabric.json"], MIXIN_MOD);
    assert!(files.contains_key("src/main/resources/META-INF/mods.toml"));
    assert_eq!(
        files["src/main/java/demo/Main.java"],
        b"package demo; class Main { int keep = 27; }"
    );
    assert_eq!(files["src/main/resources/LICENSE"], b"Notice");
    assert_eq!(files["src/main/resources/assets/demo/icon.png"], b"\0image");
    let restored = original
        .retarget_descriptors(
            &java_workshop::SourceSet::new(initial).unwrap(),
            Forge,
            Fabric,
            "1.21.1",
            "0.16.10",
        )
        .unwrap();
    let json: serde_json::Value = serde_json::from_str(
        restored
            .content("src/main/resources/fabric.mod.json")
            .unwrap(),
    )
    .unwrap();
    assert_eq!(json["mixins"][0]["config"], "demo.mixins.json");
    assert_eq!(json["depends"]["minecraft"], "1.21.1");
    assert!(
        restored
            .content("src/main/resources/META-INF/mods.toml")
            .is_none()
    );
    assert!(
        restored
            .content("gradle/workshop-origin/forge.toml")
            .is_some()
    );
}

#[test]
fn ports_read_the_reviewed_metadata_and_keep_shared_mixin_and_license_declarations() {
    use k0t1k_core::content::Loader::*;
    let p = java_workshop::inspect_jar(&jar(&[("fabric.mod.json", MIXIN_MOD)])).unwrap();
    let mut sources =
        java_workshop::SourceSet::new(p.initial_sources_for("1.20.1", Fabric, "0.16.2").unwrap())
            .unwrap();
    let path = "src/main/resources/fabric.mod.json";
    let mut m: serde_json::Value = serde_json::from_str(sources.content(path).unwrap()).unwrap();
    m["license"] = serde_json::json!(["MIT", "Apache-2.0"]);
    m["version"] = "1.3.0".into();
    m["name"] = "Reviewed name".into();
    sources
        .apply(vec![SourcePreview {
            path: path.into(),
            content: m.to_string(),
        }])
        .unwrap();
    let quilt = p
        .retarget_descriptors(&sources, Fabric, Quilt, "1.20.1", "0.26.3")
        .unwrap();
    let q: serde_json::Value =
        serde_json::from_str(quilt.content("src/main/resources/quilt.mod.json").unwrap()).unwrap();
    assert_eq!(q["quilt_loader"]["metadata"]["license"], m["license"]);
    assert_eq!(q["quilt_loader"]["metadata"]["name"], "Reviewed name");
    assert_eq!(q["quilt_loader"]["version"], "1.3.0");
    assert_eq!(q["mixin"][0]["config"], "demo.mixins.json");
    assert_eq!(q["access_widener"], "demo.accesswidener");
    assert_eq!(q["quilt_loader"]["jars"][0], "META-INF/jars/support.jar");
    let forge = p
        .retarget_descriptors(&sources, Fabric, Forge, "1.20.1", "47.2.0")
        .unwrap();
    let f: toml::Table = toml::from_str(
        forge
            .content("src/main/resources/META-INF/mods.toml")
            .unwrap(),
    )
    .unwrap();
    let license = f["license"].as_str().unwrap();
    assert!(license.contains("MIT") && license.contains("Apache-2.0"));
}

#[test]
fn renaming_a_fabric_descriptor_is_not_a_ported_quilt_entrypoint() {
    use k0t1k_core::content::Loader::{Fabric, Quilt};
    let p = java_workshop::create_project_for(Fabric, "sample_mod", "Sample", "1.20.1", "0.16.2")
        .unwrap();
    let reviewed = p.initial_sources_for("1.20.1", Quilt, "0.26.3").unwrap();
    let files = p.workspace_files_for(&reviewed, "1.20.1", Quilt).unwrap();
    let internal = p.entrypoint.replace('.', "/");
    let file = format!("{internal}.class");
    let validate = |class: &[u8]| {
        p.check_gradle_artifact_for(
            &jar(&[
                (
                    "quilt.mod.json",
                    &files["src/main/resources/quilt.mod.json"],
                ),
                (&file, class),
            ]),
            &reviewed,
            "1.20.1",
            Quilt,
            "0.26.3",
        )
    };
    let plain = minimal_class(&internal);
    assert!(validate(&plain).is_err());
    let with_interface = |name: &str| {
        let mut bytes = plain[..plain.len() - 14].to_vec();
        bytes[9] = 7;
        bytes.push(1);
        bytes.extend((name.len() as u16).to_be_bytes());
        bytes.extend(name.bytes());
        bytes.extend([7, 0, 5]);
        for v in [0x21u16, 2, 4, 1, 6, 0, 0, 0] {
            bytes.extend(v.to_be_bytes());
        }
        bytes
    };
    assert!(validate(&with_interface("net/fabricmc/api/ModInitializer")).is_err());
    assert!(
        validate(&with_interface(
            "org/quiltmc/loader/api/entrypoint/PreLaunchEntrypoint"
        ))
        .is_ok()
    );
}

#[test]
fn imports_neoforge_template_without_evaluating_gradle_and_rejects_ambiguous_projects() {
    use k0t1k_core::content::Loader;
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("src/main/templates/META-INF");
    std::fs::create_dir_all(&path).unwrap();
    std::fs::write(root.path().join("build.gradle"), "// authored").unwrap();
    std::fs::write(
        root.path().join("gradle.properties"),
        "mod_id=example\nmod_version=1.0.0\nmod_name=Template\n",
    )
    .unwrap();
    let source = "license='MIT'\n[[mods]]\nmodId='${mod_id}'\ndisplayName='${mod_name}'\nversion='${mod_version}'\n[[dependencies.${mod_id}]]\nmodId='neoforge'\ntype='required'\nversionRange='[21,)'\n";
    std::fs::write(path.join("neoforge.mods.toml"), source).unwrap();
    let project = java_workshop::import_gradle_project(root.path()).unwrap();
    assert_eq!(project.loader, Loader::NeoForge);
    assert_eq!(project.id, "example");
    assert_eq!(project.name, "Template");
    let files = project
        .initial_sources_for("1.21.1", Loader::NeoForge, "21.1.267")
        .unwrap();
    let tree = project
        .workspace_files_for(&files, "1.21.1", Loader::NeoForge)
        .unwrap();
    assert_eq!(
        tree["src/main/templates/META-INF/neoforge.mods.toml"],
        source.as_bytes()
    );
    let ambiguity = jar(&[("fabric.mod.json", METADATA), ("quilt.mod.json", b"{}")]);
    assert!(java_workshop::inspect_jar(&ambiguity).is_err());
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
