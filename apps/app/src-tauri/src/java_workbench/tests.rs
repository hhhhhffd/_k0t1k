use super::*;
use std::io::{Cursor, Read};

fn file(path: &str, content: &str) -> SourcePreview {
    SourcePreview {
        path: path.into(),
        content: content.into(),
    }
}

#[test]
fn changes_to_code_resources_and_build_files_stay_atomic() {
    let a = file("build.gradle", "plugins { id 'java' }");
    let b = file("src/main/resources/example.mixins.json", "{}");
    let c = file("src/main/resources/assets/example/lang/en_us.json", "{}");
    let original = SourceSet::new(vec![a.clone(), b.clone()]).unwrap();
    assert!(
        apply_to(
            &original,
            std::slice::from_ref(&a),
            std::slice::from_ref(&a.path)
        )
        .is_err()
    );
    assert!(apply_to(&original, &[], &["missing.java".into()]).is_err());
    let staged = apply_to(
        &original,
        std::slice::from_ref(&c),
        std::slice::from_ref(&b.path),
    )
    .unwrap();
    let (writes, removals) = difference(&original, &staged);
    assert_eq!(writes, vec![c]);
    assert_eq!(removals, vec![b.path]);
    assert_eq!(original.previews().len(), 2);
}
#[test]
fn a_cancelled_job_releases_the_draft_without_publishing_work() {
    let store = Mutex::new(Desk::default());
    {
        let job = Job::begin(&store, None, "fixture").unwrap();
        assert!(Job::begin(&store, None, "second").is_err());
        lock(&store).job.as_ref().unwrap().cancel.send_replace(true);
        assert!(job.check().is_err());
    }
    assert!(!lock(&store).has_project());
}
#[test]
fn install_and_import_use_the_same_instance_directory() {
    let temp = tempfile::tempdir().unwrap();
    let game = temp.path().join("test").join("minecraft");
    std::fs::create_dir_all(&game).unwrap();
    assert!(io::checked_game_dir(temp.path(), "test", false).is_err());
    let created = io::checked_game_dir(temp.path(), "test", true).unwrap();
    assert_eq!(created, game.canonicalize().unwrap());
    assert_eq!(
        created,
        io::checked_game_dir(temp.path(), "test", false).unwrap()
    );
    assert!(io::checked_game_dir(temp.path(), "..", true).is_err());
}

#[cfg(unix)]
#[test]
fn workshop_rejects_a_linked_instance_or_mods_directory() {
    let root = tempfile::tempdir().unwrap();
    let game = root.path().join("a/minecraft");
    std::fs::create_dir_all(game.join("saves")).unwrap();
    std::os::unix::fs::symlink(game.join("saves"), game.join("mods")).unwrap();
    std::os::unix::fs::symlink(root.path().join("a"), root.path().join("b")).unwrap();
    for id in ["a", "b"] {
        assert!(io::checked_game_dir(root.path(), id, true).is_err());
    }
}

#[test]
fn exported_source_project_has_the_actual_resource_and_gradle_files() {
    let entries = BTreeMap::from([
        ("build.gradle".into(), b"plugins { id 'java' }".to_vec()),
        (
            "src/main/resources/fixture.mixins.json".into(),
            b"{\"required\":true}".to_vec(),
        ),
    ]);
    let zip = io::zip_project(entries.clone()).unwrap();
    let mut archive = zip::ZipArchive::new(Cursor::new(zip)).unwrap();
    for (name, data) in entries {
        let mut got = Vec::new();
        archive
            .by_name(&name)
            .unwrap()
            .read_to_end(&mut got)
            .unwrap();
        assert_eq!(got, data);
    }
}
#[test]
fn reviewing_a_verified_candidate_promotes_only_its_jar() {
    let p = java::create_project("review_test", "Review test").unwrap();
    let files = SourceSet::new(p.initial_sources("1.20.1").unwrap()).unwrap();
    let mut desk = Desk {
        revision: 3,
        draft: Some(Draft {
            project: Arc::new(p),
            workspace: Arc::new(GradleWorkspace::new().unwrap()),
            environment: None,
            minecraft: "1.20.1".into(),
            file_name: None,
            files,
            libraries: BTreeMap::new(),
            messages: vec![],
            changes: vec![file("src/main/resources/example.mixins.json", "{}")],
            deletes: vec![],
            artifact: None,
            candidate: Some(Arc::new(vec![1, 2, 3])),
            diagnostics: None,
        }),
        ..Desk::default()
    };
    assert!(desk.review(2, true).is_err());
    assert!(!desk.view().unwrap().built);
    let v = desk.review(3, true).unwrap();
    assert!(v.built);
    assert!(v.proposal.is_empty());
    assert_eq!(
        desk.draft.as_ref().unwrap().artifact.as_deref(),
        Some(&vec![1, 2, 3])
    );
}

/// Opt-in on a machine with Docker, public dependency access and an already installed local model.
/// Only this synthetic project is sent to loopback. Never launches the built mod or the game.
#[tokio::test]
#[ignore = "requires local Ollama, Docker, the official Gradle image and Minecraft dependencies"]
async fn local_ollama_writes_and_builds_a_fabric_api_mod() {
    let model = std::env::var("K0T1K_TEST_OLLAMA_MODEL").expect("choose an installed local model");
    assert!(!model.to_ascii_lowercase().contains("cloud"));
    let dest = "http://127.0.0.1:11434/api/chat";
    let game = std::env::var("WORKSHOP_TEST_MINECRAFT").unwrap_or_else(|_| "26.3".into());
    let profile = tempfile::tempdir().unwrap();
    let root = profile.path().to_owned();
    k0t1k_core::ai::write_settings(
        &k0t1k_core::paths::Paths::new(&root),
        &serde_json::json!({"provider":"ollama","model":model,"endpoint":dest}),
    )
    .unwrap();
    let state = AppState::new(crate::datadir::DataLocation {
        root: root.clone(),
        exe_dir: root,
        source: crate::datadir::DataDirSource::Custom,
    })
    .unwrap();
    let store = Mutex::new(Desk::default());
    let draft = {
        let job = Job::begin(&store, None, "fixture").unwrap();
        open_draft(
            &state,
            java::create_project("lantern_events", "Lantern Events").unwrap(),
            game.clone(),
            None,
            false,
            &job,
        )
        .await
        .unwrap()
    };
    let context = draft.context();
    let files = draft.files.clone();
    {
        let mut desk = lock(&store);
        desk.draft = Some(draft);
        desk.changed();
    }
    let (_tx, rx) = watch::channel(false);
    let instruction = "Update the existing Java Fabric initializer in this project. In onInitialize register net.fabricmc.fabric.api.event.lifecycle.v1.ServerLifecycleEvents.SERVER_STARTED and print exactly 'Lantern server ready' inside the callback. Preserve the existing class/package and mod ID. Do not add unrelated files. Return the complete changed Java file for review.";
    let p = workshop_agent::run(
        &state,
        dest,
        &model,
        instruction,
        &context,
        &[],
        &files,
        None,
        rx,
    )
    .await
    .unwrap();
    assert!(!p.changes.is_empty(), "the model did not propose code");
    let revision = {
        let mut desk = lock(&store);
        let d = desk.draft.as_mut().unwrap();
        d.changes = p.changes;
        d.deletes = p.deletes;
        d.note(Role::User, instruction.into());
        d.note(Role::Assistant, p.reply);
        desk.changed().revision
    };
    let checked = verify_candidate(&state, &store, revision, dest, &model, true)
        .await
        .unwrap();
    assert!(
        checked.checked_proposal,
        "Live fixture did not build: {:?}\nProposed Java sources: {:#?}",
        checked.diagnostics,
        checked
            .proposal
            .iter()
            .filter(|f| f.path.ends_with(".java"))
            .collect::<Vec<_>>()
    );
    assert!(
        !checked.built,
        "an unreviewed build must not be available for install"
    );
    let mut desk = lock(&store);
    assert!(desk.review(checked.revision, true).unwrap().built);
    let bytes = desk.draft.as_ref().unwrap().artifact.as_deref().unwrap();
    java::verify_gradle_artifact(bytes, "lantern_events", &game).unwrap();
    let mut jar = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut found = false;
    for i in 0..jar.len() {
        let mut entry = jar.by_index(i).unwrap();
        if !entry.name().unwrap().ends_with(".class") {
            continue;
        }
        let mut code = Vec::new();
        entry.read_to_end(&mut code).unwrap();
        found |= [
            b"ServerLifecycleEvents".as_slice(),
            b"SERVER_STARTED",
            b"Lantern server ready",
        ]
        .iter()
        .all(|s| code.windows(s.len()).any(|w| w == *s));
    }
    assert!(
        found,
        "compiled class must reference the real Fabric event and the requested message"
    );
}
