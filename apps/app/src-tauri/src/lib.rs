mod accounts;
mod ai;
mod ai_catalog;
mod ai_modpack;
mod ai_ollama;
mod ai_openai;
mod clients;
mod chat_sessions;
mod cmdline;
mod content;
mod customization;
mod crash_archive;
mod datadir;
mod discord;
mod error;
mod events;
mod ftb;
mod game;
mod instances;
mod java;
mod java_workbench;
mod launch;
#[cfg(windows)]
mod launcher_recovery;
mod logging;
mod media;
mod migrator_runtime;
#[cfg(windows)]
mod media_windows;
#[cfg(windows)]
mod native_editor;
#[cfg(windows)]
mod native_editor_entry;
mod onboarding;
mod overlay;
mod platform;
mod plugins;
mod screenshots;
mod options;
mod servers;
mod settings;
mod state;
mod transfer;
mod tray;
mod update;
mod versions;
mod window;
mod workshop_agent;
mod worlds;

use tauri::{Manager, RunEvent, WindowEvent};

pub fn run() {
    #[cfg(windows)]
    if native_editor_entry::run_if_requested() { return; }
    // Before anything else: after a restart the previous process must be gone, or the single-instance
    // plugin below would hand control to it.
    let mut report = None;
    let mut portable_here = false;
    match onboarding::StartupArgs::parse(std::env::args_os().skip(1)) {
        Ok(args) => {
            portable_here = args.portable_here;
            report = onboarding::run_startup_tasks(&args);
        }
        Err(error) => tracing::error!("ignoring the command line: {error}"),
    }
    tauri::Builder::default()
        .manage(onboarding::PendingReport::new(report))
        .manage(std::sync::Mutex::new(java_workbench::Desk::default()))
        // Registered first, as the plugin requires. A second launch shows the running launcher; it
        // keeps its state in a named mutex and a hidden window (Windows) or the session bus (Linux).
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| window::open(app)))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .on_window_event(|window, event| {
            if window.label() == window::MAIN && let WindowEvent::DragDrop(tauri::DragDropEvent::Drop { paths, .. }) = event {
                migrator_runtime::grant_dropped_jars(paths);
            }
            if window.label() == window::MAIN
                && let WindowEvent::CloseRequested { api, .. } = event
            {
                api.prevent_close();
                window::request_close(window.app_handle());
            }
        })
        .setup(move |app| {
            let state = datadir::resolve(portable_here).and_then(state::AppState::new).map_err(|error| error.to_string())?;
            // The data directory is final only now; an onboarding root is temporary and removed on exit.
            let onboarding = state.location.source == datadir::DataDirSource::Onboarding;
            if !onboarding {
                logging::init(&state.paths);
                update::remove_leftovers();
                state.instances.remove_leftover_staging();
                k0t1k_core::java::remove_leftover_staging(&state.paths);
            }
            let webview_dir = state.location.webview_dir();
            std::fs::create_dir_all(&webview_dir)?;
            onboarding::sweep_stale_roots(state.paths.root());
            record_created_shortcuts(app.handle(), &state);
            match k0t1k_core::settings::GlobalSettings::load(&state.paths) {
                Ok(settings) => k0t1k_core::i18n::set_language(settings.ui.language),
                Err(error) => tracing::warn!("cannot read the language from the settings: {error}"),
            }
            app.manage(state.clone());
            #[cfg(windows)]
            if !onboarding {
                launcher_recovery::restore(app.handle(), &state);
            }
            window::create(app.handle())?;
            if !onboarding && window::HAS_TRAY {
                tray::create(app.handle())?;
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            migrator_runtime::migrator_pick_jar,
            migrator_runtime::migrator_catalog_request,
            ai_openai::ai_openai_login,
            ai_openai::cancel_ai_openai_login,
            ai_openai::disconnect_ai_openai,
            ai::get_ai_settings,
            ai::save_ai_settings,
            ai::list_ai_models,
            ai_ollama::ai_ollama_cloud_status,
            ai_ollama::ai_ollama_cloud_login,
            ai_ollama::list_ai_ollama_cloud_models,
            ai::ai_test_connection,
            ai::crash_chat::prepare_crash_chat,
            ai::crash_chat::send_crash_chat,
            chat_sessions::chat_session_list,
            chat_sessions::chat_session_create,
            chat_sessions::chat_session_load,
            chat_sessions::chat_session_save,
            chat_sessions::chat_session_remove,
            crash_archive::list_crash_archive,
            crash_archive::get_crash_archive,
            crash_archive::import_existing_crashes,
            ai_catalog::ai_catalog_query,
            ai_modpack::plan_ai_modpack,
            java_workbench::java_workshop_status,
            java_workbench::java_workshop_activate,
            java_workbench::java_workshop_start,
            java_workbench::java_workshop_retarget,
            java_workbench::java_workshop_sources,
            java_workbench::java_workshop_add_library,
            java_workbench::java_workshop_export_project,
            java_workbench::java_workshop_progress,
            java_workbench::java_workshop_cancel,
            java_workbench::java_workshop_verify,
            java_workbench::java_workshop_ask,
            java_workbench::java_workshop_review,
            java_workbench::java_workshop_recover,
            java_workbench::java_workshop_install,
            java_workbench::java_workshop_build,
            java_workbench::java_workshop_export,
            java_workbench::java_workshop_clear,
            instances::list_instances,
            instances::create_instance,
            instances::rename_instance,
            instances::delete_instance,
            instances::copy_instance,
            instances::create_migration_copy,
            instances::set_instance_group,
            instances::update_instance_settings,
            instances::change_instance_versions,
            instances::set_component_disabled,
            instances::get_instances_dir,
            instances::set_instance_icon,
            instances::reset_instance_icon,
            instances::open_instance_folder,
            launch::launch_instance,
            launch::kill_session,
            launch::kill_instance,
            launch::list_run_states,
            launch::get_game_logs,
            launch::dismiss_crash,
            launch::upload_game_log,
            versions::list_minecraft_versions,
            clients::list_client_versions,
            clients::get_client_terms,
            clients::accept_client_terms,
            versions::list_loader_versions,
            java::detect_java,
            java::list_managed_java,
            java::list_managed_java_usage,
            java::delete_managed_java,
            customization::list_icon_library,
            customization::list_cat_packs,
            customization::list_icon_sets,
            customization::list_theme_files,
            settings::get_settings,
            settings::save_settings,
            settings::proxy_auth_status,
            settings::save_proxy_auth,
            settings::clear_proxy_auth,
            settings::get_system_info,
            settings::set_data_dir,
            settings::open_data_dir,
            settings::open_launcher_folder,
            onboarding::get_onboarding,
            onboarding::get_relocation_report,
            onboarding::mark_onboarding,
            onboarding::relocate,
            onboarding::keep_portable_here,
            onboarding::create_shortcuts,
            onboarding::get_uninstall_plan,
            onboarding::uninstall,
            settings::open_shared_folder,
            settings::add_offline_account,
            settings::remove_account,
            accounts::start_microsoft_login,
            accounts::finish_microsoft_login,
            accounts::cancel_microsoft_login,
            accounts::begin_elyby_login,
            accounts::elyby_login,
            accounts::cancel_elyby_login,
            accounts::export_account,
            accounts::import_account,
            settings::select_account,
            content::search_content,
            content::list_content_filters,
            content::get_project,
            content::get_project_versions,
            content::install_version,
            content::install_missing_mod_dependencies,
            content::list_local_resources,
            content::open_content_folder,
            content::open_config_folder,
            content::toggle_resource,
            content::delete_resource,
            content::fix_nested_pack,
            content::compress_pack,
            content::replace_pack_with_zip,
            content::save_compressed_pack,
            content::discard_compressed_pack,
            content::check_updates,
            content::import_modpack_file,
            content::find_prism_instances,
            content::discover_launcher_instances,
            content::import_prism_instance,
            content::install_modpack_version,
            content::import_modpack_url,
            ftb::ftb_search_packs,
            ftb::ftb_pack_versions,
            ftb::install_ftb_pack,
            worlds::list_worlds,
            worlds::rename_world,
            worlds::copy_world,
            worlds::delete_world,
            worlds::backup_world,
            worlds::open_world_folder,
            worlds::import_world,
            worlds::reset_world_icon,
            worlds::list_datapacks,
            worlds::toggle_datapack,
            worlds::delete_datapack,
            worlds::add_datapack,
            worlds::install_datapack,
            media::list_media,
            media::read_media_for_edit,
            #[cfg(windows)]
            native_editor::api::preview_screenshot_edit,
            #[cfg(windows)]
            native_editor::api::load_screenshot_annotations,
            #[cfg(windows)]
            native_editor::api::save_screenshot_annotations,
            #[cfg(windows)]
            native_editor::api::save_screenshot_edit,
            #[cfg(windows)]
            native_editor::api::copy_screenshot_edit,
            media::copy_edited_image,
            media::open_media,
            media::open_media_with,
            media::copy_media_file,
            media::delete_media,
            media::rename_media,
            media::reveal_media,
            media::open_media_folder,
            screenshots::list_screenshots,
            screenshots::open_screenshot,
            screenshots::delete_screenshot,
            screenshots::open_screenshots_folder,
            options::game_options,
            options::set_game_options,
            servers::list_servers,
            servers::add_server,
            servers::update_server,
            servers::remove_server,
            servers::move_server,
            servers::ping_server,
            content::update_modpack,
            transfer::list_export_entries,
            transfer::export_instance,
            transfer::add_local_files_to_instance,
            transfer::scan_blocked_files,
            transfer::get_downloads_dir,
            transfer::save_text_file,
            overlay::clear_overlay_history,
            overlay::set_overlay_theme,
            customization::list_system_fonts,
            transfer::set_update_lock,
            plugins::list_plugins,
            plugins::install_migrator_plugin,
            plugins::set_migrator_plugin_enabled,
            plugins::read_plugin_file,
            plugins::ratscan_status,
            plugins::ratscan_store,
            plugins::ratscan_report,
            plugins::read_resource_file,
            plugins::save_resource_file,
            plugins::resourcepack_compat,
            plugins::mod_compat,
            plugins::mod_compat_files,
            update::check_for_update,
            update::install_update,
            update::note_update_activity,
        ])
        .build(tauri::generate_context!())
        .expect("failed to build the _k0t1k application")
        .run(|app, event| match event {
            // No window left is not a reason to exit: the launcher lives in the tray. Explicit
            // exits (`AppHandle::exit`) carry an exit code and are let through.
            RunEvent::ExitRequested { api, code: None, .. } => api.prevent_exit(),
            RunEvent::Exit => onboarding::remove_own_temporary_root(app),
            _ => {}
        });
}

/// Shortcuts made by the previous process during an install are recorded in the settings of the new
/// data root, which is only known now; a failure to record them is shown with the rest of the report.
fn record_created_shortcuts(app: &tauri::AppHandle, state: &state::AppState) {
    let pending = app.state::<onboarding::PendingReport>();
    if let Some(report) = pending.report().as_mut()
        && let Err(error) = onboarding::record_shortcuts(&state.paths, &report.created_shortcuts)
    {
        report.problems.push(format!("cannot remember the created shortcuts: {error}"));
    }
}
