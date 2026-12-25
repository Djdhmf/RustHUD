#![windows_subsystem = "windows"]

use rusthud::{
    app::{App, Instance},
    config::{self, ConfigStore, LoadState},
    logging, profiles,
};

fn main() {
    let _log_guard = logging::init();
    let _instance = match Instance::acquire() {
        Ok(Some(instance)) => instance,
        Ok(None) => return,
        Err(error) => {
            tracing::error!(%error, "could not reach the running copy");
            return;
        }
    };
    let report = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        tracing::error!(%info, "crashed");
        profiles::restore_now();
        report(info);
    }));
    let mut store = ConfigStore::load(config::default_path());
    tracing::info!(version = env!("CARGO_PKG_VERSION"), "starting");
    match &store.state {
        LoadState::Loaded => {}
        LoadState::Missing => {
            if let Err(error) = store.save() {
                tracing::warn!(%error, "could not create the config file");
            }
        }
        LoadState::Malformed(reason) => {
            tracing::warn!(reason, "config file has an error, using defaults");
        }
    }
    let open_on_start = !std::env::args().any(|arg| arg == "--hidden");
    if let Err(error) = App::run(store, open_on_start) {
        tracing::error!(%error, "stopped by an error");
    }
}
