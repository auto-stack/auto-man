//! Persistent task records and the per-profile write lock.
//!
//! One state directory per user: `tasks.json` (tasks + idempotency index),
//! `plans/<plan-id>.json` (previews) and `profile.lock`. All writes to
//! `tasks.json` happen while holding `profile.lock`, in every process (CLI
//! and graphical host alike). Damaged records are reported as
//! `CorruptState`; they are never read back as "no tasks".

use std::collections::{BTreeMap, HashMap};
use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::sync::{Arc, Mutex, MutexGuard, TryLockError};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::contract::*;
use crate::util::now_ms;

/// How long `submit` waits for another process to finish a write.
pub const LOCK_TIMEOUT: Duration = Duration::from_secs(5);

pub struct ProfileLock {
    _file: File,
    /// Held while the OS lock is: Windows byte-range locks do not exclude a
    /// second handle inside one process, so threads go through this too.
    _slot: MutexGuard<'static, ()>,
}

/// One slot per lock path, for the life of the process. The map entry is
/// leaked once per path; acquiring does not grow it.
fn slot_ref(path: &Path) -> &'static Arc<Mutex<()>> {
    static SLOTS: std::sync::OnceLock<Mutex<HashMap<PathBuf, &'static Arc<Mutex<()>>>>> = std::sync::OnceLock::new();
    let mut slots = SLOTS.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap_or_else(|e| e.into_inner());
    slots.entry(path.to_path_buf()).or_insert_with(|| Box::leak(Box::new(Arc::new(Mutex::new(())))))
}

/// Poll `try_lock` until it succeeds or the deadline passes.
fn poll_until(deadline: Instant, mut try_lock: impl FnMut() -> bool) -> bool {
    loop {
        if try_lock() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn lock_slot(slot: &'static Arc<Mutex<()>>, deadline: Instant) -> Option<MutexGuard<'static, ()>> {
    loop {
        match slot.try_lock() {
            Ok(guard) => return Some(guard),
            Err(TryLockError::WouldBlock) => {}
            // A panicked holder released its guard; the data is a unit value.
            Err(TryLockError::Poisoned(err)) => return Some(err.into_inner()),
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

impl ProfileLock {
    /// Exclusive across threads and processes. The OS lock is released when
    /// the holder exits, so a crashed worker never leaves the profile locked.
    pub fn acquire(path: &Path, timeout: Duration) -> Result<Self> {
        // One slot per lock path, kept for the life of the process so a
        // guard can be held without a self-referential struct.
        let slot: &'static Arc<Mutex<()>> = slot_ref(path);
        let deadline = Instant::now() + timeout;
        let Some(held) = lock_slot(slot, deadline) else { return Err(busy(path)) };
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(path)
            .map_err(|e| {
                InstallError::new(
                    Code::ReadFailed,
                    format!("cannot open lock {}: {e}", path.display()),
                )
            })?;
        if !poll_until(deadline, || file.try_lock().is_ok()) {
            return Err(busy(path));
        }
        Ok(ProfileLock { _file: file, _slot: held })
    }
}

fn busy(path: &Path) -> InstallError {
    InstallError::new(Code::ProfileBusy, format!("another process is using {}", path.display()))
}

impl Drop for ProfileLock {
    fn drop(&mut self) {
        let _ = self._file.unlock();
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoreFile {
    pub schema: String,
    /// idempotency key -> task id.
    #[serde(default)]
    pub idempotency: BTreeMap<String, String>,
    #[serde(default)]
    pub tasks: Vec<TaskRecord>,
}

impl Default for StoreFile {
    fn default() -> Self {
        Self { schema: TASKS_SCHEMA.to_string(), idempotency: BTreeMap::new(), tasks: Vec::new() }
    }
}

/// A task plus the provider facts of the plan it was submitted from. The
/// facts persist with the task (a later process drives it) but are never part
/// of the client-facing `Task` document.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskRecord {
    pub task: Task,
    pub mapping: Mapping,
    pub resolution: crate::provider::Resolution,
}

/// On-disk form of a preview.
#[derive(Serialize, Deserialize)]
struct StoredPlan {
    public: Plan,
    mapping: Mapping,
    resolution: crate::provider::Resolution,
}

pub struct TaskStore {
    pub dir: PathBuf,
}

impl TaskStore {
    pub fn open(dir: impl Into<PathBuf>) -> Result<Self> {
        let dir = dir.into();
        std::fs::create_dir_all(dir.join("plans")).map_err(|e| {
            InstallError::new(Code::ReadFailed, format!("cannot create state dir {}: {e}", dir.display()))
        })?;
        Ok(TaskStore { dir })
    }

    pub fn lock_path(&self) -> PathBuf {
        self.dir.join("profile.lock")
    }

    /// Block up to the default timeout for the profile write lock.
    pub fn lock(&self) -> Result<ProfileLock> {
        ProfileLock::acquire(&self.lock_path(), LOCK_TIMEOUT)
    }

    fn tasks_path(&self) -> PathBuf {
        self.dir.join("tasks.json")
    }

    pub fn load(&self) -> Result<StoreFile> {
        let path = self.tasks_path();
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(StoreFile::default()),
            Err(e) => {
                return Err(InstallError::new(
                    Code::ReadFailed,
                    format!("cannot read {}: {e}", path.display()),
                ))
            }
        };
        let file: StoreFile = serde_json::from_str(&text).map_err(|e| {
            InstallError::new(Code::CorruptState, format!("{} is damaged: {e}", path.display()))
        })?;
        if file.schema != TASKS_SCHEMA {
            return Err(InstallError::new(
                Code::CorruptState,
                format!("{} has schema `{}`, expected `{TASKS_SCHEMA}`", path.display(), file.schema),
            ));
        }
        Ok(file)
    }

    /// Atomic replace: write a sibling, flush, rename over the target.
    pub fn save(&self, file: &StoreFile) -> Result<()> {
        let text = serde_json::to_string_pretty(file)
            .map_err(|e| InstallError::new(Code::CorruptState, format!("cannot encode tasks: {e}")))?;
        write_atomic(&self.tasks_path(), text.as_bytes())
    }

    pub fn put_plan(&self, plan: &Plan) -> Result<()> {
        // The public document plus the provider facts submit and the worker
        // need; those never appear in anything handed to a client.
        let text = serde_json::to_string(&StoredPlan {
            public: plan.clone(),
            mapping: plan.mapping.clone(),
            resolution: plan.resolution.clone(),
        })
        .map_err(|e| InstallError::new(Code::CorruptState, format!("cannot encode plan: {e}")))?;
        write_atomic(&self.dir.join("plans").join(format!("{}.json", plan.plan_id)), text.as_bytes())
    }

    /// Read a plan without consuming it.
    pub fn peek_plan(&self, plan_id: &str) -> Result<Option<Plan>> {
        self.read_plan(plan_id)
    }

    /// Remove and return a plan. A plan can be submitted once.
    pub fn take_plan(&self, plan_id: &str) -> Result<Option<Plan>> {
        let plan = self.read_plan(plan_id)?;
        if plan.is_some() {
            std::fs::remove_file(self.dir.join("plans").join(format!("{plan_id}.json"))).map_err(|e| {
                InstallError::new(Code::ReadFailed, format!("cannot consume plan {plan_id}: {e}"))
            })?;
        }
        Ok(plan)
    }

    fn read_plan(&self, plan_id: &str) -> Result<Option<Plan>> {
        if plan_id.is_empty() || !plan_id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            return Ok(None);
        }
        let path = self.dir.join("plans").join(format!("{plan_id}.json"));
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => {
                return Err(InstallError::new(
                    Code::ReadFailed,
                    format!("cannot read plan {plan_id}: {e}"),
                ))
            }
        };
        let stored: StoredPlan = serde_json::from_str(&text).map_err(|e| {
            InstallError::new(Code::CorruptState, format!("plan {plan_id} is damaged: {e}"))
        })?;
        let mut plan = stored.public;
        plan.mapping = stored.mapping;
        plan.resolution = stored.resolution;
        Ok(Some(plan))
    }

    /// Drop previews long past their ttl. Best effort; never fails a read.
    pub fn prune_plans(&self, ttl_ms: u64) {
        let now = now_ms();
        let Ok(entries) = std::fs::read_dir(self.dir.join("plans")) else { return };
        for entry in entries.flatten() {
            let aged = entry.metadata().ok().and_then(|m| m.modified().ok()).is_some_and(|m| {
                m.duration_since(std::time::UNIX_EPOCH)
                    .map(|d| now.saturating_sub(d.as_millis() as u64) > ttl_ms.max(3_600_000))
                    .unwrap_or(true)
            });
            if aged {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
}

pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
    let fail = |e: std::io::Error| {
        let _ = std::fs::remove_file(&tmp);
        InstallError::new(Code::ReadFailed, format!("cannot write {}: {e}", path.display()))
    };
    {
        let mut f = File::create(&tmp).map_err(fail)?;
        f.write_all(bytes).map_err(fail)?;
        f.sync_all().map_err(fail)?;
    }
    std::fs::rename(&tmp, path).map_err(fail)
}
