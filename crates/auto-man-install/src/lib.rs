//! PLAN-006: application install core for `auto install`, the graphical App
//! and the Install FeaturePack.
//!
//! * [`contract`] — the versioned documents (`auto.install/1`).
//! * [`catalog`] — trusted catalog parsing and platform mapping.
//! * [`provider`] — the host-manager seam; [`provider::nix`] and
//!   [`provider::winget`] are the adapters.
//! * [`store`] — persistent tasks, previews and the profile lock.
//! * [`service`] — catalog/inventory/plan/submit/task and the worker.
//!
//! No UI dependency: the Core `auto` binary links this crate.

pub mod catalog;
pub mod contract;
pub mod process;
pub mod provider;
pub mod service;
pub mod store;
pub mod util;

pub use contract::{Code, InstallError, Result, INTERFACE, SCHEMA_VERSION};
