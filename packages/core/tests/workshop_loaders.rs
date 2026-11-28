//! Whole target contract: the chosen loader controls the Java starter, descriptor, dependency
//! coordinates, sandbox toolchain and the identity of the artifact that may be installed.
use k0t1k_core::content::Loader;
use k0t1k_core::java_workshop as java;
use k0t1k_core::{workshop_runner::GradleWorkspace, workshop_targets};
use std::io::{Cursor, Read};

#[tokio::test]
#[ignore = "requires local Docker and explicitly downloads public Minecraft/loader dependencies for an authored fixture"]
async fn chosen_loader_builds_its_native_starter() {
    let family = std::env::var("WORKSHOP_TEST_LOADER").expect("set WORKSHOP_TEST_LOADER");
    let loader = Loader::from_modrinth_id(&family).expect("known mod loader");
    let game = std::env::var("WORKSHOP_TEST_MINECRAFT").expect("set WORKSHOP_TEST_MINECRAFT");
    let version =
        std::env::var("WORKSHOP_TEST_LOADER_VERSION").expect("set WORKSHOP_TEST_LOADER_VERSION");
    let target = workshop_targets::resolve(
        &k0t1k_core::download::http_client(),
        &game,
        loader,
        Some(&version),
    )
    .await
    .unwrap();
    assert_eq!(target.loader_version, version);
    let project =
        java::create_project_for(loader, "launcher_probe", "Launcher probe", &game, &version)
            .unwrap();
    assert_eq!(project.loader, loader);
    let mut source = java::SourceSet::new(
        project
            .initial_sources_for(&game, loader, &version)
            .unwrap(),
    )
    .unwrap();
    source
        .apply(
            target
                .build_files
                .iter()
                .map(|(path, bytes)| java::SourcePreview {
                    path: path.clone(),
                    content: std::str::from_utf8(bytes).unwrap().into(),
                })
                .collect(),
        )
        .unwrap();
    let source = source.previews();
    let tree = project.workspace_files_for(&source, &game, loader).unwrap();
    let work = GradleWorkspace::new().unwrap();
    let (_keep, cancel) = tokio::sync::watch::channel(false);
    let jars = work
        .build_with_runtime(target.runtime, &tree, true, cancel, |s| println!("{s}"))
        .await
        .unwrap();
    let mut accepted = 0;
    for jar in &jars {
        if project
            .check_gradle_artifact_for(jar, &source, &game, loader, &version)
            .is_ok()
        {
            let restored = java::inspect_jar(jar).unwrap();
            assert_eq!(restored.loader, loader);
            assert_eq!(restored.id, "launcher_probe");
            assert!(restored.supports_loader(loader, &version));
            let mut zip = zip::ZipArchive::new(Cursor::new(jar)).unwrap();
            let mut classes = 0;
            for i in 0..zip.len() {
                let mut entry = zip.by_index(i).unwrap();
                if entry.name().unwrap().ends_with(".class") {
                    let mut magic = [0; 4];
                    entry.read_exact(&mut magic).unwrap();
                    assert_eq!(magic, [0xca, 0xfe, 0xba, 0xbe]);
                    classes += 1;
                }
            }
            assert!(classes > 0);
            for other in [
                Loader::Fabric,
                Loader::Forge,
                Loader::NeoForge,
                Loader::Quilt,
            ] {
                if other != loader {
                    assert!(
                        project
                            .check_gradle_artifact_for(jar, &source, &game, other, &version)
                            .is_err()
                    );
                }
            }
            println!(
                "Verified native {} {version} JAR on Minecraft {game}, {} bytes",
                loader.modrinth_id(),
                jar.len()
            );
            accepted += 1;
        } else if jars.len() == 1 {
            panic!(
                "{}",
                project
                    .check_gradle_artifact_for(jar, &source, &game, loader, &version)
                    .unwrap_err()
            );
        }
    }
    assert_eq!(accepted, 1, "must yield exactly one matching artifact");
}
