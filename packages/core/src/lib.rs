//! Core of the _k0t1k launcher: everything that does not depend on the UI shell.

pub mod ai;
pub mod auth;
pub mod client;
pub mod component;
pub mod content;
pub mod download;
pub mod error;
pub mod fonts;
pub mod i18n;
pub mod install;
pub mod instance;
pub mod java;
pub mod java_workshop;
pub mod launch;
pub mod mclogs;
pub mod overlay;
pub mod meta;
pub mod paths;
pub mod packformat;
pub mod placement;
pub mod plugins;
pub mod profile;
pub mod progress;
pub mod proxy_auth;
pub mod scancache;
pub mod settings;
pub mod update;
pub mod workshop_loom;
pub mod workshop_runner;
pub mod workshop_targets;

pub use error::{Error, Result};
