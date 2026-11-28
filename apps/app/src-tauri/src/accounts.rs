//! Premium accounts: Microsoft device code sign-in and ely.by password sign-in.
//!
//! A Microsoft sign-in takes two commands so the UI can show the code at once: `start_microsoft_login`
//! returns it, `finish_microsoft_login` waits until the user has entered it. `cancel_microsoft_login`
//! stops the wait only when the user explicitly cancels.

pub(crate) mod elyby_flow;

use k0t1k_core::i18n::tr;
use k0t1k_core::auth::share::{self, ImportOutcome};
use k0t1k_core::auth::{self, ElybyLogin, microsoft};
use k0t1k_core::settings::Account;
use serde::Serialize;
use std::path::PathBuf;
use tauri::{AppHandle, State};
use tokio::sync::watch;

use crate::error::{AppError, CommandResult, blocking};
use crate::events;
use crate::state::{AppState, MSA_CLIENT_ID, MicrosoftLogin};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceCodeInfo {
    user_code: String,
    verification_uri: String,
    expires_in: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ElybyLoginResult {
    account: Option<Account>,
    /// The account has two-factor auth: call again with the code.
    two_factor_required: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountImportResult {
    account: Account,
    /// The account was already signed in and `overwrite` was not set: nothing was imported.
    already_exists: bool,
}

fn client_id() -> CommandResult<&'static str> {
    MSA_CLIENT_ID.filter(|id| !id.is_empty()).ok_or_else(|| AppError::new(auth::no_msa_client_id()))
}

pub(crate) fn check_restart() -> CommandResult<()> {
    if crate::update::quitting() {
        return Err(AppError::new(tr("The launcher is restarting", "Лаунчер перезапускается")));
    }
    Ok(())
}

pub(crate) fn login_in_progress(state: &AppState) -> bool {
    state.microsoft_login_start.try_lock().is_err()
        || state.microsoft_login.lock().unwrap_or_else(|p| p.into_inner()).is_some()
        || state.elyby_login.lock().unwrap_or_else(|p| p.into_inner()).is_active()
        || state.ai.lock().unwrap_or_else(|p| p.into_inner()).openai_login_pending()
}

#[tauri::command]
pub async fn start_microsoft_login(state: State<'_, AppState>) -> CommandResult<DeviceCodeInfo> {
    let _start = state.microsoft_login_start.lock().await;
    check_restart()?;
    if state.microsoft_login.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).is_some() {
        return Err(AppError::new(tr("A Microsoft sign-in is already in progress", "вход через Microsoft уже выполняется")));
    }
    let client_id = client_id()?;
    let device = microsoft::request_device_code(&state.http, client_id).await?;
    let info = DeviceCodeInfo {
        user_code: device.user_code.clone(),
        verification_uri: device.verification_uri.clone(),
        expires_in: device.expires_in,
    };
    let (cancel, _) = watch::channel(false);
    *state.microsoft_login.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(MicrosoftLogin { device, cancel });
    Ok(info)
}

/// Waits for the user to enter the code, then stores the account. Fails when the sign-in is cancelled,
/// declined or expired.
#[tauri::command]
pub async fn finish_microsoft_login(app: AppHandle, state: State<'_, AppState>) -> CommandResult<Account> {
    let client_id = client_id()?;
    let (device, mut cancelled) = {
        let pending = state.microsoft_login.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let pending = pending.as_ref().ok_or_else(|| AppError::new(tr("Microsoft sign-in has not been started", "вход через Microsoft не начат")))?;
        (pending.device.clone(), pending.cancel.subscribe())
    };
    let on_stage = |stage| events::microsoft_login_stage(&app, stage);
    let response = tokio::select! {
        biased;
        _ = cancelled.wait_for(|cancelled| *cancelled) => return Err(microsoft_cancelled()),
        result = auth::authenticate_microsoft(&state.http, client_id, &device, &on_stage) => result,
    };
    let account = finish_current_microsoft(&state.microsoft_login, &device.device_code, || {
        Ok(auth::save_account(&state.paths, response?)?)
    })?;
    on_stage(microsoft::LoginStage::Done);
    Ok(account)
}

fn microsoft_cancelled() -> AppError {
    AppError::new(tr("Microsoft sign-in was cancelled", "Вход через Microsoft отменён"))
}

fn finish_current_microsoft<T>(slot: &std::sync::Mutex<Option<MicrosoftLogin>>, code: &str, commit: impl FnOnce() -> CommandResult<T>) -> CommandResult<T> {
    // Under the same lock as Cancel: a late response cannot save an account or clear a new attempt.
    let mut pending = slot.lock().unwrap_or_else(|p| p.into_inner());
    pending.take_if(|p| p.device.device_code == code).ok_or_else(microsoft_cancelled)?;
    commit()
}

#[tauri::command]
pub fn cancel_microsoft_login(state: State<'_, AppState>) {
    let pending = state.microsoft_login.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).take();
    if let Some(pending) = pending {
        pending.cancel.send_replace(true);
    }
}

#[tauri::command]
pub fn begin_elyby_login(state: State<'_, AppState>) -> CommandResult<u64> {
    let mut flow = state.elyby_login.lock().unwrap_or_else(|p| p.into_inner());
    check_restart()?;
    flow.reserve()
}

#[tauri::command]
pub fn cancel_elyby_login(state: State<'_, AppState>, attempt_id: u64) -> bool {
    state.elyby_login.lock().unwrap_or_else(|p| p.into_inner()).cancel(attempt_id)
}

/// The password and code are forwarded to ely.by, never stored or logged. A request that
/// already reached the provider cannot be recalled, but a cancelled reply cannot be saved.
#[tauri::command]
pub async fn elyby_login(
    state: State<'_, AppState>,
    attempt_id: u64,
    username: String,
    password: String,
    totp: Option<String>,
) -> CommandResult<ElybyLoginResult> {
    let mut stop = state.elyby_login.lock().unwrap_or_else(|p| p.into_inner()).start(attempt_id)?;
    let username = username.trim();
    let totp = totp.as_deref().map(str::trim).filter(|code| !code.is_empty());
    let response = if username.is_empty() || password.is_empty() {
        Err(AppError::new(tr("Enter the ely.by login and password", "введите логин и пароль ely.by")))
    } else {
        tokio::select! {
            biased;
            _ = stop.wait_for(|cancelled| *cancelled) => return Err(elyby_flow::cancelled()),
            result = auth::elyby::authenticate(&state.http, username, &password, totp) => result.map_err(AppError::from),
        }
    };
    let mut flow = state.elyby_login.lock().unwrap_or_else(|p| p.into_inner());
    match response {
        Ok(ElybyLogin::TwoFactorRequired) => {
            flow.wait_for_code(attempt_id)?;
            Ok(ElybyLoginResult { account: None, two_factor_required: true })
        }
        Ok(ElybyLogin::Done(secrets)) => flow.finish(attempt_id, || {
            Ok(ElybyLoginResult { account: Some(auth::save_account(&state.paths, secrets)?), two_factor_required: false })
        }),
        Err(error) => flow.finish(attempt_id, || Err(error)),
    }
}

#[cfg(test)]
mod login_tests {
    use super::*;

    #[test]
    fn background_restart_waits_and_a_stale_microsoft_reply_cannot_save() {
        let dir = tempfile::tempdir().unwrap();
        let state = AppState::new(crate::datadir::DataLocation {
            root: dir.path().into(), exe_dir: dir.path().into(), source: crate::datadir::DataDirSource::Custom,
        }).unwrap();
        assert!(!login_in_progress(&state));
        let start = state.microsoft_login_start.try_lock().unwrap();
        assert!(login_in_progress(&state));
        drop(start);
        let attempt = |id: &str| MicrosoftLogin {
            device: microsoft::DeviceCode { user_code: String::new(), device_code: id.into(), verification_uri: String::new(), expires_in: 5, interval: 1 },
            cancel: watch::channel(false).0,
        };
        *state.microsoft_login.lock().unwrap() = Some(attempt("new"));
        assert!(login_in_progress(&state));
        assert!(finish_current_microsoft(&state.microsoft_login, "old", || -> CommandResult<()> { panic!("stale save") }).is_err());
        finish_current_microsoft(&state.microsoft_login, "new", || Ok(())).unwrap();
        assert!(!login_in_progress(&state));
        assert!(finish_current_microsoft(&state.microsoft_login, "new", || -> CommandResult<()> { panic!("duplicate save") }).is_err());

        let id = state.elyby_login.lock().unwrap().reserve().unwrap();
        assert!(login_in_progress(&state));
        assert!(state.elyby_login.lock().unwrap().cancel(id));
        let (tx, rx) = watch::channel(false);
        state.ai.lock().unwrap().openai_cancel = Some(tx);
        assert!(login_in_progress(&state));
        assert!(state.ai.lock().unwrap().require_no_login().is_err());
        assert!(!*rx.borrow()); // Checking or saving settings must not cancel a browser login.
        state.ai.lock().unwrap().cancel_openai_login();
        assert!(*rx.borrow());
        assert!(!login_in_progress(&state));
    }
}

/// Writes the tokens of one account to a password-encrypted file; they never reach the UI.
#[tauri::command]
pub async fn export_account(state: State<'_, AppState>, account_id: String, password: String, path: PathBuf) -> CommandResult<()> {
    let paths = state.paths.clone();
    blocking(move || share::export_account(&paths, &account_id, &password, &path)).await
}

/// Imports an account from a file made by `export_account`. When the account is already signed in the answer says
/// so and nothing changes, until the call is repeated with `overwrite`.
#[tauri::command]
pub async fn import_account(state: State<'_, AppState>, password: String, path: PathBuf, overwrite: bool) -> CommandResult<AccountImportResult> {
    let paths = state.paths.clone();
    Ok(match blocking(move || share::import_account(&paths, &password, &path, overwrite)).await? {
        ImportOutcome::Imported(account) => AccountImportResult { account, already_exists: false },
        ImportOutcome::AlreadyExists(account) => AccountImportResult { account, already_exists: true },
    })
}
