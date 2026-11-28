use super::*;
use std::io::{Cursor, Read};

fn session(root: &std::path::Path) -> String {
    crate::chat_sessions::create_workshop_fixture(root).unwrap()
}

fn file(path: &str, content: &str) -> SourcePreview {
    SourcePreview {
        path: path.into(),
        content: content.into(),
    }
}

#[test]
fn checkpoints_isolate_sessions_and_restore_pending_edits_offline() {
    let root = tempfile::tempdir().unwrap();
    let a = session(root.path());
    let b = session(root.path());
    let dir_a = crate::chat_sessions::workshop_dir(root.path(), &a).unwrap();
    let dir_b = crate::chat_sessions::workshop_dir(root.path(), &b).unwrap();
    let kit = target::tests::kit(Loader::Fabric, "1.20.1", "0.20.1");
    let mut first = open_draft(
        java::create_project("first", "First").unwrap(),
        kit.clone(),
        None,
        false,
    )
    .unwrap();
    for i in 0..40 {
        first.note(Role::User, format!("message {i}"));
    }
    first
        .changes
        .push(file("src/main/resources/example.mixins.json", "pending"));
    first.candidate = Some(Arc::new(vec![1, 2]));
    first.artifact = Some(Arc::new(vec![3, 4]));
    let library = io::zip_project(BTreeMap::from([(
        "data.bin".to_string(),
        vec![0, 255, 128],
    )]))
    .unwrap();
    first
        .libraries
        .insert("libs/example.jar".into(), Arc::new(library.clone()));
    checkpoint::save(&dir_a, &first).unwrap();
    let second = open_draft(
        java::create_project("second", "Second").unwrap(),
        kit,
        None,
        false,
    )
    .unwrap();
    checkpoint::save(&dir_b, &second).unwrap();
    let mut desk = Desk::default();
    let view = activate(&mut desk, root.path(), Some(a.clone()))
        .unwrap()
        .unwrap();
    assert_eq!(view.name, "First");
    assert_eq!(view.messages.len(), 40);
    assert!(!view.built && !view.checked_proposal);
    assert_eq!(view.proposal.len(), 1);
    assert_eq!(desk.draft.as_ref().unwrap().history().len(), 32);
    assert_eq!(
        desk.draft.as_ref().unwrap().libraries["libs/example.jar"].as_ref(),
        &library
    );
    let revision = view.revision;
    assert_eq!(
        activate(&mut desk, root.path(), Some(a.clone()))
            .unwrap()
            .unwrap()
            .revision,
        revision
    );
    assert_eq!(
        activate(&mut desk, root.path(), Some(b.clone()))
            .unwrap()
            .unwrap()
            .name,
        "Second"
    );
    assert!(desk.check(Some(revision)).is_err());
    let mut restarted = Desk::default();
    assert_eq!(
        activate(&mut restarted, root.path(), Some(a))
            .unwrap()
            .unwrap()
            .name,
        "First"
    );
    assert_eq!(
        activate(&mut restarted, root.path(), Some(b))
            .unwrap()
            .unwrap()
            .name,
        "Second"
    );
}

#[test]
fn checkpoint_busy_wrong_session_and_corruption_are_rejected() {
    let root = tempfile::tempdir().unwrap();
    let a = session(root.path());
    let b = session(root.path());
    let store = Mutex::new(Desk::default());
    activate(&mut lock(&store), root.path(), Some(a.clone())).unwrap();
    assert!(Job::begin_for_session(&store, None, "fixture", Some(&b)).is_err());
    let job = Job::begin_for_session(&store, None, "fixture", Some(&a)).unwrap();
    assert!(activate(&mut lock(&store), root.path(), Some(b.clone())).is_err());
    drop(job);
    let dir = crate::chat_sessions::workshop_dir(root.path(), &b).unwrap();
    std::fs::write(dir.join("workshop.zip"), b"bad checkpoint").unwrap();
    assert!(activate(&mut lock(&store), root.path(), Some(b)).is_err());
    assert!(lock(&store).uses_session(&a));
    assert_eq!(
        std::fs::read(dir.join("workshop.zip")).unwrap(),
        b"bad checkpoint"
    );
}

#[test]
fn failed_save_keeps_live_draft_and_prevents_switch_until_retry() {
    let root = tempfile::tempdir().unwrap();
    let a = session(root.path());
    let b = session(root.path());
    let dir = crate::chat_sessions::workshop_dir(root.path(), &a).unwrap();
    let moved = root.path().join("temporarily-moved");
    let draft = open_draft(
        java::create_project("first", "First").unwrap(),
        target::tests::kit(Loader::Fabric, "1.20.1", "0.20.1"),
        None,
        false,
    )
    .unwrap();
    checkpoint::save(&dir, &draft).unwrap();
    let previous = std::fs::read(dir.join("workshop.zip")).unwrap();
    let mut desk = Desk::default();
    activate(&mut desk, root.path(), Some(a.clone())).unwrap();
    desk.draft
        .as_mut()
        .unwrap()
        .note(Role::User, "unsaved".into());
    std::fs::rename(&dir, &moved).unwrap();
    assert!(desk.changed().is_err());
    assert_eq!(std::fs::read(moved.join("workshop.zip")).unwrap(), previous);
    assert!(!dir.exists());
    assert!(activate(&mut desk, root.path(), Some(b)).is_err());
    assert_eq!(desk.draft.as_ref().unwrap().messages.len(), 1);
    std::fs::rename(&moved, &dir).unwrap();
    activate(&mut desk, root.path(), Some(a)).unwrap();
    assert!(!desk.dirty);
    assert_eq!(checkpoint::load(&dir).unwrap().unwrap().messages.len(), 1);
}

#[test]
fn checkpoint_rejects_system_messages_and_reuses_project_snapshot() {
    use std::io::Write;
    let root = tempfile::tempdir().unwrap();
    let id = session(root.path());
    let dir = crate::chat_sessions::workshop_dir(root.path(), &id).unwrap();
    let mut draft = open_draft(
        java::create_project("first", "First").unwrap(),
        target::tests::kit(Loader::Fabric, "1.20.1", "0.20.1"),
        None,
        false,
    )
    .unwrap();
    draft.note(Role::User, "hello".into());
    checkpoint::save(&dir, &draft).unwrap();
    let cached = draft.project_checkpoint.get().unwrap().as_ptr();
    checkpoint::save(&dir, &draft).unwrap();
    assert_eq!(draft.project_checkpoint.get().unwrap().as_ptr(), cached);
    let original = std::fs::read(dir.join("workshop.zip")).unwrap();
    draft.note(Role::System, "injected".into());
    assert!(checkpoint::save(&dir, &draft).is_err());
    assert_eq!(std::fs::read(dir.join("workshop.zip")).unwrap(), original);
    let restored = checkpoint::load(&dir).unwrap().unwrap();
    assert_eq!(
        restored.project_checkpoint.get(),
        draft.project_checkpoint.get()
    );

    let mut source = zip::ZipArchive::new(Cursor::new(original)).unwrap();
    let mut output = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for i in 0..source.len() {
        let mut entry = source.by_index(i).unwrap();
        let name = entry.name().unwrap().to_string();
        let mut data = Vec::new();
        entry.read_to_end(&mut data).unwrap();
        if name == "metadata.json" {
            let mut meta: serde_json::Value = serde_json::from_slice(&data).unwrap();
            meta["messages"][0]["role"] = "system".into();
            data = serde_json::to_vec(&meta).unwrap();
        }
        output
            .start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        output.write_all(&data).unwrap();
    }
    std::fs::write(
        dir.join("workshop.zip"),
        output.finish().unwrap().into_inner(),
    )
    .unwrap();
    assert!(checkpoint::load(&dir).is_err());
}

#[test]
fn transcript_keeps_all_messages_but_model_history_is_bounded() {
    let project = java::create_project("history_test", "History test").unwrap();
    let kit = target::tests::kit(Loader::Fabric, "1.20.1", "0.20.1");
    let mut draft = open_draft(project, kit, None, false).unwrap();
    for i in 0..40 {
        draft.note(Role::User, i.to_string());
    }
    assert_eq!(draft.messages.len(), 40);
    let history = draft.history();
    assert_eq!(history.len(), HISTORY_MESSAGES);
    assert_eq!(history[0].content, "8");
    assert_eq!(history[31].content, "39");
    assert!(
        draft
            .ensure_transcript_capacity(MAX_TRANSCRIPT_MESSAGES - 40)
            .is_ok()
    );
    assert!(
        draft
            .ensure_transcript_capacity(MAX_TRANSCRIPT_MESSAGES - 39)
            .is_err()
    );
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
    let root = tempfile::tempdir().unwrap();
    let id = session(root.path());
    let p = java::create_project("review_test", "Review test").unwrap();
    let files = SourceSet::new(p.initial_sources("1.20.1").unwrap()).unwrap();
    let mut desk = Desk {
        revision: 3,
        session: Some((root.path().to_owned(), id)),
        draft: Some(Draft {
            project: Arc::new(p),
            project_checkpoint: OnceLock::new(),
            workspace: Arc::new(GradleWorkspace::new().unwrap()),
            target: Arc::new(target::tests::kit(Loader::Fabric, "1.20.1", "0.20.1")),
            managed_scaffold: true,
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

#[tokio::test]
async fn only_a_matching_stopped_instance_receives_the_reviewed_jar() {
    use k0t1k_core::{component::ComponentSpec, instance::NewInstance};
    let dir = tempfile::tempdir().unwrap();
    let state = AppState::new(crate::datadir::DataLocation {
        root: dir.path().into(),
        exe_dir: dir.path().into(),
        source: crate::datadir::DataDirSource::Custom,
    })
    .unwrap();
    let mc = "1.20.6";
    let lv = "0.26.3";
    let spec = |uid: &str, v: &str| ComponentSpec {
        uid: uid.into(),
        version: v.into(),
        disabled: false,
        dependency_only: false,
    };
    let instance = state
        .instances
        .create(NewInstance {
            name: "Synthetic installation".into(),
            icon: None,
            group: None,
            managed_pack: None,
            components: vec![
                spec(MINECRAFT_UID, mc),
                spec(crate::versions::meta_loader(Loader::Quilt).uid(), lv),
            ],
        })
        .unwrap();
    let mods = state
        .paths
        .instances_dir()
        .join(&instance.id)
        .join("minecraft/mods");
    let descriptor = serde_json::json!({"schema_version":1,"quilt_loader":{"group":"workshop","id":"fixture_assets","version":"1.0","metadata":{"name":"Fixture"},"depends":[{"id":"minecraft","versions":mc},{"id":"quilt_loader","versions":lv}]}});
    let bytes = io::zip_project(BTreeMap::from([
        (
            "quilt.mod.json".into(),
            serde_json::to_vec(&descriptor).unwrap(),
        ),
        (
            "assets/fixture_assets/lang/en_us.json".into(),
            b"{}".to_vec(),
        ),
    ]))
    .unwrap();
    let imported = java::inspect_jar(&bytes).unwrap();
    let mut draft = open_draft(
        imported,
        target::tests::kit(Loader::Quilt, mc, lv),
        Some("fixture.jar".into()),
        false,
    )
    .unwrap();
    draft
        .project
        .check_gradle_artifact_for(&bytes, &draft.files.previews(), mc, Loader::Quilt, lv)
        .unwrap();
    draft.artifact = Some(Arc::new(bytes.clone()));
    let store = Mutex::new(Desk {
        revision: 1,
        draft: Some(draft),
        ..Desk::default()
    });
    for (game, family, version) in [
        ("1.20.1", Loader::Quilt, lv),
        (mc, Loader::Fabric, lv),
        (mc, Loader::Quilt, "0.26.2"),
    ] {
        state
            .instances
            .update(&instance.id, |i| {
                i.components = vec![
                    spec(MINECRAFT_UID, game),
                    spec(crate::versions::meta_loader(family).uid(), version),
                ]
            })
            .unwrap();
        assert!(
            install_reviewed(&state, &store, 1, &instance.id)
                .await
                .is_err()
        );
        assert!(!mods.join("fixture_assets-quilt-1.20.6.jar").exists());
    }
    state
        .instances
        .update(&instance.id, |i| i.components = instance.components.clone())
        .unwrap();
    let (session, _cancel) = state.reserve(&instance.id, &instance.name).unwrap();
    assert!(
        install_reviewed(&state, &store, 1, &instance.id)
            .await
            .is_err()
    );
    state.running().remove(&session);
    let name = install_reviewed(&state, &store, 1, &instance.id)
        .await
        .unwrap();
    assert_eq!(std::fs::read(mods.join(name)).unwrap(), bytes);
    assert!(
        install_reviewed(&state, &store, 1, &instance.id)
            .await
            .is_err()
    );
}

/// Opt-in on a machine with Docker, public dependency access and an already installed local model.
/// Only this synthetic project is sent to loopback. Never launches the built mod or the game.
#[tokio::test]
#[ignore = "requires local Ollama, Docker, the official Gradle image and Minecraft dependencies"]
async fn local_ollama_builds_for_the_selected_loader() {
    let model = std::env::var("K0T1K_TEST_OLLAMA_MODEL").expect("choose an installed local model");
    assert!(!model.to_ascii_lowercase().contains("cloud"));
    let dest = "http://127.0.0.1:11434/api/chat";
    let game = std::env::var("WORKSHOP_TEST_MINECRAFT").unwrap_or_else(|_| "26.3".into());
    let profile = tempfile::tempdir().unwrap();
    let root = profile.path().to_owned();
    let session_id = session(&root);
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
    let family = std::env::var("WORKSHOP_TEST_LOADER").unwrap_or_else(|_| "fabric".into());
    let loader = Loader::from_modrinth_id(&family).expect("valid mod loader");
    let version = std::env::var("WORKSHOP_TEST_LOADER_VERSION").ok();
    let selected = workshop_targets::resolve(&state.http, &game, loader, version.as_deref())
        .await
        .unwrap();
    let project = java::create_project_for(
        loader,
        "lantern_events",
        "Lantern Events",
        &game,
        &selected.loader_version,
    )
    .unwrap();
    let draft = open_draft(project, selected, None, false).unwrap();
    let context = draft.context();
    let files = draft.files.clone();
    {
        let mut desk = lock(&store);
        desk.session = Some((profile.path().to_owned(), session_id));
        desk.draft = Some(draft);
        desk.changed().unwrap();
    }
    let (_tx, rx) = watch::channel(false);
    let (instruction, symbols): (&str, [&[u8]; 3]) = match loader {
        Loader::Fabric => (
            "In the existing Fabric initializer register net.fabricmc.fabric.api.event.lifecycle.v1.ServerLifecycleEvents.SERVER_STARTED. Print exactly 'Lantern server ready' inside the callback. Preserve the original entrypoint, class, package and mod ID.",
            [
                b"ServerLifecycleEvents",
                b"SERVER_STARTED",
                b"Lantern server ready",
            ],
        ),
        Loader::Forge => (
            "In the existing Forge @Mod class constructor, check net.minecraftforge.fml.ModList.get().isLoaded(\"minecraft\"). If true, print exactly 'Lantern mod ready'. Preserve this Forge mod's annotation, class, package and ID; don't add unrelated files.",
            [
                b"net/minecraftforge/fml/ModList",
                b"isLoaded",
                b"Lantern mod ready",
            ],
        ),
        Loader::NeoForge => (
            "In the existing NeoForge @Mod class constructor, check net.neoforged.fml.ModList.get().isLoaded(\"minecraft\"). If true, print exactly 'Lantern mod ready'. Preserve this NeoForge mod's annotation, class, package and ID; don't add unrelated files.",
            [
                b"net/neoforged/fml/ModList",
                b"isLoaded",
                b"Lantern mod ready",
            ],
        ),
        Loader::Quilt => (
            "In the existing native Quilt entrypoint, use org.quiltmc.loader.api.QuiltLoader.isModLoaded(\"minecraft\"). If true, print exactly 'Lantern mod ready'. Keep the original entrypoint interface and existing class/package and ID.",
            [
                b"org/quiltmc/loader/api/QuiltLoader",
                b"isModLoaded",
                b"Lantern mod ready",
            ],
        ),
    };
    let p = workshop_agent::run(
        &state,
        dest,
        &model,
        instruction,
        &context,
        &[],
        &files,
        None,
        None,
        rx,
    )
    .await
    .unwrap();
    assert!(
        !p.changes.is_empty(),
        "The model proposed no edits to this synthetic {family} fixture: {}",
        p.reply
    );
    let revision = {
        let mut desk = lock(&store);
        let d = desk.draft.as_mut().unwrap();
        d.changes = p.changes;
        d.deletes = p.deletes;
        d.note(Role::User, instruction.into());
        d.note(Role::Assistant, p.reply);
        desk.changed().unwrap().revision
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
    let imported = java::inspect_jar(bytes).unwrap();
    assert_eq!(imported.id, "lantern_events");
    assert_eq!(imported.loader, loader);
    let mut jar = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut found = false;
    for i in 0..jar.len() {
        let mut entry = jar.by_index(i).unwrap();
        if !entry.name().unwrap().ends_with(".class") {
            continue;
        }
        let mut code = Vec::new();
        entry.read_to_end(&mut code).unwrap();
        found |= symbols
            .iter()
            .all(|s| code.windows(s.len()).any(|w| w == *s));
    }
    assert!(
        found,
        "compiled class must call the requested loader API and include the specified message"
    );
}
