pub mod app;
pub mod audio;
pub mod autostart;
pub mod chime;
#[cfg(test)]
#[path = "../tests/common/mod.rs"]
mod common;
pub mod config;
pub mod events;
pub mod folder;
pub mod foreground;
pub mod home;
pub mod hotkey;
pub mod install;
pub mod library;
pub mod logging;
#[cfg(feature = "bench")]
pub mod metrics;
mod net;
pub mod overlay;
pub mod profiles;
pub mod replay;
pub mod tray;
pub mod trimmer;
pub mod update;
pub mod win_g;
