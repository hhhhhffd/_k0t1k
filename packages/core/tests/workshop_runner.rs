//! Explicit real integration: only our authored Java/Gradle files enter the local sandbox.
use k0t1k_core::workshop_runner::GradleWorkspace;
use std::{collections::BTreeMap, io::Cursor, time::Duration};
use tokio::sync::watch;

#[tokio::test]
#[ignore = "requires local Docker and the pinned Gradle image; exercises author-approved online and offline modes"]
async fn assemble_cache_diagnostics_cancel_and_cleanup() {
    let root = tempfile::tempdir().unwrap();
    let work = GradleWorkspace::new_in(root.path()).unwrap();
    let settings = b"rootProject.name='lantern-fixture'".to_vec();
    let script = br#"plugins { id 'java' }
java { withSourcesJar() }
def marker = new File(gradle.gradleUserHomeDir, 'caches/workshop-fixture-marker')
if (gradle.startParameter.offline) {
    assert marker.isFile(): 'offline dependency cache missing'
    assert !new File(gradle.gradleUserHomeDir, 'init.d/fixture.gradle').exists(): 'root startup script was retained'
} else {
    marker.parentFile.mkdirs(); marker.text='dependency cache'
    def initScript = new File(gradle.gradleUserHomeDir, 'init.d/fixture.gradle')
    initScript.parentFile.mkdirs(); initScript.text='throw new GradleException("Unexpected startup script")'
}
"#;
    let mut files = BTreeMap::from([
        ("settings.gradle".into(), b"rootProject.name='lantern-fixture'\ninclude 'fabric'".to_vec()),
        ("fabric/build.gradle".into(), script.to_vec()),
        ("fabric/src/main/java/fixture/Lantern.java".into(), b"package fixture; public final class Lantern { public String glow() { return \"copper\"; } }".to_vec()),
    ]);
    let (_live, cancel) = watch::channel(false);
    let check = |mut jars: Vec<Vec<u8>>| {
        assert_eq!(jars.len(), 1, "sources.jar should not be returned");
        let mut jar = zip::ZipArchive::new(Cursor::new(jars.remove(0))).unwrap();
        assert!(jar.by_name("fixture/Lantern.class").is_ok());
    };
    check(
        work.build(&files, true, cancel.clone(), |stage| println!("{stage}"))
            .await
            .unwrap(),
    );
    check(
        work.build(&files, false, cancel.clone(), |stage| println!("{stage}"))
            .await
            .unwrap(),
    );
    files.insert(
        "fabric/src/main/java/fixture/Lantern.java".into(),
        b"package fixture; public class Lantern { Missing nope; }".to_vec(),
    );
    let error = work
        .build(&files, false, cancel, |_| {})
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("Missing"), "{error}");
    let sleeping = BTreeMap::from([
        ("settings.gradle".into(), settings),
        (
            "build.gradle".into(),
            b"tasks.register('assemble') { doLast { Thread.sleep(120000) } }".to_vec(),
        ),
    ]);
    let (stop, cancel) = watch::channel(false);
    let result = work
        .build(&sleeping, false, cancel, |stage| {
            if stage == "Gradle: assemble" {
                let stop = stop.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    stop.send_replace(true);
                });
            }
        })
        .await;
    assert!(result.unwrap_err().to_string().contains("cancel"));
    drop(work);
    assert_eq!(
        root.path().read_dir().unwrap().count(),
        0,
        "cache or workspace leaked"
    );
}
