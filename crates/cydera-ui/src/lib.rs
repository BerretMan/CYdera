//! Interface partagée Desktop / Android. Les modules métier sont ré-exportés
//! pour que `crate::model`, `crate::config`… restent valides ici.
pub use cydera_core::{cache, celcat, config, grades, mail, mail_cache, model, moodle, moodle_match, resto, stats, study};

pub mod app;
#[cfg(target_os = "linux")]
pub mod barre;
pub mod clipboard;
pub mod files;
pub mod insets;
pub mod notify;
pub mod opener;
pub mod p2p;
pub mod sysprefs;
pub mod ui;
pub mod update;
pub mod widget;
