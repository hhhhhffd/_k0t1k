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
    assert_eq!(project.sources[0].path, "demo/Example.java");
    let bad = jar(&[("fabric.mod.json", METADATA), ("../evil", b"x")]);
    assert!(java_workshop::inspect_jar(&bad).is_err());
    let unsupported = jar(&[("fabric.mod.json", METADATA), ("build.gradle", b"script")]);
    assert!(java_workshop::inspect_jar(&unsupported).is_err());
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
        !java_workshop::inspect_jar(&jar(&[("fabric.mod.json", METADATA)]))
            .unwrap()
            .supports_fabric_loader("0.20.1")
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
    let error = java_workshop::build(
        &project,
        &[],
        "1.21.1",
        std::path::Path::new("/missing/javac"),
        std::path::Path::new("/missing/fabric.jar"),
        21,
    )
    .unwrap_err();
    assert!(error.to_string().contains("Select Java sources"));
}

#[test]
#[ignore = "requires explicitly supplied trusted javac and official Fabric Loader JAR"]
fn compiles_authored_fabric_initializer() {
    let javac = std::path::PathBuf::from(
        std::env::var_os("WORKSHOP_TEST_JAVAC").expect("WORKSHOP_TEST_JAVAC"),
    );
    let loader = std::path::PathBuf::from(
        std::env::var_os("WORKSHOP_TEST_FABRIC_LOADER").expect("WORKSHOP_TEST_FABRIC_LOADER"),
    );
    let project = java_workshop::new_project();
    let bytes =
        java_workshop::build(&project, &project.sources, "1.21.1", &javac, &loader, 21).unwrap();
    let mut jar = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    assert!(jar.by_name("workshop/Example.class").is_ok());
    assert!(jar.by_name("fabric.mod.json").is_ok());
    use std::io::Read;
    let mut metadata = Vec::new();
    jar.by_name("fabric.mod.json")
        .unwrap()
        .read_to_end(&mut metadata)
        .unwrap();
    let mut class = Vec::new();
    jar.by_name("workshop/Example.class")
        .unwrap()
        .read_to_end(&mut class)
        .unwrap();
    let imported_bytes = self::jar(&[
        ("fabric.mod.json", &metadata),
        ("workshop/Example.class", &class),
        ("LICENSE", b"license"),
        ("assets/example/a.txt", b"asset"),
    ]);
    let imported = java_workshop::inspect_jar(&imported_bytes).unwrap();
    assert!(imported.bytecode_only);
    let rebuilt =
        java_workshop::build(&imported, &project.sources, "1.21.1", &javac, &loader, 21).unwrap();
    let mut rebuilt = zip::ZipArchive::new(Cursor::new(rebuilt)).unwrap();
    assert!(rebuilt.by_name("LICENSE").is_ok());
    assert!(rebuilt.by_name("assets/example/a.txt").is_ok());
    let broken = vec![SourcePreview {
        path: "workshop/Example.java".into(),
        content: "this is not Java".into(),
    }];
    let error = java_workshop::build(&project, &broken, "1.21.1", &javac, &loader, 21).unwrap_err();
    assert!(error.to_string().contains("error:"), "{error}");
}

#[test]
#[ignore = "requires trusted Java, javac, official loader and official decompiler"]
fn decompiles_authored_bytecode_for_review() {
    let javac = std::path::PathBuf::from(std::env::var_os("WORKSHOP_TEST_JAVAC").unwrap());
    let java = std::path::PathBuf::from(std::env::var_os("WORKSHOP_TEST_JAVA").unwrap());
    let loader = std::path::PathBuf::from(std::env::var_os("WORKSHOP_TEST_FABRIC_LOADER").unwrap());
    let decompiler =
        std::path::PathBuf::from(std::env::var_os("WORKSHOP_TEST_DECOMPILER").unwrap());
    let original = java_workshop::new_project();
    let bytes =
        java_workshop::build(&original, &original.sources, "1.21.1", &javac, &loader, 21).unwrap();
    let imported = java_workshop::inspect_jar(&bytes).unwrap();
    assert!(imported.bytecode_only);
    let sources = java_workshop::decompile(&imported, &java, &decompiler).unwrap();
    assert_eq!(sources.len(), 1);
    assert_eq!(sources[0].path, "workshop/Example.java");
    assert!(sources[0].content.contains("ModInitializer"));
    assert!(java_workshop::build(&imported, &sources, "1.21.1", &javac, &loader, 21).is_ok());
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
    assert!(a.sources[0].path.starts_with("workshop/"));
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
