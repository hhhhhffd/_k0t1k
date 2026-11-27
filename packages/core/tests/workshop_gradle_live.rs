//! End-to-end test of a player-authored mod. Downloads public build dependencies only when the
//! ignored test is explicitly selected. Neither Minecraft nor the mod is executed.
use std::collections::BTreeMap;
use std::io::{Cursor, Read};

use k0t1k_core::{download, java_workshop, workshop_loom, workshop_runner::GradleWorkspace};
use serde_json::{Value, json};
use tokio::sync::watch;
use zip::ZipArchive;

const GAME: &str = "1.20.1";
const MOD: &str = "lantern_ledger";
const INITIALIZER: &str = "src/main/java/example/ledger/Ledger.java";
const MIXIN: &str = "src/main/java/example/ledger/mixin/WorldLoadMixin.java";
const MIXIN_CONFIG: &str = "lantern_ledger.mixins.json";
const LANGUAGE: &str = "assets/lantern_ledger/lang/en_us.json";
const LICENSE: &[u8] = b"SPDX-License-Identifier: CC0-1.0\nLantern Ledger test fixture.\n";

fn fixture(mut files: BTreeMap<String, Vec<u8>>) -> BTreeMap<String, Vec<u8>> {
    files.get_mut("build.gradle").unwrap().extend_from_slice(
        br#"
// The fixture intentionally embeds its CSV dependency, not any game or Fabric API classes.
dependencies {
    implementation 'org.apache.commons:commons-csv:1.10.0'
    include 'org.apache.commons:commons-csv:1.10.0'
}
"#,
    );
    let metadata = json!({
        "schemaVersion": 1, "id": MOD, "version": "1.0.0", "name": "Lantern Ledger",
        "environment": "*", "entrypoints": {"main": ["example.ledger.Ledger"]},
        "mixins": [MIXIN_CONFIG], "license": "CC0-1.0",
        "depends": {"minecraft": GAME, "fabricloader": ">=0.15.0", "fabric-api": "*", "java": ">=17"}
    });
    let config = json!({
        "required": true, "package": "example.ledger.mixin", "compatibilityLevel": "JAVA_17",
        "mixins": ["WorldLoadMixin"], "injectors": {"defaultRequire": 1}
    });
    files.insert(
        "src/main/resources/fabric.mod.json".into(),
        serde_json::to_vec(&metadata).unwrap(),
    );
    files.insert(
        format!("src/main/resources/{MIXIN_CONFIG}"),
        serde_json::to_vec(&config).unwrap(),
    );
    files.insert(
        format!("src/main/resources/{LANGUAGE}"),
        br#"{"message.lantern_ledger.ready":"Ready"}"#.to_vec(),
    );
    files.insert("LICENSE".into(), LICENSE.to_vec());
    files.insert(
        INITIALIZER.into(),
        br#"package example.ledger;
import net.fabricmc.api.ModInitializer;
import net.fabricmc.fabric.api.event.lifecycle.v1.ServerLifecycleEvents;
import net.minecraft.resources.ResourceLocation;
import org.apache.commons.csv.CSVFormat;

public final class Ledger implements ModInitializer {
    @Override public void onInitialize() {
        ResourceLocation ledger = new ResourceLocation("lantern_ledger", "startup");
        ServerLifecycleEvents.SERVER_STARTED.register(server ->
            System.out.println(CSVFormat.DEFAULT.format("ready", ledger.toString())));
    }
}
"#
        .to_vec(),
    );
    files.insert(
        MIXIN.into(),
        br#"package example.ledger.mixin;
import net.minecraft.server.MinecraftServer;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.Inject;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfo;

@Mixin(MinecraftServer.class)
abstract class WorldLoadMixin {
    @Inject(method = "loadLevel", at = @At("HEAD"))
    private void ledger$worldLoad(CallbackInfo info) {
        System.getLogger("lantern_ledger").log(System.Logger.Level.INFO, "Loading the world");
    }
}
"#
        .to_vec(),
    );
    files
}

fn entry(jar: &mut ZipArchive<Cursor<&[u8]>>, path: &str) -> Vec<u8> {
    let mut bytes = Vec::new();
    jar.by_name(path).unwrap().read_to_end(&mut bytes).unwrap();
    bytes
}

fn has(data: &[u8], needle: &[u8]) -> bool {
    data.windows(needle.len()).any(|part| part == needle)
}

#[tokio::test]
#[ignore = "downloads Minecraft, Fabric API, Loom and Commons CSV; runs Gradle in the workshop container"]
async fn builds_and_reopens_real_fabric_api_mixin_mod() {
    let target = workshop_loom::resolve(&download::http_client(), GAME)
        .await
        .unwrap();
    assert!(
        target.remap && target.yarn.is_none(),
        "the fixture is written in Mojang's development names"
    );
    assert!(target.fabric_api.is_some());
    let files = fixture(workshop_loom::scaffold(&target).unwrap());
    let source = tempfile::tempdir().unwrap();
    for (name, bytes) in &files {
        let file = source.path().join(name);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, bytes).unwrap();
    }
    let project = java_workshop::import_gradle_project(source.path()).unwrap();
    let mut snapshot = project
        .workspace_files(&project.initial_sources(GAME).unwrap(), GAME)
        .unwrap();
    assert_eq!(
        snapshot["build.gradle"], files["build.gradle"],
        "the author's dependencies must survive source import"
    );
    let workspace = GradleWorkspace::new().unwrap();
    let (_cancel, token) = watch::channel(false);
    let outputs = workspace
        .build(&snapshot, true, token.clone(), |s| eprintln!("{s}"))
        .await
        .unwrap();
    assert_eq!(
        outputs.len(),
        1,
        "do not offer dev or sources JARs as production artifacts"
    );
    let bytes = &outputs[0];
    java_workshop::verify_gradle_artifact(bytes, MOD, GAME).unwrap();
    let mut jar = ZipArchive::new(Cursor::new(bytes.as_slice())).unwrap();
    let metadata: Value = serde_json::from_slice(&entry(&mut jar, "fabric.mod.json")).unwrap();
    assert_eq!(metadata["id"], MOD);
    assert_eq!(metadata["depends"]["minecraft"], GAME);
    assert_eq!(metadata["entrypoints"]["main"][0], "example.ledger.Ledger");
    assert_eq!(metadata["mixins"][0], MIXIN_CONFIG);
    let config: Value = serde_json::from_slice(&entry(&mut jar, MIXIN_CONFIG)).unwrap();
    assert_eq!(config["mixins"][0], "WorldLoadMixin");
    let init = entry(&mut jar, "example/ledger/Ledger.class");
    assert!(init.starts_with(&[0xca, 0xfe, 0xba, 0xbe]));
    assert!(has(
        &init,
        b"net/fabricmc/fabric/api/event/lifecycle/v1/ServerLifecycleEvents"
    ));
    assert!(has(&init, b"org/apache/commons/csv/CSVFormat"));
    assert!(
        has(&init, b"net/minecraft/class_2960")
            && !has(&init, b"net/minecraft/resources/ResourceLocation"),
        "cannot ship a development-named class"
    );
    let mixin = entry(&mut jar, "example/ledger/mixin/WorldLoadMixin.class");
    assert!(has(
        &mixin,
        b"Lorg/spongepowered/asm/mixin/injection/Inject;"
    ));
    // The 1.20.1 mappings identify MinecraftServer.loadLevel()V as method_3735. Loom can remap
    // the annotation directly or ship the selector in a refmap; a bare development name is wrong.
    let refmap = config["refmap"]
        .as_str()
        .map(|path| entry(&mut jar, path))
        .unwrap_or_default();
    assert!(
        has(&mixin, b"method_3735") || has(&refmap, b"method_3735"),
        "Mixin target was not remapped"
    );
    assert_eq!(entry(&mut jar, "LICENSE"), LICENSE);
    assert_eq!(
        entry(&mut jar, LANGUAGE),
        files[&format!("src/main/resources/{LANGUAGE}")]
    );
    let nested = metadata["jars"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v["file"].as_str())
        .find(|name| name.contains("commons-csv"))
        .expect("declared nested CSV dependency");
    let csv = entry(&mut jar, nested);
    assert!(
        ZipArchive::new(Cursor::new(&csv))
            .unwrap()
            .by_name("org/apache/commons/csv/CSVFormat.class")
            .is_ok()
    );
    assert!(jar.file_names().map(|name| name.unwrap()).all(|path| {
        !path.starts_with("net/minecraft/")
            && !path.starts_with("net/fabricmc/fabric/api/")
            && !path.starts_with("org/apache/commons/csv/")
    }));
    let reopened = java_workshop::inspect_jar(bytes).unwrap();
    let mut restored = reopened.initial_sources(GAME).unwrap();
    assert!(
        reopened.needs_sources(&restored),
        "the built mod is bytecode, not a sources JAR"
    );
    restored.extend(
        project
            .sources
            .iter()
            .filter(|f| f.path.ends_with(".java"))
            .cloned(),
    );
    let recovered = reopened.workspace_files(&restored, GAME).unwrap();
    assert_eq!(
        recovered[&format!("src/main/resources/{MIXIN_CONFIG}")],
        entry(&mut jar, MIXIN_CONFIG)
    );
    assert_eq!(recovered[&format!("src/main/resources/{nested}")], csv);
    assert!(recovered.values().any(|data| data.as_slice() == LICENSE));
    eprintln!(
        "Verified {}-byte remapped JAR for Minecraft {GAME}, Fabric API {}",
        bytes.len(),
        target.fabric_api.unwrap()
    );

    snapshot
        .get_mut(INITIALIZER)
        .unwrap()
        .extend_from_slice(b"\nfinal class IncorrectRevision { MissingForHarnessSmoke value; }\n");
    let err = workspace
        .build(&snapshot, false, token, |s| eprintln!("{s}"))
        .await
        .expect_err("a previous successful artifact must never mask a failed build");
    assert!(
        err.to_string().contains("MissingForHarnessSmoke"),
        "expected the compiler diagnostic from the new revision: {err}"
    );
    assert_eq!(
        std::fs::read(source.path().join(INITIALIZER)).unwrap(),
        files[INITIALIZER]
    );
}
