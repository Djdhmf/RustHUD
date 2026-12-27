#![windows_subsystem = "windows"]

use rusthud::{
    app::{self, App, Instance, Restart, Start},
    autostart,
    config::{self, ConfigStore, LoadState},
    install::Places,
    logging, profiles, update,
};
use std::{path::Path, process::Command};
use windows::{
    Win32::{
        System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx},
        UI::WindowsAndMessaging::*,
    },
    core::{PCWSTR, w},
};

fn main() {
    let _log_guard = logging::init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |name: &str| args.iter().any(|arg| arg == name);
    if has("--uninstall") {
        return uninstall();
    }
    let replaced = args.iter().position(|arg| arg == "--replace");
    let replaced = replaced.and_then(|at| args.get(at + 1)?.parse().ok());
    let instance = match Instance::acquire(replaced) {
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
    let start = Start { hidden: has("--hidden"), updated: has("--updated") };
    match App::run(store, start) {
        Ok(Some(next)) => {
            drop(instance);
            restart(&next);
        }
        Ok(None) => {}
        Err(error) => tracing::error!(%error, "stopped by an error"),
    }
}

/// Starts what comes after this copy. A new version that does not start makes room for the old one.
fn restart(Restart { exe, args }: &Restart) {
    let own = std::process::id().to_string();
    let start =
        |exe: &Path, args: &[&str]| Command::new(exe).args(args).args(["--replace", &own]).spawn();
    if let Err(error) = start(exe, args) {
        tracing::error!(%error, exe = %exe.display(), "could not start");
        let back = update::undo(exe).and_then(|()| start(exe, &["--hidden"]));
        if let Err(error) = back {
            tracing::error!(%error, "could not go back to the version before");
        }
    }
}

fn uninstall() {
    let say = |text: PCWSTR, style| unsafe { MessageBoxW(None, text, w!("RustHUD"), style) };
    let question = w!("Remove RustHUD from this PC?\n\nYour clips and settings stay.");
    if say(question, MB_YESNO | MB_ICONQUESTION) != IDYES {
        return;
    }
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    app::quit_running();
    let removed = Places::real().map_err(std::io::Error::from).and_then(|places| {
        autostart::set(false)?;
        places.uninstall()
    });
    match removed {
        Ok(()) => say(w!("RustHUD was removed."), MB_OK | MB_ICONINFORMATION),
        Err(error) => {
            tracing::error!(%error, "not everything was removed");
            say(w!("Windows did not let everything be removed."), MB_OK | MB_ICONWARNING)
        }
    };
}
