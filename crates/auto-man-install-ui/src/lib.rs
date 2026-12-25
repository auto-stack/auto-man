//! PLAN-007: Optional UI session state machine, FeaturePack authorization gate,
//! background worker lifecycle, and HTTP/1.1 loopback bridge over `auto-man-install`.
//!
//! Zero GUI toolkit dependencies live in `auto-man-core` or `auto-man-install`;
//! both the standalone Software app and embedded FeaturePack reuse this crate
//! and the `auto.install/1` contract.

pub mod http_host;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use auto_man_install::contract::{
    CatalogView, Code, InstallError, Inventory, LaunchReceipt, Op, Plan, PlanRequest, Result,
    RollbackReceipt, Scope, SubmitReceipt, Task, TaskList, TaskProgress, INTERFACE,
};
use auto_man_install::provider::InstallProgress;
use auto_man_install::service::InstallService;
use serde::{Deserialize, Serialize};

/// FeaturePack-v0 compatible caller authorization entry.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PolicyEntry {
    pub cred: String,
    pub principal: String,
    pub operations: BTreeSet<String>,
}

/// Policy file schema loaded by `auto-install-ui-host` and embedded sessions.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PolicyConfig {
    pub entries: Vec<PolicyEntry>,
}

impl PolicyConfig {
    pub fn load(path: &Path) -> Result<Self> {
        let raw = std::fs::read_to_string(path).map_err(|e| {
            InstallError::new(Code::ReadFailed, format!("cannot read policy {}: {e}", path.display()))
        })?;
        serde_json::from_str(&raw).map_err(|e| {
            InstallError::new(Code::InvalidSchema, format!("invalid policy JSON: {e}"))
        })
    }

    pub fn allow_all_local(cred: impl Into<String>, principal: impl Into<String>) -> Self {
        let ops: BTreeSet<String> = [
            "search",
            "inventory",
            "plan",
            "submit",
            "task",
            "retry",
            "launch",
            "rollback",
        ]
            .into_iter()
            .map(str::to_owned)
            .collect();
        Self {
            entries: vec![PolicyEntry {
                cred: cred.into(),
                principal: principal.into(),
                operations: ops,
            }],
        }
    }

    pub fn authorize(&self, auth: &CallerAuth, operation: &str) -> Result<String> {
        if auth.interface_version != INTERFACE {
            return Err(InstallError::new(
                Code::InvalidSchema,
                format!(
                    "unsupported interface_version `{}`; expected `{INTERFACE}`",
                    auth.interface_version
                ),
            ));
        }
        let Some(entry) = self.entries.iter().find(|e| e.cred == auth.cred) else {
            return Err(InstallError::new(
                Code::UnsupportedAction,
                "permission_denied: unknown caller credential",
            ));
        };
        if !entry.operations.contains(operation) {
            return Err(InstallError::new(
                Code::UnsupportedAction,
                format!(
                    "permission_denied: principal `{}` is not authorized for `{operation}`",
                    entry.principal
                ),
            ));
        }
        Ok(entry.principal.clone())
    }
}

/// Caller identity envelope carried by every App or FeaturePack call.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CallerAuth {
    pub interface_version: String,
    pub cred: String,
}

impl CallerAuth {
    pub fn new(cred: impl Into<String>) -> Self {
        Self {
            interface_version: INTERFACE.to_owned(),
            cred: cred.into(),
        }
    }
}

/// Active view inside the Software app / FeaturePack.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ViewMode {
    Search,
    Detail(String),
    Installed,
    Tasks,
}

/// Cached plan preview bound to the catalog revision and target item.
#[derive(Debug, Clone)]
pub struct CachedPlan {
    pub plan_id: String,
    pub item_id: String,
    pub op: Op,
    pub catalog_revision: String,
    pub expires_at_ms: u64,
}

/// Snapshot of the UI state driven by real `InstallService` responses.
#[derive(Debug, Clone)]
pub struct InstallUiState {
    pub active_query: String,
    pub query_rev: u64,
    pub applied_query_rev: u64,
    pub catalog_revision: Option<String>,
    pub view: ViewMode,
    pub entries: Vec<auto_man_install::contract::CatalogEntry>,
    pub selected_index: Option<usize>,
    pub selected_id: Option<String>,
    pub pending_plan: Option<CachedPlan>,
    pub last_error: Option<InstallError>,
    pub open_windows: usize,
    pub host_focus_restored_count: usize,
    pub embedded_open: bool,
}

impl Default for InstallUiState {
    fn default() -> Self {
        Self {
            active_query: String::new(),
            query_rev: 0,
            applied_query_rev: 0,
            catalog_revision: None,
            view: ViewMode::Search,
            entries: Vec::new(),
            selected_index: None,
            selected_id: None,
            pending_plan: None,
            last_error: None,
            open_windows: 1,
            host_focus_restored_count: 0,
            embedded_open: false,
        }
    }
}

/// Why a background driver is still needed: `pending` is set by every submit
/// and cleared by the worker before each drive pass, so a task enqueued while
/// the previous drive is finishing can never be left behind.
#[derive(Default)]
struct DriverGate {
    running: bool,
    pending: bool,
}

pub fn to_task_progress(event: InstallProgress) -> TaskProgress {
    match event {
        InstallProgress::CheckingIndex => TaskProgress {
            stage: "checking_index".into(),
            downloaded_bytes: 0,
            total_bytes: 0,
            percent: Some(5),
        },
        InstallProgress::Connecting { total } => TaskProgress {
            stage: "connecting".into(),
            downloaded_bytes: 0,
            total_bytes: total,
            percent: Some(10),
        },
        InstallProgress::Downloading { bytes, total } => TaskProgress {
            stage: "downloading".into(),
            downloaded_bytes: bytes,
            total_bytes: total,
            percent: (total > 0).then(|| ((bytes.min(total) * 100) / total) as u8),
        },
        InstallProgress::Verifying => TaskProgress {
            stage: "verifying".into(),
            downloaded_bytes: 0,
            total_bytes: 0,
            percent: Some(92),
        },
        InstallProgress::Extracting => TaskProgress {
            stage: "extracting".into(),
            downloaded_bytes: 0,
            total_bytes: 0,
            percent: Some(95),
        },
        InstallProgress::Activating => TaskProgress {
            stage: "activating".into(),
            downloaded_bytes: 0,
            total_bytes: 0,
            percent: Some(98),
        },
    }
}

/// Shared UI session wrapping a real `InstallService`, policy gate, and
/// background worker thread.
pub struct InstallUiSession {
    service: Arc<InstallService>,
    policy: Arc<PolicyConfig>,
    state: Mutex<InstallUiState>,
    backend_calls: AtomicUsize,
    driver: Arc<Mutex<DriverGate>>,
    live_progress: Arc<Mutex<BTreeMap<String, TaskProgress>>>,
    worker_handle: Mutex<Option<JoinHandle<()>>>,
}

impl InstallUiSession {
    pub fn new(service: Arc<InstallService>, policy: Arc<PolicyConfig>) -> Self {
        Self {
            service,
            policy,
            state: Mutex::new(InstallUiState::default()),
            backend_calls: AtomicUsize::new(0),
            driver: Arc::new(Mutex::new(DriverGate::default())),
            live_progress: Arc::new(Mutex::new(BTreeMap::new())),
            worker_handle: Mutex::new(None),
        }
    }

    pub fn backend_call_count(&self) -> usize {
        self.backend_calls.load(Ordering::SeqCst)
    }

    pub fn state(&self) -> InstallUiState {
        self.state.lock().unwrap().clone()
    }

    pub fn begin_search(&self, query: &str) -> u64 {
        let mut st = self.state.lock().unwrap();
        st.query_rev += 1;
        st.active_query = query.to_owned();
        st.query_rev
    }

    /// Apply a search response only when its revision is >= the active query revision.
    /// Out-of-order late responses are dropped without mutating selection or entries.
    pub fn apply_search_response(&self, rev: u64, view: CatalogView) -> bool {
        let mut st = self.state.lock().unwrap();
        if rev < st.query_rev || rev < st.applied_query_rev {
            return false;
        }
        st.applied_query_rev = rev;
        st.catalog_revision = Some(view.catalog_revision);
        st.entries = view.entries;
        if st.entries.is_empty() {
            st.selected_index = None;
            st.selected_id = None;
        } else {
            st.selected_index = Some(0);
            st.selected_id = Some(st.entries[0].id.clone());
        }
        true
    }

    /// Execute a real catalog search through the policy gate (never executes query as shell).
    pub fn search(&self, auth: &CallerAuth, query: &str) -> Result<CatalogView> {
        self.policy.authorize(auth, "search")?;
        let rev = self.begin_search(query);
        self.backend_calls.fetch_add(1, Ordering::SeqCst);
        let view = self.service.catalog_view(query)?;
        let _ = self.apply_search_response(rev, view.clone());
        Ok(view)
    }

    pub fn move_selection(&self, delta: isize) {
        let mut st = self.state.lock().unwrap();
        let len = st.entries.len();
        if len == 0 {
            st.selected_index = None;
            st.selected_id = None;
            return;
        }
        let cur = st.selected_index.unwrap_or(0) as isize;
        let next = (cur + delta).clamp(0, (len - 1) as isize) as usize;
        st.selected_index = Some(next);
        st.selected_id = Some(st.entries[next].id.clone());
    }

    pub fn click_item(&self, id: &str) -> Result<()> {
        let mut st = self.state.lock().unwrap();
        let Some(pos) = st.entries.iter().position(|e| e.id == id) else {
            return Err(InstallError::new(Code::UnknownId, format!("item `{id}` not in current results")));
        };
        st.selected_index = Some(pos);
        st.selected_id = Some(id.to_owned());
        Ok(())
    }

    /// Enter opens the Detail view for the selected stable ID; never submits an install.
    pub fn press_enter_open_detail(&self) -> Option<String> {
        let mut st = self.state.lock().unwrap();
        let id = st.selected_id.clone()?;
        st.view = ViewMode::Detail(id.clone());
        Some(id)
    }

    /// Esc navigates back without cancelling any active background task.
    pub fn press_esc(&self) {
        let mut st = self.state.lock().unwrap();
        st.view = ViewMode::Search;
    }

    pub fn inventory(&self, auth: &CallerAuth) -> Result<Inventory> {
        self.policy.authorize(auth, "inventory")?;
        self.backend_calls.fetch_add(1, Ordering::SeqCst);
        self.service.inventory()
    }

    pub fn tasks(&self, auth: &CallerAuth) -> Result<TaskList> {
        self.policy.authorize(auth, "task")?;
        self.backend_calls.fetch_add(1, Ordering::SeqCst);
        let mut list = self.service.tasks()?;
        let live = self.live_progress.lock().unwrap_or_else(|e| e.into_inner());
        for t in &mut list.tasks {
            if t.state.is_active() {
                t.progress = live.get(&t.task_id).cloned();
            }
        }
        Ok(list)
    }

    pub fn task(&self, auth: &CallerAuth, task_id: &str) -> Result<Task> {
        self.policy.authorize(auth, "task")?;
        self.backend_calls.fetch_add(1, Ordering::SeqCst);
        let mut t = self.service.task(task_id)?;
        if t.state.is_active() {
            let live = self.live_progress.lock().unwrap_or_else(|e| e.into_inner());
            t.progress = live.get(&t.task_id).cloned();
        }
        Ok(t)
    }

    /// Preview a concrete operation after enforcing policy and catalog freshness.
    pub fn plan_action(
        &self,
        auth: &CallerAuth,
        id: &str,
        op: Op,
        scope: Option<Scope>,
    ) -> Result<Plan> {
        self.policy.authorize(auth, "plan")?;
        self.backend_calls.fetch_add(1, Ordering::SeqCst);
        self.preview_plan(id, op, scope)
    }

    /// Service-facing preview used after an operation's policy gate passed.
    fn preview_plan(&self, id: &str, op: Op, scope: Option<Scope>) -> Result<Plan> {
        let plan = self.service.plan(&PlanRequest {
            op,
            id: id.to_owned(),
            scope,
        })?;
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        // The preview was produced against the current catalog; keep the UI
        // cache in step so a fresh preview is not rejected by an older search.
        st.catalog_revision = Some(plan.catalog_revision.clone());
        st.pending_plan = Some(CachedPlan {
            plan_id: plan.plan_id.clone(),
            item_id: plan.id.clone(),
            op: plan.op,
            catalog_revision: plan.catalog_revision.clone(),
            expires_at_ms: plan.expires_at_ms,
        });
        st.last_error = None;
        Ok(plan)
    }

    /// Enqueue a task without blocking the UI event loop, then spawn a background
    /// worker thread to drive it to completion even if all windows are closed.
    pub fn submit_action(
        &self,
        auth: &CallerAuth,
        plan_id: &str,
        idempotency_key: Option<&str>,
    ) -> Result<SubmitReceipt> {
        self.policy.authorize(auth, "submit")?;
        {
            let st = self.state.lock().unwrap();
            if let Some(cached) = &st.pending_plan {
                if cached.plan_id == plan_id {
                    if let Some(cur_rev) = &st.catalog_revision {
                        if &cached.catalog_revision != cur_rev {
                            return Err(InstallError::new(
                                Code::StateChanged,
                                "catalog revision changed since plan preview",
                            ));
                        }
                    }
                }
            }
        }
        self.backend_calls.fetch_add(1, Ordering::SeqCst);
        let receipt = self.service.submit(plan_id, idempotency_key, false)?;
        self.spawn_background_driver();
        Ok(receipt)
    }

    fn spawn_background_driver(&self) {
        let spawn_worker = {
            let mut gate = self.driver.lock().unwrap_or_else(|e| e.into_inner());
            gate.pending = true;
            if gate.running {
                false
            } else {
                gate.running = true;
                true
            }
        };
        if !spawn_worker {
            return;
        }
        let svc = Arc::clone(&self.service);
        let driver = Arc::clone(&self.driver);
        let live_progress = Arc::clone(&self.live_progress);
        let handle = std::thread::spawn(move || {
            // Clear pending before the drive pass: a submit that stores its
            // task while this pass runs sets it again and earns one more pass.
            let mut gate = driver.lock().unwrap_or_else(|e| e.into_inner());
            gate.pending = false;
            drop(gate);
            loop {
                let lp = Arc::clone(&live_progress);
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    svc.drive_observed(&mut |task, event| {
                        let mut map = lp.lock().unwrap_or_else(|e| e.into_inner());
                        map.insert(task.task_id.clone(), to_task_progress(event));
                    })
                }));
                match result {
                    Ok(Ok(list)) => {
                        let active_ids: BTreeSet<String> = list
                            .tasks
                            .into_iter()
                            .filter(|t| t.state.is_active())
                            .map(|t| t.task_id)
                            .collect();
                        let mut map = live_progress.lock().unwrap_or_else(|e| e.into_inner());
                        map.retain(|k, _| active_ids.contains(k));
                    }
                    Ok(Err(error)) => eprintln!(
                        "[auto-install-ui] background driver stopped with {}: {}; queued tasks stay stored for the next drive",
                        error.code, error.message
                    ),
                    Err(_) => eprintln!(
                        "[auto-install-ui] background driver panicked; queued tasks stay stored for the next drive"
                    ),
                }
                let mut gate = driver.lock().unwrap_or_else(|e| e.into_inner());
                if gate.pending {
                    gate.pending = false;
                    drop(gate);
                    continue;
                }
                gate.running = false;
                break;
            }
        });
        *self.worker_handle.lock().unwrap_or_else(|e| e.into_inner()) = Some(handle);
    }

    pub fn wait_for_background_worker(&self) {
        let handle = self.worker_handle.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(h) = handle {
            let _ = h.join();
        }
    }

    pub fn has_active_tasks(&self) -> bool {
        let running = self.driver.lock().unwrap_or_else(|e| e.into_inner()).running;
        if running || self.service.is_driving() {
            return true;
        }
        self.service
            .tasks()
            .map(|list| list.tasks.iter().any(|t| t.state.is_active()))
            .unwrap_or(false)
    }

    pub fn open_window(&self) {
        let mut st = self.state.lock().unwrap();
        st.open_windows += 1;
    }

    pub fn close_window(&self) {
        let mut st = self.state.lock().unwrap();
        if st.open_windows > 0 {
            st.open_windows -= 1;
        }
    }

    pub fn open_embedded_featurepack(&self) {
        let mut st = self.state.lock().unwrap();
        st.embedded_open = true;
    }

    /// Close embedded FeaturePack view and restore host focus without cancelling tasks.
    pub fn close_embedded_and_restore_focus(&self) {
        let mut st = self.state.lock().unwrap();
        if st.embedded_open {
            st.embedded_open = false;
            st.host_focus_restored_count += 1;
        }
    }

    /// The native host may exit only when no windows remain AND no tasks are active.
    pub fn can_exit(&self) -> bool {
        let st = self.state.lock().unwrap();
        st.open_windows == 0 && !self.has_active_tasks()
    }

    /// Reopen reads fresh authoritative state from `InstallService`.
    pub fn reopen_and_reconcile(&self, auth: &CallerAuth) -> Result<(TaskList, Inventory)> {
        self.open_window();
        let tasks = self.tasks(auth)?;
        let inv = self.inventory(auth)?;
        Ok((tasks, inv))
    }

    /// Re-plan from a failed or interrupted retryable task. Retry needs both
    /// the `retry` and `plan` permissions; both are checked before any read.
    pub fn retry_task(&self, auth: &CallerAuth, task_id: &str) -> Result<Plan> {
        self.policy.authorize(auth, "retry")?;
        self.policy.authorize(auth, "plan")?;
        self.backend_calls.fetch_add(1, Ordering::SeqCst);
        let req = self.service.retry_request(task_id)?;
        self.preview_plan(&req.id, req.op, req.scope)
    }

    /// Launch a managed AutoPacs application through the `launch` policy gate.
    pub fn launch_action(&self, auth: &CallerAuth, id: &str) -> Result<LaunchReceipt> {
        self.policy.authorize(auth, "launch")?;
        self.backend_calls.fetch_add(1, Ordering::SeqCst);
        self.service.launch(id)
    }

    /// Roll back a managed AutoPacs application to its previous version through the `rollback` policy gate.
    pub fn rollback_action(&self, auth: &CallerAuth, id: &str) -> Result<RollbackReceipt> {
        self.policy.authorize(auth, "rollback")?;
        self.backend_calls.fetch_add(1, Ordering::SeqCst);
        self.service.rollback(id)
    }
}

#[cfg(test)]
mod progress_tests {
    use super::*;

    #[test]
    fn maps_install_progress_to_task_progress() {
        let dl = to_task_progress(InstallProgress::Downloading {
            bytes: 45,
            total: 100,
        });
        assert_eq!(dl.stage, "downloading");
        assert_eq!(dl.downloaded_bytes, 45);
        assert_eq!(dl.total_bytes, 100);
        assert_eq!(dl.percent, Some(45));

        let unknown = to_task_progress(InstallProgress::Downloading {
            bytes: 10,
            total: 0,
        });
        assert_eq!(unknown.percent, None);

        assert_eq!(
            to_task_progress(InstallProgress::CheckingIndex).stage,
            "checking_index"
        );
        assert_eq!(
            to_task_progress(InstallProgress::Verifying).percent,
            Some(92)
        );
        assert_eq!(
            to_task_progress(InstallProgress::Extracting).percent,
            Some(95)
        );
        assert_eq!(
            to_task_progress(InstallProgress::Activating).percent,
            Some(98)
        );
    }
}
