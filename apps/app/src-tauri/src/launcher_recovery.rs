//! Session records for direct Windows JVM launches; recovered processes are monitored only.

use std::io::{self, Read};
use std::os::windows::fs::MetadataExt;
use std::path::Path;

use k0t1k_core::i18n::tr;
use k0t1k_core::launch::observed_process::ProcessIdentity;
use serde::{Deserialize, Serialize};
use tauri::AppHandle;

use crate::events::{self, RunState};
use crate::state::AppState;

const MARKER: &str = ".launcher-process.json";
const MAX_MARKER_SIZE: u64 = 256 * 1024;
const REPARSE_POINT: u32 = 0x400;

#[derive(Serialize, Deserialize)]
struct TrackedGame {
    instance_id: String,
    identity: ProcessIdentity,
}

pub fn write(session_dir: &Path, instance_id: &str, identity: &ProcessIdentity) -> io::Result<()> {
    let temp = session_dir.join(".launcher-process.tmp");
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)?;
    serde_json::to_writer(
        &file,
        &TrackedGame {
            instance_id: instance_id.to_owned(),
            identity: identity.clone(),
        },
    )?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(temp, session_dir.join(MARKER))
}

fn load(path: &Path) -> io::Result<Option<TrackedGame>> {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if !metadata.is_file()
        || metadata.file_attributes() & REPARSE_POINT != 0
        || metadata.len() > MAX_MARKER_SIZE
    {
        return Ok(None);
    }
    let input = std::fs::File::open(path)?.take(MAX_MARKER_SIZE + 1);
    Ok(Some(serde_json::from_reader(input)?))
}

pub fn restore(app: &AppHandle, state: &AppState) {
    let list = match state.instances.list() {
        Ok(list) => list,
        Err(error) => {
            tracing::warn!("cannot scan game sessions after restart: {error}");
            return;
        }
    };
    let mut seen = Vec::new();
    for instance in list.instances {
        let sessions = instance.sessions_dir(&state.paths);
        let Ok(metadata) = std::fs::symlink_metadata(&sessions) else {
            continue;
        };
        if !metadata.is_dir() || metadata.file_attributes() & REPARSE_POINT != 0 {
            continue;
        }
        let entries = match std::fs::read_dir(&sessions) {
            Ok(entries) => entries,
            Err(error) => {
                tracing::warn!("cannot open saved game sessions: {error}");
                continue;
            }
        };
        for entry in entries.filter_map(|entry| match entry {
            Ok(entry) => Some(entry),
            Err(error) => {
                tracing::warn!("cannot read a saved game session: {error}");
                None
            }
        }) {
            if !std::fs::symlink_metadata(entry.path())
                .is_ok_and(|m| m.is_dir() && m.file_attributes() & REPARSE_POINT == 0)
            {
                continue;
            }
            let marker = entry.path().join(MARKER);
            let saved = match load(&marker) {
                Ok(Some(saved))
                    if saved.instance_id == instance.id && !seen.contains(&saved.identity) =>
                {
                    saved
                }
                Ok(_) => continue,
                Err(error) => {
                    tracing::warn!("cannot read a game session record: {error}");
                    continue;
                }
            };
            let process = match saved.identity.observe() {
                Ok(Some(process)) => process,
                Ok(None) => continue,
                Err(error) => {
                    tracing::warn!("could not verify a saved game process: {error}");
                    continue;
                }
            };
            let (session, _) = match state.reserve(&instance.id, &instance.name) {
                Ok(session) => session,
                Err(error) => {
                    tracing::warn!("could not recover a game session: {error}");
                    continue;
                }
            };
            seen.push(saved.identity);
            let number = {
                let mut running = state.running();
                let Some(entry) = running.get_mut(&session) else {
                    continue;
                };
                entry.state = RunState::Running;
                entry.restart_recoverable = true;
                entry.number
            };
            state.record_log(session, "launcher", tr(
                "Game reconnected after launcher restart; earlier logs are unavailable. Close it from its own window.",
                "Игра найдена после перезапуска. Прежние логи недоступны. Закрывайте игру в её окне.",
            ));
            let (app, state, id) = (app.clone(), state.clone(), instance.id.clone());
            tauri::async_runtime::spawn(async move {
                match process.wait().await {
                    Ok(()) => {
                        if let Err(error) = std::fs::remove_file(&marker) {
                            tracing::debug!("cannot remove the completed process record: {error}");
                        }
                    }
                    Err(error) => {
                        tracing::warn!("cannot keep tracking the recovered game: {error}")
                    }
                }
                state.running().remove(&session);
                state.finish_log(session);
                events::instance_state(&app, session, &id, number, RunState::Stopped, None);
                crate::window::on_game_stopped(&app);
            });
        }
    }
}
