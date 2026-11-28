//! Premium accounts: Microsoft device code sign-in and ely.by password sign-in.
//!
//! A Microsoft sign-in takes two commands so the UI can show the code at once: `start_microsoft_login`
//! returns it, `finish_microsoft_login` waits until the user has entered it. `cancel_microsoft_login`
//! stops the wait (closing the dialog).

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

#[tauri::command]
pub async fn start_microsoft_login(state: State<'_, AppState>) -> CommandResult<DeviceCodeInfo> {
    let _start = state.microsoft_login_start.lock().await;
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
    let outcome = tokio::select! {
        account = auth::complete_microsoft_login(&state.paths, &state.http, client_id, &device, &on_stage) => account.map_err(AppError::from),
        _ = cancelled.wait_for(|cancelled| *cancelled) => Err(AppError::new(tr("Microsoft sign-in was cancelled", "вход через Microsoft отменён"))),
    };
    // A newer sign-in may have replaced this one; only clear our own.
    let mut pending = state.microsoft_login.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if pending.as_ref().is_some_and(|pending| pending.device.device_code == device.device_code) {
        *pending = None;
    }
    outcome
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
    state.elyby_login.lock().unwrap_or_else(|p| p.into_inner()).reserve()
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
    state.elyby_login.lock().unwrap_or_else(|p| p.into_inner()).finish(attempt_id, || {
        Ok(match response? {
            ElybyLogin::Done(secrets) => ElybyLoginResult { account: Some(auth::save_account(&state.paths, secrets)?), two_factor_required: false },
            ElybyLogin::TwoFactorRequired => ElybyLoginResult { account: None, two_factor_required: true },
        })
    })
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
