//! PLAN-006 T-02: the versioned cross-platform install contract.
//!
//! One core serves `auto install`, the graphical App and the Install
//! FeaturePack. Every document carries `schema_version`; every write is
//! `plan` -> `submit(plan-id, idempotency-key)` -> `task(job-id)`.
//!
//! Product state is opaque to clients (`state_token`). A provider interprets
//! its own evidence (Nix generations, WinGet install records) and only hands
//! the core a token that changes whenever the managed state changes.

use serde::{Deserialize, Serialize};

/// Interface identity every response carries.
pub const INTERFACE: &str = "auto.install/1";
/// Wire schema version of every document produced by this crate.
pub const SCHEMA_VERSION: u32 = 1;
/// Accepted identity of a trusted catalog document.
pub const CATALOG_SCHEMA: &str = "auto-install-catalog/1";
/// Single-source Aunix distro catalog document projected read-only into `Catalog`.
pub const AUTONIX_CATALOG_SCHEMA: &str = "autonix.software-catalog/v1";
/// Identity of the persistent task store document.
pub const TASKS_SCHEMA: &str = "auto-install-tasks/1";

/// Default lifetime of a preview before it must be produced again.
pub const PLAN_TTL_MS: u64 = 10 * 60 * 1000;

/// The interface identity every document carries. Serializes as the
/// `auto.install/1` string; a document naming another interface is invalid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Interface;

impl Interface {
    pub fn name(&self) -> &'static str {
        INTERFACE
    }
}

impl serde::Serialize for Interface {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(INTERFACE)
    }
}

impl<'de> serde::Deserialize<'de> for Interface {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let name = String::deserialize(deserializer)?;
        if name == INTERFACE {
            Ok(Interface)
        } else {
            Err(serde::de::Error::custom(format!("interface `{name}` is not `{INTERFACE}`")))
        }
    }
}

/// A catalog item (stable, platform-independent product ID).
pub type ItemId = String;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemKind {
    Application,
    Environment,
    SystemComponent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Op {
    Install,
    Update,
    Uninstall,
}

impl Op {
    pub fn as_str(self) -> &'static str {
        match self {
            Op::Install => "install",
            Op::Update => "update",
            Op::Uninstall => "uninstall",
        }
    }
}

/// Who owns the write target. User scope never elevates.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    #[default]
    User,
    System,
}

impl Scope {
    pub fn as_str(self) -> &'static str {
        match self {
            Scope::User => "user",
            Scope::System => "system",
        }
    }
}

/// Task lifecycle. `Reconciling` is entered after the provider call: success is
/// declared only from the read-back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskState {
    Queued,
    Preparing,
    Running,
    Reconciling,
    Succeeded,
    Failed,
    Interrupted,
}

impl TaskState {
    pub fn is_active(self) -> bool {
        matches!(
            self,
            TaskState::Queued | TaskState::Preparing | TaskState::Running | TaskState::Reconciling
        )
    }

    pub fn is_in_flight(self) -> bool {
        matches!(
            self,
            TaskState::Preparing | TaskState::Running | TaskState::Reconciling
        )
    }
}

/// Stable machine-readable failure codes. `code` is the contract; `message`
/// is for humans.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Code {
    /// The request itself is malformed (an unknown op or scope, a bad
    /// argument). Nothing was read or written.
    InvalidArgument,
    /// The catalog id is not present in the trusted catalog.
    UnknownId,
    /// A document does not carry the expected schema identity or shape.
    InvalidSchema,
    /// The requested scope is not the scope the mapping declares.
    UnsupportedScope,
    /// The mapping exists but the provider cannot run here.
    ProviderUnavailable,
    /// The catalog mapping names a provider this build does not serve.
    ProviderMismatch,
    /// The catalog declares no mapping for this target platform.
    PlatformUnsupported,
    /// The requested op is not a supported action of the mapping.
    UnsupportedAction,
    /// A write was requested against software this core does not manage.
    NotManaged,
    /// Observed state differs from the state a plan was produced against.
    StateChanged,
    /// The plan outlived `PLAN_TTL_MS`.
    PlanExpired,
    /// No plan with that id exists (or it was already consumed).
    PlanUnknown,
    /// An idempotency key was reused for a different operation.
    IdempotencyConflict,
    /// Another process holds the profile write lock.
    ProfileBusy,
    /// The provider could not read actual state. Never treated as empty.
    ReadFailed,
    /// Persistent records are damaged and cannot be reconciled.
    CorruptState,
    /// The provider itself failed (carries its exit result).
    ProviderFailed,
    /// A task was interrupted and the desired state is not observed.
    Interrupted,
    /// The task id is unknown.
    TaskUnknown,
}

impl std::fmt::Display for Code {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = serde_json::to_value(self)
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_default();
        f.write_str(&name)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, Serialize, Deserialize)]
#[error("{code}: {message}")]
pub struct InstallError {
    pub code: Code,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<serde_json::Value>,
}

impl InstallError {
    pub fn new(code: Code, message: impl Into<String>) -> Self {
        Self { code, message: message.into(), detail: None }
    }

    pub fn with_detail(mut self, detail: serde_json::Value) -> Self {
        self.detail = Some(detail);
        self
    }
}

pub type Result<T> = std::result::Result<T, InstallError>;

// ---------------------------------------------------------------------------
// Trusted catalog (produced by AutoOS; consumed read-only here)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Platform {
    pub os: String,
    pub arch: String,
    /// Optional distro qualifier (for example `autonix`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub distro: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Support {
    #[serde(default)]
    pub install: bool,
    #[serde(default)]
    pub update: bool,
    #[serde(default)]
    pub uninstall: bool,
}

impl Support {
    pub fn allows(&self, op: Op) -> bool {
        match op {
            Op::Install => self.install,
            Op::Update => self.update,
            Op::Uninstall => self.uninstall,
        }
    }

    pub fn actions(&self) -> Vec<Op> {
        let mut ops = Vec::new();
        if self.install {
            ops.push(Op::Install);
        }
        if self.update {
            ops.push(Op::Update);
        }
        if self.uninstall {
            ops.push(Op::Uninstall);
        }
        ops
    }
}

/// One host-manager mapping of a catalog item for one target platform.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mapping {
    pub provider: String,
    /// Exact package identity in that provider. Never a search string.
    pub package_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    pub scope: Scope,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<Platform>,
    #[serde(default)]
    pub support: Support,
    /// Pinned version; absent means the source's latest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogItem {
    pub id: ItemId,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title_zh: Option<String>,
    #[serde(default)]
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_notes: Option<String>,
    #[serde(default)]
    pub keywords: Vec<String>,
    pub item_kind: ItemKind,
    #[serde(default)]
    pub mappings: Vec<Mapping>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Catalog {
    pub schema: String,
    /// Monotonic identity of the catalog content.
    pub revision: String,
    pub items: Vec<CatalogItem>,
}

// ---------------------------------------------------------------------------
// Read models
// ---------------------------------------------------------------------------

/// How one installed entry relates to this core.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ownership {
    /// Installed into the profile this core writes.
    Managed,
    /// Declared by the system image; read-only.
    System,
    /// Present on the machine, installed by someone else; read-only.
    External,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderRef {
    pub provider: String,
    pub package_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    pub scope: Scope,
}

/// An entry read back from a host manager. Version may be unknown.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledEntry {
    #[serde(flatten)]
    pub package: ProviderRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalog_id: Option<ItemId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install_path: Option<std::path::PathBuf>,
    pub ownership: Ownership,
    /// Actions the provider actually supports for this entry right now.
    pub actions: Vec<Op>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Inventory {
    pub schema_version: u32,
    pub interface: Interface,
    /// Target the inventory was read on.
    pub platform: Platform,
    /// Changes whenever any read-back entry changes.
    pub state_token: String,
    pub entries: Vec<InstalledEntry>,
    /// Non-fatal notes; a failed read is an error, never a warning.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

/// Availability of a catalog item on the current target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Availability {
    /// Mapping present, provider serves this target.
    Supported,
    /// Catalog marks the item, but the provider cannot run here.
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogEntry {
    pub id: ItemId,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title_zh: Option<String>,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_notes: Option<String>,
    pub keywords: Vec<String>,
    pub item_kind: ItemKind,
    pub availability: Availability,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mapping: Option<Mapping>,
    /// Actual installed state; `None` means not installed in the writable scope.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed: Option<InstalledEntry>,
    /// Actions a plan may be requested for. Empty when nothing can be done.
    pub actions: Vec<Op>,
    /// Why nothing can be done, when it cannot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<Code>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogView {
    pub schema_version: u32,
    pub interface: Interface,
    pub platform: Platform,
    pub catalog_revision: String,
    pub provider: Option<String>,
    pub query: String,
    pub entries: Vec<CatalogEntry>,
}

// ---------------------------------------------------------------------------
// Plan / submit / task
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanRequest {
    pub op: Op,
    pub id: ItemId,
    #[serde(default)]
    pub scope: Option<Scope>,
}

/// The concrete change a submit will perform.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    pub schema_version: u32,
    pub interface: Interface,
    pub plan_id: String,
    pub op: Op,
    pub id: ItemId,
    pub title: String,
    pub target: ProviderRef,
    /// Version the operation aims at, when the provider can know it upfront.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_version: Option<String>,
    /// Opaque; identifies the provider state this plan was produced against.
    pub state_token: String,
    pub catalog_revision: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_download_bytes: Option<u64>,
    pub requires_elevation: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install_path: Option<std::path::PathBuf>,
    pub created_at_ms: u64,
    pub expires_at_ms: u64,
    /// Provider-private facts, never serialized to clients.
    #[serde(skip)]
    pub mapping: Mapping,
    #[serde(skip)]
    pub resolution: crate::provider::Resolution,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubmitStatus {
    Created,
    Existing,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubmitReceipt {
    pub schema_version: u32,
    pub interface: Interface,
    pub task_id: String,
    pub status: SubmitStatus,
    /// Final state when the submitter drove the task to completion.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<TaskState>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaunchReceipt {
    pub schema_version: u32,
    pub interface: Interface,
    pub id: ItemId,
    pub package_id: String,
    pub provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    pub install_path: std::path::PathBuf,
    pub entrypoint: String,
    pub pid: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RollbackReceipt {
    pub schema_version: u32,
    pub interface: Interface,
    pub id: ItemId,
    pub package_id: String,
    pub provider: String,
    pub from_version: String,
    pub to_version: String,
    pub install_path: std::path::PathBuf,
    pub entrypoint: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Failure {
    pub code: Code,
    pub message: String,
    /// A fresh plan may be requested for the same operation.
    pub retryable: bool,
}

/// Actual result of the host-manager process the provider ran.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessOutcome {
    pub program: String,
    pub argv: Vec<String>,
    pub exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stdout_tail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stderr_tail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskEvent {
    pub at_ms: u64,
    pub state: TaskState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskProgress {
    pub stage: String,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub percent: Option<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Task {
    pub schema_version: u32,
    pub interface: Interface,
    pub task_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idempotency_key: Option<String>,
    pub plan_id: String,
    pub op: Op,
    pub id: ItemId,
    pub title: String,
    pub target: ProviderRef,
    pub state: TaskState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_version: Option<String>,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
    pub attempts: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<InstalledEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<InstalledEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<ProcessOutcome>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<TaskProgress>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<Failure>,
    /// True when the result was established by reconciling actual state after
    /// a previous process stopped.
    pub recovered: bool,
    #[serde(default)]
    pub events: Vec<TaskEvent>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskList {
    pub schema_version: u32,
    pub interface: Interface,
    pub tasks: Vec<Task>,
    /// Whether a worker is driving queued tasks right now.
    pub driving: bool,
}
