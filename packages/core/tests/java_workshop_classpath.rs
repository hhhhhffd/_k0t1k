use k0t1k_core::{
    java_workshop::{self, SourcePreview},
    java_workshop_classpath,
};
use std::path::PathBuf;

#[tokio::test]
async fn unsupported_version_and_corrupt_cache_fail_closed() {
    let cache = tempfile::tempdir().unwrap();
    let client = reqwest::Client::new();
    assert_eq!(java_workshop_classpath::namespace("26.2"), Some("official"));
    assert_eq!(
        java_workshop_classpath::namespace("1.21.11"),
        Some("intermediary")
    );
    assert_eq!(java_workshop_classpath::namespace("1.20.1"), None);
    assert!(
        java_workshop_classpath::prepare(
            &client,
            cache.path(),
            "1.20.1",
            std::path::Path::new("/unused")
        )
        .await
        .is_err()
    );
    std::fs::write(cache.path().join("minecraft-26.2-client.jar"), b"bad").unwrap();
    assert!(
        java_workshop_classpath::prepare(
            &client,
            cache.path(),
            "26.2",
            std::path::Path::new("/unused")
        )
        .await
        .is_err()
    );
    assert_eq!(
        std::fs::read(cache.path().join("minecraft-26.2-client.jar")).unwrap(),
        b"bad"
    );
}

#[tokio::test]
#[ignore = "downloads the official 39 MB Minecraft client"]
async fn downloads_and_rechecks_official_client() {
    let cache = tempfile::tempdir().unwrap();
    let client = reqwest::Client::new();
    let target = java_workshop_classpath::prepare(
        &client,
        cache.path(),
        "26.2",
        std::path::Path::new("/unused"),
    )
    .await
    .unwrap();
    assert_eq!(target.namespace(), "official");
    let target = java_workshop_classpath::prepare(
        &client,
        cache.path(),
        "26.2",
        std::path::Path::new("/unused"),
    )
    .await
    .unwrap();
    assert_eq!(target.java_major(), 25);
}

#[tokio::test]
#[ignore = "requires verified official Minecraft, Fabric, remapper and locally trusted JDKs"]
async fn compiles_real_minecraft_api_in_both_namespaces() {
    let cache = tempfile::tempdir().unwrap();
    for (env, name) in [
        ("WORKSHOP_TEST_MC262", "minecraft-26.2-client.jar"),
        ("WORKSHOP_TEST_MC12111", "minecraft-1.21.11-client.jar"),
        ("WORKSHOP_TEST_MAPPINGS", "intermediary-1.21.11-v2.jar"),
        ("WORKSHOP_TEST_REMAPPER", "tiny-remapper-0.15.0-fat.jar"),
    ] {
        std::fs::copy(std::env::var_os(env).unwrap(), cache.path().join(name)).unwrap();
    }
    let java25 = PathBuf::from(std::env::var_os("WORKSHOP_TEST_JAVA25").unwrap());
    let javac25 = PathBuf::from(std::env::var_os("WORKSHOP_TEST_JAVAC25").unwrap());
    let javac21 = PathBuf::from(std::env::var_os("WORKSHOP_TEST_JAVAC21").unwrap());
    let loader = PathBuf::from(std::env::var_os("WORKSHOP_TEST_FABRIC_LOADER").unwrap());
    let client = reqwest::Client::new();
    let project = java_workshop::new_project();
    let official = java_workshop_classpath::prepare(&client, cache.path(), "26.2", &java25)
        .await
        .unwrap();
    assert_eq!(official.namespace(), "official");
    let sources = vec![SourcePreview { path: "workshop/Example.java".into(), content: "package workshop; import net.fabricmc.api.ModInitializer; import net.minecraft.resources.Identifier; public class Example implements ModInitializer { public void onInitialize() { Identifier id = Identifier.fromNamespaceAndPath(\"example\", \"test\"); } }".into() }];
    let bytes =
        java_workshop::build_with_minecraft(&project, &sources, &javac25, &loader, &official)
            .unwrap();
    let mut jar = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    assert!(jar.by_name("workshop/Example.class").is_ok());
    assert!(jar.by_name("__K0t1kProbe.class").is_err());
    if let Some(output) = std::env::var_os("WORKSHOP_TEST_LANTERN_OUTPUT") {
        use std::io::Write;
        let lantern = java_workshop::create_project("lantern_port", "Lantern Port").unwrap();
        let sources = vec![SourcePreview { path: lantern.sources[0].path.clone(), content: "package workshop.mlantern_5fport; import net.fabricmc.api.ModInitializer; import net.minecraft.resources.Identifier; public class Example implements ModInitializer { public void onInitialize() { System.out.println(Identifier.fromNamespaceAndPath(\"lantern\", \"copper\")); } }".into() }];
        let jar =
            java_workshop::build_with_minecraft(&lantern, &sources, &javac25, &loader, &official)
                .unwrap();
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(output)
            .unwrap()
            .write_all(&jar)
            .unwrap();
    }
    let intermediary = java_workshop_classpath::prepare(&client, cache.path(), "1.21.11", &java25)
        .await
        .unwrap();
    assert_eq!(intermediary.namespace(), "intermediary");
    let sources = vec![SourcePreview { path: "workshop/Example.java".into(), content: "package workshop; import net.fabricmc.api.ModInitializer; import net.minecraft.class_2960; public class Example implements ModInitializer { public void onInitialize() { class_2960 id = class_2960.method_60655(\"example\", \"test\"); } }".into() }];
    assert!(
        java_workshop::build_with_minecraft(&project, &sources, &javac21, &loader, &intermediary)
            .is_ok()
    );
    let invalid = vec![SourcePreview {
        path: "workshop/Example.java".into(),
        content: "package workshop; public class Example { public void onInitialize() {} }".into(),
    }];
    let error =
        java_workshop::build_with_minecraft(&project, &invalid, &javac21, &loader, &intermediary)
            .unwrap_err();
    assert!(error.to_string().contains("error:"), "{error}");
    let spoofed = vec![
        SourcePreview { path: "net/fabricmc/api/ModInitializer.java".into(), content: "package net.fabricmc.api; public interface ModInitializer {}".into() },
        SourcePreview { path: "workshop/Example.java".into(), content: "package workshop; public class Example implements net.fabricmc.api.ModInitializer {}".into() },
    ];
    let error =
        java_workshop::build_with_minecraft(&project, &spoofed, &javac21, &loader, &intermediary)
            .unwrap_err();
    assert!(error.to_string().contains("shadow"), "{error}");
}
