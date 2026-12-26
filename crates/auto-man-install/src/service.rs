//! `auto install` core: catalog view, inventory, plan, submit, task and the
//! worker that drives queued tasks. UI-free; the CLI and the graphical host
//! both call this.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::catalog::{self, Target};
use crate::contract::*;
use crate::provider::{self, InstallProgress, InstallProvider};
use crate::store::{ProfileLock, StoreFile, TaskRecord, TaskStore};
use crate::util::{digest, new_id, now_ms};

/// User-state directory holding tasks, plans and the profile lock.
pub fn default_state_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("AUTO_INSTALL_STATE_DIR") {
        return PathBuf::from(dir);
    }
    if let Ok(x) = std::env::var("XDG_STATE_HOME") {
        if !x.trim().is_empty() {
            return PathBuf::from(x).join("auto-man").join("install");
        }
    }
    match std::env::home_dir() {
        Some(home) => match std::env::consts::OS {
            "windows" => home.join("AppData").join("Local").join("auto-man").join("install"),
            "macos" => home.join("Library").join("Application Support").join("auto-man").join("install"),
            _ => home.join(".local").join("state").join("auto-man").join("install"),
        },
        None => PathBuf::from(".auto-man-install"),
    }
}

/// Where the trusted catalog is read from: `AUTO_INSTALL_CATALOG`, then the
/// platform default.
pub fn default_catalog_path() -> PathBuf {
    if let Some(p) = std::env::var_os("AUTO_INSTALL_CATALOG") {
        return PathBuf::from(p);
    }
    match std::env::consts::OS {
        "windows" => default_state_dir().join("catalog.json"),
        _ => PathBuf::from("/etc/autonix/software-catalog.json"),
    }
}

pub struct InstallService {
    pub target: Target,
    pub catalog_path: PathBuf,
    pub providers: Vec<Box<dyn InstallProvider>>,
    pub store: TaskStore,
    pub plan_ttl_ms: u64,
    pub lock_timeout: Duration,
}

/// The answer to a submission that asked to be run: the task's state once
/// the worker is done. Another worker still holding the profile is not a
/// failure of this submission: the task is stored and that worker runs it.
fn settle_created(created: SubmitReceipt, driven: Result<TaskList>) -> Result<SubmitReceipt> {
    let state = match driven {
        Ok(tasks) => tasks.tasks.iter().find(|t| t.task_id == created.task_id).map(|t| t.state),
        Err(e) if e.code == Code::ProfileBusy => Some(TaskState::Queued),
        Err(e) => return Err(e),
    };
    Ok(SubmitReceipt { state, ..created })
}

#[cfg(test)]
mod settle_tests {
    use super::*;

    fn receipt() -> SubmitReceipt {
        SubmitReceipt {
            schema_version: SCHEMA_VERSION,
            interface: Interface,
            task_id: "job_1".to_string(),
            status: SubmitStatus::Created,
            state: Some(TaskState::Queued),
        }
    }

    #[test]
    fn an_uncreatable_state_dir_is_an_error_not_a_panic() {
        let t = std::time::Instant::now();
        let parent = tempfile::tempdir().unwrap();
        let blocker = parent.path().join("blocker");
        std::fs::write(&blocker, b"").unwrap();
        let opened = InstallService::with_providers(blocker.join("state"), parent.path().join("catalog.json"), vec![]);
        assert_eq!(opened.err().map(|e| e.code), Some(Code::ReadFailed), "a path that cannot hold the state dir is reported");
        eprintln!("uncreatable_state_dir {} ms", t.elapsed().as_millis());
    }

    #[test]
    fn a_busy_worker_leaves_the_submission_stored_and_queued() {
        let busy = InstallError::new(Code::ProfileBusy, "held");
        let r = settle_created(receipt(), Err(busy)).unwrap();
        assert_eq!(r.status, SubmitStatus::Created);
        assert_eq!(r.state, Some(TaskState::Queued));
        assert_eq!(r.task_id, "job_1");

        let broken = settle_created(receipt(), Err(InstallError::new(Code::CorruptState, "damaged")));
        assert_eq!(broken.unwrap_err().code, Code::CorruptState, "a damaged store is not reported as queued");
    }
}

impl InstallService {
    /// Production constructor for this target.
    pub fn open(state_dir: impl Into<PathBuf>, catalog_path: impl Into<PathBuf>) -> Result<Self> {
        Self::with_providers(state_dir, catalog_path, provider::default_providers())
    }

    /// Constructor with explicit providers (tests, embedded hosts). The
    /// state directory is created here, so this can fail like any other
    /// write to it.
    pub fn with_providers(
        state_dir: impl Into<PathBuf>,
        catalog_path: impl Into<PathBuf>,
        providers: Vec<Box<dyn InstallProvider>>,
    ) -> Result<Self> {
        Ok(Self::new(TaskStore::open(state_dir)?, catalog_path.into(), providers))
    }

    pub fn new(store: TaskStore, catalog_path: PathBuf, mut providers: Vec<Box<dyn InstallProvider>>) -> Self {
        for provider in &mut providers {
            provider.bind(&store.dir);
        }
        Self {
            target: Target::current(),
            catalog_path,
            providers,
            store,
            plan_ttl_ms: PLAN_TTL_MS,
            lock_timeout: crate::store::LOCK_TIMEOUT,
        }
    }

    pub fn catalog(&self) -> Result<Catalog> {
        catalog::load_catalog(&self.catalog_path)
    }

    fn catalog_for(&self, id: Option<&str>) -> Result<Catalog> {
        let host = self.catalog();
        if id.is_some_and(|id| host.as_ref().is_ok_and(|catalog| catalog.items.iter().any(|item| item.id == id))) {
            return host;
        }
        let Some(pacs) = provider::find(&self.providers, provider::pacs::PROVIDER) else { return host };
        let mut catalog = match host {
            Ok(catalog) => catalog,
            Err(e) if e.code == Code::ReadFailed && std::env::var_os("AUTO_INSTALL_CATALOG").is_none()
                && (self.catalog_path == self.store.dir.join("catalog.json")
                    || self.catalog_path == Path::new("/etc/autonix/software-catalog.json"))
                && matches!(self.catalog_path.try_exists(), Ok(false))
                && (id.is_some() || pacs.catalog_enabled()) =>
            {
                Catalog { schema: CATALOG_SCHEMA.into(), revision: "no-host-catalog".into(), items: Vec::new() }
            }
            Err(e) => return Err(e),
        };
        if id.is_none() && !pacs.catalog_enabled() {
            return Ok(catalog);
        }
        let Some(native) = pacs.catalog_source()? else { return Ok(catalog) };
        let host_ids: BTreeSet<_> = catalog.items.iter().map(|item| item.id.clone()).collect();
        catalog.items.extend(native.items.into_iter().filter(|item| !host_ids.contains(&item.id)));
        catalog.revision = format!("{}:{}", catalog.revision, native.revision);
        Ok(catalog)
    }

    /// The provider that reads back actual state on this target.
    fn active_provider(&self) -> Result<&dyn InstallProvider> {
        self.providers.first().map(|p| p.as_ref()).ok_or_else(|| {
            InstallError::new(
                Code::ProviderUnavailable,
                format!("no install provider serves {}", self.target.platform.os),
            )
        })
    }

    /// The adapter a mapping names, checked to be runnable. There is never a
    /// fallback to a different manager.
    fn provider_for(&self, mapping: &Mapping) -> Result<&dyn InstallProvider> {
        let found = provider::find(&self.providers, &mapping.provider).ok_or_else(|| {
            InstallError::new(
                Code::ProviderMismatch,
                format!("no adapter is registered for provider `{}`", mapping.provider),
            )
        })?;
        found.availability()?;
        Ok(found)
    }

    /// Actual installed software. Reading never installs, downloads or builds.
    pub fn inventory(&self) -> Result<Inventory> {
        let p = self.active_provider()?;
        let provider_id = p.id();
        let native = provider::find(&self.providers, provider::pacs::PROVIDER)
            .filter(|native| native.id() != provider_id)
            .map(InstallProvider::inventory)
            .transpose()?
            .unwrap_or_default();
        let mut notes = Vec::new();
        let pacs_enabled = provider::find(&self.providers, provider::pacs::PROVIDER)
            .is_some_and(InstallProvider::catalog_enabled);
        let mut entries = match p.inventory() {
            Ok(entries) => entries,
            Err(e) if !native.is_empty() || (pacs_enabled && e.code == Code::ProviderUnavailable) => {
                notes.push(format!("{provider_id}: {}", e.message));
                Vec::new()
            }
            Err(e) => return Err(e),
        };
        entries.extend(native);
        let managed = self.managed_set()?;
        for e in &mut entries {
            // A host manager that cannot tell who installed an entry still
            // yields to this core's own successful records.
            if e.ownership == Ownership::External
                && e.package.scope == Scope::User
                && managed.contains(&(e.package.provider.clone(), e.package.package_id.clone()))
            {
                e.ownership = Ownership::Managed;
            }
            if e.ownership != Ownership::Managed {
                e.actions.clear();
            }
        }
        let fingerprint: Vec<String> = entries.iter().map(|e| digest(&[&format!("{e:?}")])).collect();
        Ok(Inventory {
            schema_version: SCHEMA_VERSION,
            interface: Interface,
            platform: self.target.platform.clone(),
            state_token: digest(&[provider_id, &fingerprint.join(",")]),
            entries,
            notes,
        })
    }

    /// Whether a read-back entry is this core's to change: the provider says
    /// so, or the core's own successful records do.
    fn owns(&self, entry: &InstalledEntry) -> Result<bool> {
        if entry.ownership == Ownership::Managed {
            return Ok(true);
        }
        Ok(entry.ownership == Ownership::External
            && entry.package.scope == Scope::User
            && self.managed_set()?.contains(&(entry.package.provider.clone(), entry.package.package_id.clone())))
    }

    /// (provider, package_id) pairs this user installed through this core and
    /// has not removed since.
    fn managed_set(&self) -> Result<BTreeSet<(String, String)>> {
        let file = self.store.load()?;
        let mut set = BTreeSet::new();
        let mut sorted: Vec<&TaskRecord> = file.tasks.iter().collect();
        sorted.sort_by_key(|r| (r.task.updated_at_ms, r.task.task_id.clone()));
        for record in sorted {
            let t = &record.task;
            if t.state != TaskState::Succeeded {
                continue;
            }
            let key = (t.target.provider.clone(), t.target.package_id.clone());
            match t.op {
                Op::Install | Op::Update => {
                    set.insert(key);
                }
                Op::Uninstall => {
                    set.remove(&key);
                }
            }
        }
        Ok(set)
    }

    /// Catalog joined with actual state: what can be searched, what is
    /// installed, and which actions are really available.
    pub fn catalog_view(&self, query: &str) -> Result<CatalogView> {
        let catalog = self.catalog_for(None)?;
        let tokens: Vec<String> = query.split_whitespace().map(|t| t.to_lowercase()).collect();
        let need_inventory = catalog.items.iter().any(|i| self.target.select(i).is_some());
        let inventory = if need_inventory { Some(self.inventory()?) } else { None };
        let mut entries = Vec::new();
        for item in &catalog.items {
            let hay = format!(
                "{}\n{}\n{}\n{}\n{}\n{}",
                item.id,
                item.title,
                item.title_zh.as_deref().unwrap_or(""),
                item.summary,
                item.category.as_deref().unwrap_or(""),
                item.keywords.join("\n")
            )
            .to_lowercase();
            if !tokens.iter().all(|t| hay.contains(t.as_str())) {
                continue;
            }
            entries.push(self.catalog_entry(item, inventory.as_ref())?);
        }
        // Advisory read-back for writable items the inventory cannot name.
        let wanted: Vec<usize> = entries
            .iter()
            .enumerate()
            .filter(|(_, e)| {
                e.installed.is_none()
                    && e.availability == Availability::Supported
                    && e.mapping.as_ref().is_some_and(|m| m.scope == Scope::User)
            })
            .map(|(i, _)| i)
            .collect();
        let mut groups = BTreeMap::<String, Vec<usize>>::new();
        for index in wanted {
            if let Some(mapping) = &entries[index].mapping {
                groups.entry(mapping.provider.clone()).or_default().push(index);
            }
        }
        for indexes in groups.into_values() {
            let mappings: Vec<_> = indexes.iter().filter_map(|i| entries[*i].mapping.as_ref()).collect();
            let observed = self.provider_for(mappings[0])?.catalog_state(&mappings)?;
            for (index, state) in indexes.into_iter().zip(observed) {
                let entry = &mut entries[index];
                entry.installed = state;
                if entry.installed.is_some() {
                    entry.actions.retain(|op| *op != Op::Install);
                    if entry.actions.is_empty() {
                        entry.reason = Some(Code::NotManaged);
                    }
                }
            }
        }
        Ok(CatalogView {
            schema_version: SCHEMA_VERSION,
            interface: Interface,
            platform: self.target.platform.clone(),
            catalog_revision: catalog.revision,
            provider: inventory.as_ref().map(|_| self.active_provider().map(|p| p.id().to_string())).transpose()?,
            query: query.to_string(),
            entries,
        })
    }

    fn mapping_has_update(inst: &InstalledEntry, mapping: &Mapping) -> bool {
        let Some(target) = mapping.version.as_deref() else {
            return true;
        };
        let Some(current) = inst.version.as_deref() else {
            return true;
        };
        if current == target {
            return false;
        }
        match (
            semver::Version::parse(current),
            semver::Version::parse(target),
        ) {
            (Ok(cur), Ok(tgt)) => tgt > cur,
            _ => true,
        }
    }

    fn catalog_entry(&self, item: &CatalogItem, inventory: Option<&Inventory>) -> Result<CatalogEntry> {
        let mut entry = CatalogEntry {
            id: item.id.clone(),
            title: item.title.clone(),
            title_zh: item.title_zh.clone(),
            summary: item.summary.clone(),
            icon: item.icon.clone(),
            category: item.category.clone(),
            release_notes: item.release_notes.clone(),
            keywords: item.keywords.clone(),
            item_kind: item.item_kind,
            availability: Availability::Unsupported,
            mapping: None,
            installed: None,
            actions: Vec::new(),
            reason: None,
        };
        let Some(mapping) = self.target.select(item) else {
            entry.reason = Some(Code::PlatformUnsupported);
            return Ok(entry);
        };
        entry.mapping = Some(mapping.clone());
        entry.installed = inventory.and_then(|inv| {
            inv.entries.iter().find(|e| {
                e.package.provider == mapping.provider
                    && e.package.package_id == mapping.package_id
                    && e.package.scope == mapping.scope
            }).cloned()
        });
        if mapping.scope == Scope::System {
            // Image software is read back; it is never writable here.
            entry.reason = Some(Code::NotManaged);
            return Ok(entry);
        }
        if let Err(e) = self.provider_for(mapping) {
            entry.reason = Some(e.code);
            return Ok(entry);
        }
        entry.availability = Availability::Supported;
        match &entry.installed {
            Some(inst) if inst.ownership == Ownership::Managed => {
                entry.actions = mapping
                    .support
                    .actions()
                    .into_iter()
                    .filter(|op| {
                        *op != Op::Install
                            && (*op != Op::Update || Self::mapping_has_update(inst, mapping))
                    })
                    .collect();
                if entry.actions.is_empty() {
                    entry.reason = Some(Code::UnsupportedAction);
                }
            }
            Some(_) => entry.reason = Some(Code::NotManaged),
            None if mapping.support.install => entry.actions = vec![Op::Install],
            None => entry.reason = Some(Code::UnsupportedAction),
        }
        Ok(entry)
    }

    /// Produce a preview. Writes only inside the state directory; never
    /// downloads or builds.
    pub fn plan(&self, req: &PlanRequest) -> Result<Plan> {
        self.plan_at(req, None)
    }

    pub fn plan_at(&self, req: &PlanRequest, root: Option<&Path>) -> Result<Plan> {
        let catalog = self.catalog_for(Some(&req.id))?;
        let item = catalog.items.iter().find(|i| i.id == req.id).ok_or_else(|| {
            InstallError::new(Code::UnknownId, format!("`{}` is not in the catalog", req.id))
        })?;
        let mapping = self.target.select(item).ok_or_else(|| {
            InstallError::new(
                Code::PlatformUnsupported,
                format!("`{}` has no mapping for {}", req.id, self.target.platform.os),
            )
        })?;
        if let Some(scope) = req.scope {
            if scope != mapping.scope {
                return Err(InstallError::new(
                    Code::UnsupportedScope,
                    format!(
                        "`{}` is declared for {} scope, not {}",
                        req.id,
                        mapping.scope.as_str(),
                        scope.as_str()
                    ),
                ));
            }
        }
        if mapping.scope == Scope::System {
            return Err(InstallError::new(
                Code::NotManaged,
                format!("`{}` is system-managed; this core writes the user scope only", req.id),
            ));
        }
        if !mapping.support.allows(req.op) {
            return Err(InstallError::new(
                Code::UnsupportedAction,
                format!("`{}` does not support {}", req.id, req.op.as_str()),
            ));
        }
        let provider = self.provider_for(mapping)?;
        let observed = provider.observe(mapping)?;
        match (req.op, &observed.installed) {
            (Op::Install, Some(inst)) => {
                return Err(InstallError::new(
                    Code::UnsupportedAction,
                    format!(
                        "`{}` is already installed{}",
                        req.id,
                        inst.version.as_deref().map(|v| format!(" ({v})")).unwrap_or_default()
                    ),
                ))
            }
            (Op::Update | Op::Uninstall, Some(inst)) if !self.owns(inst)? => {
                return Err(InstallError::new(
                    Code::NotManaged,
                    format!("`{}` was not installed by this profile; it is read-only here", req.id),
                ))
            }
            (Op::Update | Op::Uninstall, None) => {
                return Err(InstallError::new(
                    Code::UnsupportedAction,
                    format!("`{}` is not installed in the managed scope", req.id),
                ))
            }
            _ => {}
        }
        let resolution = provider.resolve_at(req.op, mapping, &observed, root)?;
        let now = now_ms();
        let state_token = self.state_token(provider.id(), &mapping.package_id, mapping.scope, &observed, &catalog);
        let plan = Plan {
            schema_version: SCHEMA_VERSION,
            interface: Interface,
            plan_id: new_id("plan"),
            op: req.op,
            id: item.id.clone(),
            title: item.title.clone(),
            target: ProviderRef {
                provider: mapping.provider.clone(),
                package_id: mapping.package_id.clone(),
                source: mapping.source.clone(),
                scope: mapping.scope,
            },
            target_version: resolution.target_version.clone(),
            current_version: observed.installed.as_ref().and_then(|i| i.version.clone()),
            state_token,
            catalog_revision: catalog.revision.clone(),
            estimated_download_bytes: resolution.estimated_download_bytes,
            requires_elevation: resolution.requires_elevation,
            install_path: resolution.install_path.clone(),
            created_at_ms: now,
            expires_at_ms: now + self.plan_ttl_ms,
            mapping: mapping.clone(),
            resolution,
        };
        self.store.put_plan(&plan)?;
        Ok(plan)
    }

    fn state_token(
        &self,
        provider: &str,
        package_id: &str,
        scope: Scope,
        observed: &provider::Observation,
        catalog: &Catalog,
    ) -> String {
        // A provider fingerprint need not encode ownership (or even version).
        let identity = observed.installed.as_ref().map(|entry| {
            (&entry.package, entry.ownership, &entry.version)
        });
        let identity = serde_json::to_string(&identity).expect("serializable installed identity");
        digest(&[provider, package_id, scope.as_str(), &observed.state_token, &identity, &catalog::catalog_digest(catalog)])
    }

    /// Enqueue a task for a preview. The same idempotency key yields one
    /// logical task; a stale preview is rejected before the host manager runs.
    pub fn submit(&self, plan_id: &str, idempotency_key: Option<&str>, drive: bool) -> Result<SubmitReceipt> {
        self.submit_with_progress(plan_id, idempotency_key, drive, &mut |_| {})
    }

    pub fn submit_with_progress(
        &self,
        plan_id: &str,
        idempotency_key: Option<&str>,
        drive: bool,
        progress: &mut dyn FnMut(InstallProgress),
    ) -> Result<SubmitReceipt> {
        let created = {
            let _lock = ProfileLock::acquire(&self.store.lock_path(), self.lock_timeout)?;
            self.store.prune_plans(self.plan_ttl_ms);
            let mut file = self.store.load()?;
            let key = idempotency_key.filter(|k| !k.is_empty());
            // The preview is one-shot, so a repeat with the same key names a
            // fresh plan; what must match is the operation it describes.
            let requested = self.store.peek_plan(plan_id)?.map(|p| (p.op, p.id.clone()));
            if let Some(existing_id) = key.and_then(|k| file.idempotency.get(k).cloned()) {
                let task = file.tasks.iter().map(|r| &r.task).find(|t| t.task_id == existing_id).ok_or_else(|| {
                    InstallError::new(
                        Code::CorruptState,
                        format!("idempotency key `{existing_id}` points at a missing task"),
                    )
                })?;
                if requested.as_ref().is_some_and(|(op, id)| (task.op, &task.id) != (*op, id)) {
                    return Err(InstallError::new(
                        Code::IdempotencyConflict,
                        format!("idempotency key was already used by {} `{}`", task.op.as_str(), task.id),
                    ));
                }
                SubmitReceipt {
                    schema_version: SCHEMA_VERSION,
                    interface: Interface,
                    task_id: task.task_id.clone(),
                    status: SubmitStatus::Existing,
                    state: Some(task.state),
                }
            } else {
                let plan = self
                    .store
                    .take_plan(plan_id)?
                    .ok_or_else(|| InstallError::new(Code::PlanUnknown, format!("no preview `{plan_id}`; run plan again")))?;
                if now_ms() > plan.expires_at_ms {
                    return Err(InstallError::new(
                        Code::PlanExpired,
                        format!("preview `{plan_id}` expired; run plan again"),
                    ));
                }
                let provider = self.provider_for(&plan.mapping)?;
                let observed = provider.observe(&plan.mapping)?;
                // Bind the re-check to the catalog the plan was made from.
                let catalog = self.catalog_for(Some(&plan.id))?;
                if catalog.revision != plan.catalog_revision {
                    return Err(InstallError::new(
                        Code::StateChanged,
                        format!("the catalog changed since preview `{plan_id}`; run plan again"),
                    ));
                }
                let token = self.state_token(
                    provider.id(),
                    &plan.mapping.package_id,
                    plan.mapping.scope,
                    &observed,
                    &catalog,
                );
                if token != plan.state_token {
                    return Err(InstallError::new(
                        Code::StateChanged,
                        format!("the state of `{}` changed since preview `{plan_id}`; run plan again", plan.id),
                    ));
                }
                let task_state_token = if plan.op == Op::Install {
                    provider.prepare_install(&plan.resolution)?;
                    let after_prepare = provider.observe(&plan.mapping)?;
                    self.state_token(
                        provider.id(),
                        &plan.mapping.package_id,
                        plan.mapping.scope,
                        &after_prepare,
                        &catalog,
                    )
                } else {
                    plan.state_token.clone()
                };
                let now = now_ms();
                let task_id = new_id("job");
                let task = Task {
                    schema_version: SCHEMA_VERSION,
                    interface: Interface,
                    task_id: task_id.clone(),
                    idempotency_key: key.map(str::to_string),
                    plan_id: plan.plan_id.clone(),
                    op: plan.op,
                    id: plan.id.clone(),
                    title: plan.title.clone(),
                    target: plan.target.clone(),
                    state: TaskState::Queued,
                    target_version: plan.target_version.clone().filter(|_| plan.target.provider == provider::pacs::PROVIDER),
                    created_at_ms: now,
                    updated_at_ms: now,
                    attempts: 0,
                    state_token: Some(task_state_token),
                    before: None,
                    after: None,
                    outcome: None,
                    progress: None,
                    failure: None,
                    recovered: false,
                    events: vec![TaskEvent { at_ms: now, state: TaskState::Queued, note: None }],
                };
                if let Some(k) = key {
                    file.idempotency.insert(k.to_string(), task_id.clone());
                }
                file.tasks.push(TaskRecord { task, mapping: plan.mapping.clone(), resolution: plan.resolution.clone() });
                self.store.save(&file)?;
                SubmitReceipt {
                    schema_version: SCHEMA_VERSION,
                    interface: Interface,
                    task_id,
                    status: SubmitStatus::Created,
                    state: Some(TaskState::Queued),
                }
            }
        };
        if drive {
            let task_id = created.task_id.clone();
            let result = self.drive_observed(&mut |task, event| {
                if task.task_id == task_id {
                    progress(event);
                }
            });
            return settle_created(created, result);
        }
        Ok(created)
    }

    pub fn task(&self, task_id: &str) -> Result<Task> {
        self.store.load()?.tasks.into_iter().map(|r| r.task).find(|t| t.task_id == task_id).ok_or_else(|| {
            InstallError::new(Code::TaskUnknown, format!("no task `{task_id}`"))
        })
    }

    pub fn tasks(&self) -> Result<TaskList> {
        let file = self.store.load()?;
        Ok(TaskList {
            schema_version: SCHEMA_VERSION,
            interface: Interface,
            tasks: file.tasks.into_iter().map(|r| r.task).collect(),
            driving: self.is_driving(),
        })
    }

    /// Whether a worker currently holds the profile lock.
    pub fn is_driving(&self) -> bool {
        match ProfileLock::acquire(&self.store.lock_path(), Duration::ZERO) {
            Ok(_held) => false,
            Err(e) => e.code == Code::ProfileBusy,
        }
    }

    /// Run queued tasks to completion, one at a time, under the profile lock.
    /// A caller may hold the lock for a long time: other processes wait up to
    /// `lock_timeout` and then get `ProfileBusy`.
    pub fn drive(&self) -> Result<TaskList> {
        self.drive_observed(&mut |_, _| {})
    }

    pub fn drive_observed(&self, progress: &mut dyn FnMut(&Task, InstallProgress)) -> Result<TaskList> {
        let _lock = ProfileLock::acquire(&self.store.lock_path(), self.lock_timeout)?;
        let mut file = self.store.load()?;
        self.recover(&mut file)?;
        self.store.save(&file)?;
        while let Some(index) = file.tasks.iter().position(|r| r.task.state == TaskState::Queued) {
            self.run_task(&mut file, index, progress)?;
            self.store.save(&file)?;
        }
        Ok(TaskList {
            schema_version: SCHEMA_VERSION,
            interface: Interface,
            tasks: file.tasks.into_iter().map(|r| r.task).collect(),
            driving: true,
        })
    }

    /// Tasks left in flight by a process that stopped are settled from actual
    /// state: committed work becomes success, anything else a retryable
    /// interruption.
    fn recover(&self, file: &mut StoreFile) -> Result<()> {
        let indexes: Vec<usize> = file
            .tasks
            .iter()
            .enumerate()
            .filter(|(_, r)| r.task.state.is_in_flight())
            .map(|(i, _)| i)
            .collect();
        for index in indexes {
            let record = &file.tasks[index];
            let mapping = record.mapping.clone();
            let snapshot = record.task.clone();
            let provider = match self.provider_for(&mapping) {
                Ok(p) => p,
                Err(e) => {
                    let failure = Failure { code: e.code, message: format!("cannot reconcile: {}", e.message), retryable: true };
                    self.settle(&mut file.tasks[index].task, TaskState::Interrupted, Some(failure), None);
                    continue;
                }
            };
            // After a possible external write the inventory token must
            // change. Compare only the durable destination before read-back.
            if !provider.matches_destination(&record.resolution)? {
                let task = &mut file.tasks[index].task;
                task.recovered = true;
                self.settle(
                    task,
                    TaskState::Interrupted,
                    Some(Failure {
                        code: Code::Interrupted,
                        message: "cannot reconcile a different or unverified profile".into(),
                        retryable: true,
                    }),
                    None,
                );
                continue;
            }
            let observed = provider.observe(&mapping)?;
            let planned_version = record.resolution.target_version.clone();
            let task = &mut file.tasks[index].task;
            task.recovered = true;
            task.after = observed.installed.clone();
            // A persisted failure must never become success. If the update
            // outcome was lost, mere continued presence is not proof of a write.
            let committed = match &snapshot.outcome {
                Some(outcome) => outcome.exit_code == Some(0),
                None if snapshot.op == Op::Update => {
                    match (&snapshot.before, &observed.installed) {
                        // A different installed version can come from a third party.
                        // An unpinned upgrade (notably nix profile upgrade) is ambiguous.
                        (Some(old), Some(new)) => {
                            old.package == new.package
                                && new.version == planned_version
                                && matches!((&old.version, &new.version), (Some(a), Some(b)) if a != b)
                        }
                        _ => false,
                    }
                }
                None => true,
            };
            if snapshot.state != TaskState::Preparing && committed && provider.desired_met(&snapshot, &observed) {
                task.failure = None;
                self.event(task, TaskState::Succeeded, Some("recovered from actual state".into()));
                Self::claim_managed(task);
            } else {
                let failure = Failure {
                    code: Code::Interrupted,
                    message: "the previous attempt stopped before its result was known; run plan again".into(),
                    retryable: true,
                };
                task.state = TaskState::Interrupted;
                self.event(task, TaskState::Interrupted, None);
                task.failure = Some(failure);
            }
        }
        Ok(())
    }

    fn event(&self, task: &mut Task, state: TaskState, note: Option<String>) {
        task.state = state;
        task.updated_at_ms = now_ms();
        task.events.push(TaskEvent { at_ms: task.updated_at_ms, state, note });
    }

    fn settle(&self, task: &mut Task, state: TaskState, failure: Option<Failure>, note: Option<String>) {
        task.failure = failure;
        self.event(task, state, note);
    }

    fn run_task(&self, file: &mut StoreFile, index: usize, progress: &mut dyn FnMut(&Task, InstallProgress)) -> Result<()> {
        let (mapping, resolution) = (file.tasks[index].mapping.clone(), file.tasks[index].resolution.clone());
        let task = &mut file.tasks[index].task;
        let provider = match self.provider_for(&mapping) {
            Ok(p) => p,
            Err(e) => {
                self.settle(task, TaskState::Failed, Some(Failure { code: e.code, message: e.message, retryable: false }), None);
                return Ok(());
            }
        };
        task.attempts += 1;
        task.failure = None;
        task.recovered = false;
        self.event(task, TaskState::Preparing, None);
        // The profile lock now protects the actual write, possibly long
        // after submission. Never apply a stored resolution to a new target.
        let checked = provider.observe(&mapping).and_then(|obs| {
            let catalog = self.catalog_for(Some(&task.id))?;
            let token = self.state_token(provider.id(), &mapping.package_id, mapping.scope, &obs, &catalog);
            let writable = match (task.op, &obs.installed) {
                (Op::Install, None) => true,
                (Op::Update | Op::Uninstall, Some(entry)) => self.owns(entry)?,
                _ => false,
            };
            if task.state_token.as_ref() != Some(&token)
                || !provider.matches_destination(&resolution)?
                || !writable
            {
                return Err(InstallError::new(Code::StateChanged, "queued target changed; run plan again"));
            }
            Ok(obs)
        });
        match checked {
            Ok(obs) => task.before = obs.installed,
            Err(e) => {
                self.settle(
                    task,
                    TaskState::Failed,
                    Some(Failure { code: e.code, message: e.message, retryable: true }),
                    Some("pre-write validation failed".into()),
                );
                return Ok(());
            }
        }
        self.event(task, TaskState::Running, None);
        // Write-ahead boundary. On a failed save no external call is made.
        self.store.save(file)?;
        let snapshot = file.tasks[index].task.clone();
        match provider.execute_with_progress(&snapshot, &resolution, &mut |event| progress(&snapshot, event)) {
            Ok(outcome) => file.tasks[index].task.outcome = Some(outcome),
            Err(e) => {
                let task = &mut file.tasks[index].task;
                self.settle(
                    task,
                    TaskState::Failed,
                    Some(Failure { code: e.code, message: e.message, retryable: true }),
                    Some(if snapshot.target.provider == provider::pacs::PROVIDER {
                        "AutoPacs installation failed"
                    } else {
                        "the host manager could not run"
                    }.into()),
                );
                return Ok(());
            }
        }
        self.event(&mut file.tasks[index].task, TaskState::Reconciling, None);
        self.store.save(file)?;
        // Success is declared from the read-back only.
        let snapshot = file.tasks[index].task.clone();
        let observed = match provider.observe(&mapping) {
            Ok(obs) => obs,
            Err(e) => {
                let task = &mut file.tasks[index].task;
                self.settle(
                    task,
                    TaskState::Failed,
                    Some(Failure {
                        code: e.code,
                        message: format!("cannot read back the result: {}", e.message),
                        retryable: true,
                    }),
                    None,
                );
                return Ok(());
            }
        };
        file.tasks[index].task.after = observed.installed.clone();
        let exit_ok = snapshot.outcome.as_ref().is_some_and(|o| o.exit_code == Some(0));
        let task = &mut file.tasks[index].task;
        if exit_ok && provider.desired_met(&snapshot, &observed) {
            self.settle(task, TaskState::Succeeded, None, None);
            Self::claim_managed(task);
        } else {
            let exit = snapshot.outcome.as_ref().and_then(|o| o.exit_code);
            self.settle(
                task,
                TaskState::Failed,
                Some(Failure {
                    code: Code::ProviderFailed,
                    message: match exit {
                        Some(code) => format!("the host manager exited with {code}; actual state was read back"),
                        None => "the host manager did not report an exit code; actual state was read back".into(),
                    },
                    retryable: true,
                }),
                None,
            );
        }
        Ok(())
    }

    /// The host manager cannot tell who installed an entry, so a read-back says
    /// `external`. A task that succeeded is this core's own record, so its stored
    /// snapshot says `managed` the way the inventory does.
    fn claim_managed(task: &mut Task) {
        if task.op == Op::Uninstall {
            return;
        }
        if let Some(after) = task.after.as_mut() {
            let same_package = after.package.provider == task.target.provider && after.package.package_id == task.target.package_id;
            if after.ownership == Ownership::External && after.package.scope == Scope::User && same_package {
                after.ownership = Ownership::Managed;
            }
        }
    }

    /// The request a retry must be planned from: the same intent, a fresh
    /// preview. An old operation is never replayed blindly. Only a failed or
    /// interrupted task whose failure is marked retryable can be re-planned.
    pub fn retry_request(&self, task_id: &str) -> Result<PlanRequest> {
        let task = self.task(task_id)?;
        let retryable = matches!(task.state, TaskState::Failed | TaskState::Interrupted)
            && task.failure.as_ref().is_some_and(|failure| failure.retryable);
        if !retryable {
            let state = serde_json::to_value(task.state)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_else(|| format!("{:?}", task.state));
            return Err(InstallError::new(
                Code::UnsupportedAction,
                format!(
                    "task `{task_id}` in state `{state}` is not retryable; create a new plan instead"
                ),
            ));
        }
        Ok(PlanRequest { op: task.op, id: task.id, scope: Some(task.target.scope) })
    }

    /// Launch an installed managed AutoPacs application using its verified receipt entrypoint.
    pub fn launch(&self, id: &str) -> Result<LaunchReceipt> {
        let trimmed = id.trim();
        if trimmed.is_empty() {
            return Err(InstallError::new(Code::InvalidArgument, "application ID must not be empty"));
        }
        let inv = self.inventory()?;
        let Some(entry) = inv.entries.into_iter().find(|e| {
            e.package.provider == provider::pacs::PROVIDER
                && e.ownership == Ownership::Managed
                && (e.catalog_id.as_deref() == Some(trimmed) || e.package.package_id == trimmed)
        }) else {
            return Err(InstallError::new(
                Code::UnknownId,
                format!("managed AutoPacs app `{trimmed}` is not installed"),
            ));
        };
        let install_path = entry.install_path.ok_or_else(|| {
            InstallError::new(
                Code::CorruptState,
                format!("managed AutoPacs app `{trimmed}` has no install_path"),
            )
        })?;
        let (exe, entrypoint) =
            provider::pacs::verified_launch_target(&install_path, &entry.package.package_id)?;
        let child = std::process::Command::new(&exe)
            .current_dir(&install_path)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|e| {
                InstallError::new(
                    Code::ProviderFailed,
                    format!("failed to launch `{}`: {e}", exe.display()),
                )
            })?;
        Ok(LaunchReceipt {
            schema_version: SCHEMA_VERSION,
            interface: Interface,
            id: entry.catalog_id.unwrap_or_else(|| entry.package.package_id.clone()),
            package_id: entry.package.package_id,
            provider: entry.package.provider,
            version: entry.version,
            install_path,
            entrypoint,
            pid: child.id(),
        })
    }

    /// Roll back a managed AutoPacs application to its recorded previous version.
    pub fn rollback(&self, id: &str) -> Result<RollbackReceipt> {
        let trimmed = id.trim();
        if trimmed.is_empty() {
            return Err(InstallError::new(
                Code::InvalidArgument,
                "application ID must not be empty",
            ));
        }
        let _lock = ProfileLock::acquire(&self.store.lock_path(), self.lock_timeout)?;
        let inv = self.inventory()?;
        let Some(entry) = inv.entries.into_iter().find(|e| {
            e.package.provider == provider::pacs::PROVIDER
                && e.ownership == Ownership::Managed
                && (e.catalog_id.as_deref() == Some(trimmed) || e.package.package_id == trimmed)
        }) else {
            return Err(InstallError::new(
                Code::UnknownId,
                format!("managed AutoPacs app `{trimmed}` is not installed"),
            ));
        };
        provider::pacs::rollback(&self.store.dir, &entry.package.package_id)
    }
}
