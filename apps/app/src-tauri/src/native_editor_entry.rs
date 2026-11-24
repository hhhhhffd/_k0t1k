//! Standalone editor entry point. It is handled before Tauri or the launcher singleton starts.

use std::{ffi::OsString, io::Write};

use k0t1k_core::i18n::{set_language, tr};
use k0t1k_core::instance::InstanceManager;
use k0t1k_core::paths::Paths;
use k0t1k_core::settings::GlobalSettings;

use crate::{
    datadir,
    media::{MediaSource, media_file_in},
    native_editor,
    onboarding::PORTABLE_HERE,
};

const EDIT_SCREENSHOT: &str = "--edit-screenshot";
const EDIT_SHARED_SCREENSHOT: &str = "--edit-shared-screenshot";
const SCREENSHOT_EDITOR_API: &str = "--screenshot-editor-api";
const SHARED_SCREENSHOT_EDITOR_API: &str = "--shared-screenshot-editor-api";

fn uses_stdio(command: &str) -> bool {
    matches!(
        command,
        SCREENSHOT_EDITOR_API | SHARED_SCREENSHOT_EDITOR_API
    )
}

struct EditorRequest<'a> {
    instance_id: Option<&'a str>,
    file_name: &'a str,
    portable_here: bool,
    stdio: bool,
}

fn request(args: &[OsString]) -> Option<Result<EditorRequest<'_>, &'static str>> {
    let command = args.first()?.to_str()?;
    let stdio = uses_stdio(command);
    if !stdio && !matches!(command, EDIT_SCREENSHOT | EDIT_SHARED_SCREENSHOT) {
        return None;
    }
    let mut rest = &args[1..];
    let portable_here = rest.last().is_some_and(|arg| arg == PORTABLE_HERE);
    if portable_here {
        rest = &rest[..rest.len() - 1];
    }
    let fields = match (command, rest) {
        (EDIT_SCREENSHOT | SCREENSHOT_EDITOR_API, [id, name]) => id
            .to_str()
            .zip(name.to_str())
            .map(|(id, name)| (Some(id), name)),
        (EDIT_SHARED_SCREENSHOT | SHARED_SCREENSHOT_EDITOR_API, [name]) => {
            name.to_str().map(|name| (None, name))
        }
        _ => None,
    };
    Some(
        fields
            .map(|(instance_id, file_name)| EditorRequest {
                instance_id,
                file_name,
                portable_here,
                stdio,
            })
            .ok_or("expected an instance ID and screenshot name, or a shared screenshot name"),
    )
}

pub fn run_if_requested() -> bool {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let Some(request) = request(&args) else {
        return false;
    };
    if let Err(error) = request.map_err(str::to_owned).and_then(open) {
        if args
            .first()
            .and_then(|arg| arg.to_str())
            .is_some_and(uses_stdio)
        {
            let response = serde_json::json!({ "ok": false, "error": error });
            if let Err(error) = writeln!(std::io::stdout().lock(), "{response}") {
                eprintln!("cannot return screenshot editor error: {error}");
            }
            return true;
        }
        let caption: Vec<u16> = tr("Screenshot editor", "Редактор скриншотов")
            .encode_utf16()
            .chain([0])
            .collect();
        let text: Vec<u16> = error.encode_utf16().chain([0]).collect();
        use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
        // SAFETY: both strings are NUL-terminated and remain alive during this synchronous call.
        unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                text.as_ptr(),
                caption.as_ptr(),
                MB_OK | MB_ICONERROR,
            );
        }
    }
    true
}

fn open(request: EditorRequest<'_>) -> Result<(), String> {
    let location = datadir::resolve(request.portable_here).map_err(|error| error.to_string())?;
    if location.source == datadir::DataDirSource::Onboarding {
        return Err(tr(
            "Set up the launcher data folder before editing screenshots",
            "Сначала настройте папку данных лаунчера",
        )
        .to_owned());
    }
    let paths = Paths::new(location.root);
    if let Ok(settings) = GlobalSettings::load(&paths) {
        set_language(settings.ui.language);
    }
    let shared = paths.shared_dir().join("screenshots");
    let (source, folder) = if let Some(id) = request.instance_id {
        let game = InstanceManager::new(paths.clone())
            .get(id)
            .map_err(|error| error.to_string())?
            .game_dir(&paths);
        (MediaSource::Screenshots, game.join("screenshots"))
    } else {
        (MediaSource::SharedScreenshots, shared.clone())
    };
    let path = media_file_in(&folder, &shared, source, request.file_name)
        .map_err(|error| error.to_string())?;
    if request.stdio {
        native_editor::serve_stdio(path)
    } else {
        native_editor::run(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(items: &[&str]) -> Vec<OsString> {
        items.iter().copied().map(OsString::from).collect()
    }

    #[test]
    fn editor_mode_does_not_accept_unscoped_or_extra_arguments() {
        assert!(request(&args(&[PORTABLE_HERE])).is_none());
        assert!(
            request(&args(&[EDIT_SCREENSHOT, "D:\\arbitrary.png"]))
                .unwrap()
                .is_err()
        );
        assert!(
            request(&args(&[EDIT_SHARED_SCREENSHOT, "a.png", "extra"]))
                .unwrap()
                .is_err()
        );
        let args = args(&[EDIT_SCREENSHOT, "profile", "screen shot.png", PORTABLE_HERE]);
        let parsed = request(&args).unwrap().unwrap();
        assert_eq!(parsed.instance_id, Some("profile"));
        assert_eq!(parsed.file_name, "screen shot.png");
        assert!(parsed.portable_here);
    }
}
