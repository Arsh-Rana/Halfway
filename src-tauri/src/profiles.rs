use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::JobControl;

pub const DEFAULT_PROFILE_ID: &str = "just-me";

#[cfg(target_os = "android")]
pub const MAX_CONCURRENT_JOBS: usize = 2;
#[cfg(not(target_os = "android"))]
pub const MAX_CONCURRENT_JOBS: usize = 4;

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn sanitize_profile_id(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(40)
        .collect();
    if cleaned.is_empty() {
        DEFAULT_PROFILE_ID.to_string()
    } else {
        cleaned
    }
}

fn normalize_lock_path(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let canonical = std::fs::canonicalize(trimmed)
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|_| trimmed.to_string());
    #[cfg(windows)]
    {
        canonical.to_lowercase()
    }
    #[cfg(not(windows))]
    {
        canonical
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfileSettings {
    pub theme: String,
    pub default_mode: String,
    pub enable_dedup: bool,
    pub use_recycle_bin: bool,
    pub auto_check_updates: bool,
}

impl Default for ProfileSettings {
    fn default() -> Self {
        Self {
            theme: "system".to_string(),
            default_mode: "Safe".to_string(),
            enable_dedup: true,
            use_recycle_bin: true,
            auto_check_updates: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecentItem {
    pub path: String,
    pub name: String,
    pub direction: String,
    pub bytes_saved: u64,
    pub timestamp_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub color: String,
    pub avatar: String,
    pub created_at_ms: u64,
    #[serde(default)]
    pub settings: ProfileSettings,
    #[serde(default)]
    pub recent_files: Vec<RecentItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfileCatalog {
    pub active_profile_id: String,
    pub profiles: Vec<Profile>,
}

impl Default for ProfileCatalog {
    fn default() -> Self {
        Self {
            active_profile_id: DEFAULT_PROFILE_ID.to_string(),
            profiles: vec![Profile {
                id: DEFAULT_PROFILE_ID.to_string(),
                name: "Just me".to_string(),
                color: "#0B6B56".to_string(),
                avatar: "J".to_string(),
                created_at_ms: now_ms(),
                settings: ProfileSettings::default(),
                recent_files: Vec::new(),
            }],
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobRecord {
    pub job_id: String,
    pub profile_id: String,
    pub direction: String,
    pub source_path: String,
    pub target_path: String,
    pub status: String,
    pub done: u64,
    pub total: u64,
    pub bytes_freed: u64,
    pub error: Option<String>,
    pub updated_at_ms: u64,
}

pub struct ProfileStore {
    root_dir: PathBuf,
    guard: Mutex<()>,
    next_id: AtomicU64,
}

impl ProfileStore {
    pub fn new(root_dir: PathBuf) -> Self {
        let _ = std::fs::create_dir_all(&root_dir);
        Self {
            root_dir,
            guard: Mutex::new(()),
            next_id: AtomicU64::new(1),
        }
    }

    pub fn profile_dir(&self, profile_id: &str) -> PathBuf {
        self.root_dir.join(sanitize_profile_id(profile_id))
    }

    pub fn profile_journals_dir(&self, profile_id: &str) -> PathBuf {
        let dir = self.profile_dir(profile_id).join("journals");
        let _ = std::fs::create_dir_all(&dir);
        dir
    }

    pub fn profile_tmp_dir(&self, profile_id: &str) -> PathBuf {
        let dir = self.profile_dir(profile_id).join("tmp");
        let _ = std::fs::create_dir_all(&dir);
        dir
    }

    pub fn profile_active_job_path(&self, profile_id: &str) -> PathBuf {
        self.profile_dir(profile_id).join("active-job.json")
    }

    pub fn cleanup_profile_temp(&self, profile_id: &str) -> Result<u64, String> {
        let tmp = self.profile_tmp_dir(profile_id);
        let mut removed = 0u64;
        if let Ok(entries) = std::fs::read_dir(&tmp) {
            for entry in entries.flatten() {
                let p = entry.path();
                let res = if p.is_dir() {
                    std::fs::remove_dir_all(&p)
                } else {
                    std::fs::remove_file(&p)
                };
                if res.is_ok() {
                    removed += 1;
                }
            }
        }
        Ok(removed)
    }

    fn catalog_path(&self) -> PathBuf {
        self.root_dir.join("profiles.json")
    }

    fn load_unlocked(&self) -> ProfileCatalog {
        let path = self.catalog_path();
        let mut catalog: ProfileCatalog = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        if catalog.profiles.is_empty() {
            catalog = ProfileCatalog::default();
        }
        if !catalog
            .profiles
            .iter()
            .any(|p| p.id == catalog.active_profile_id)
        {
            catalog.active_profile_id = catalog.profiles[0].id.clone();
        }
        catalog
    }

    fn save_unlocked(&self, catalog: &ProfileCatalog) -> Result<(), String> {
        std::fs::create_dir_all(&self.root_dir).map_err(|e| e.to_string())?;
        let path = self.catalog_path();
        let tmp = self.root_dir.join("profiles.json.tmp");
        let data = serde_json::to_vec_pretty(catalog).map_err(|e| e.to_string())?;
        std::fs::write(&tmp, &data).map_err(|e| e.to_string())?;
        if std::fs::rename(&tmp, &path).is_err() {
            std::fs::write(&path, &data).map_err(|e| e.to_string())?;
            let _ = std::fs::remove_file(&tmp);
        }
        Ok(())
    }

    pub fn get_catalog(&self) -> Result<ProfileCatalog, String> {
        let _g = self.guard.lock().unwrap_or_else(|e| e.into_inner());
        let catalog = self.load_unlocked();
        if !self.catalog_path().exists() {
            self.save_unlocked(&catalog)?;
        }
        Ok(catalog)
    }

    pub fn ensure_profile_exists(&self, profile_id: &str) -> Result<String, String> {
        let _g = self.guard.lock().unwrap_or_else(|e| e.into_inner());
        let catalog = self.load_unlocked();
        let clean = sanitize_profile_id(profile_id);
        if catalog.profiles.iter().any(|p| p.id == clean) {
            Ok(clean)
        } else {
            Err("Selected profile could not be found.".to_string())
        }
    }

    pub fn set_active_profile(&self, profile_id: &str) -> Result<ProfileCatalog, String> {
        let _g = self.guard.lock().unwrap_or_else(|e| e.into_inner());
        let mut catalog = self.load_unlocked();
        let clean = sanitize_profile_id(profile_id);
        if !catalog.profiles.iter().any(|p| p.id == clean) {
            return Err("Selected profile could not be found.".to_string());
        }
        catalog.active_profile_id = clean;
        self.save_unlocked(&catalog)?;
        Ok(catalog)
    }

    pub fn create_profile(&self, name: &str, color: &str) -> Result<ProfileCatalog, String> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err("Please enter a name for this profile.".to_string());
        }
        let _g = self.guard.lock().unwrap_or_else(|e| e.into_inner());
        let mut catalog = self.load_unlocked();
        let seq = self.next_id.fetch_add(1, Ordering::Relaxed);
        let id = format!("p-{}-{}", now_ms(), seq);
        let avatar = trimmed
            .chars()
            .next()
            .map(|c| c.to_uppercase().to_string())
            .unwrap_or_else(|| "P".to_string());
        let profile = Profile {
            id: id.clone(),
            name: trimmed.to_string(),
            color: if color.trim().is_empty() {
                "#0B6B56".to_string()
            } else {
                color.trim().to_string()
            },
            avatar,
            created_at_ms: now_ms(),
            settings: ProfileSettings::default(),
            recent_files: Vec::new(),
        };
        let _ = std::fs::create_dir_all(self.profile_dir(&id));
        catalog.profiles.push(profile);
        catalog.active_profile_id = id;
        self.save_unlocked(&catalog)?;
        Ok(catalog)
    }

    pub fn rename_profile(
        &self,
        profile_id: &str,
        new_name: &str,
    ) -> Result<ProfileCatalog, String> {
        let trimmed = new_name.trim();
        if trimmed.is_empty() {
            return Err("Please enter a name for this profile.".to_string());
        }
        let _g = self.guard.lock().unwrap_or_else(|e| e.into_inner());
        let mut catalog = self.load_unlocked();
        let clean = sanitize_profile_id(profile_id);
        let Some(p) = catalog.profiles.iter_mut().find(|p| p.id == clean) else {
            return Err("Selected profile could not be found.".to_string());
        };
        p.name = trimmed.to_string();
        p.avatar = trimmed
            .chars()
            .next()
            .map(|c| c.to_uppercase().to_string())
            .unwrap_or_else(|| "P".to_string());
        self.save_unlocked(&catalog)?;
        Ok(catalog)
    }

    pub fn delete_profile(&self, profile_id: &str) -> Result<ProfileCatalog, String> {
        let _g = self.guard.lock().unwrap_or_else(|e| e.into_inner());
        let mut catalog = self.load_unlocked();
        if catalog.profiles.len() <= 1 {
            return Err("At least one profile must stay on this device.".to_string());
        }
        let clean = sanitize_profile_id(profile_id);
        let before = catalog.profiles.len();
        catalog.profiles.retain(|p| p.id != clean);
        if catalog.profiles.len() == before {
            return Err("Selected profile could not be found.".to_string());
        }
        if catalog.active_profile_id == clean {
            catalog.active_profile_id = catalog.profiles[0].id.clone();
        }
        self.save_unlocked(&catalog)?;
        // Only removes Halfway's saved profile state/journals/tmp; never touches user files.
        let _ = std::fs::remove_dir_all(self.profile_dir(&clean));
        Ok(catalog)
    }

    pub fn update_settings(
        &self,
        profile_id: &str,
        settings: ProfileSettings,
    ) -> Result<ProfileCatalog, String> {
        let _g = self.guard.lock().unwrap_or_else(|e| e.into_inner());
        let mut catalog = self.load_unlocked();
        let clean = sanitize_profile_id(profile_id);
        let Some(p) = catalog.profiles.iter_mut().find(|p| p.id == clean) else {
            return Err("Selected profile could not be found.".to_string());
        };
        p.settings = settings;
        self.save_unlocked(&catalog)?;
        Ok(catalog)
    }

    pub fn record_recent(
        &self,
        profile_id: &str,
        item: RecentItem,
    ) -> Result<ProfileCatalog, String> {
        let _g = self.guard.lock().unwrap_or_else(|e| e.into_inner());
        let mut catalog = self.load_unlocked();
        let clean = sanitize_profile_id(profile_id);
        let Some(p) = catalog.profiles.iter_mut().find(|p| p.id == clean) else {
            return Err("Selected profile could not be found.".to_string());
        };
        p.recent_files.retain(|r| r.path != item.path);
        p.recent_files.insert(0, item);
        p.recent_files.truncate(25);
        self.save_unlocked(&catalog)?;
        Ok(catalog)
    }
}

struct ActiveJobSlot {
    profile_id: String,
    control: Arc<JobControl>,
    locked_paths: Vec<String>,
}

struct RegistryInner {
    running: HashMap<String, ActiveJobSlot>,
    active_paths: HashSet<String>,
    history: HashMap<String, JobRecord>,
}

pub struct JobRegistry {
    inner: Mutex<RegistryInner>,
    next_seq: AtomicU64,
}

impl Default for JobRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl JobRegistry {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(RegistryInner {
                running: HashMap::new(),
                active_paths: HashSet::new(),
                history: HashMap::new(),
            }),
            next_seq: AtomicU64::new(1),
        }
    }

    pub fn acquire_job(
        &self,
        profile_id: &str,
        direction: &str,
        source_path: &str,
        target_path: &str,
    ) -> Result<(String, Arc<JobControl>), String> {
        let clean_profile = sanitize_profile_id(profile_id);
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());

        if inner.running.len() >= MAX_CONCURRENT_JOBS {
            return Err(format!(
                "Too many jobs are running at once (max {}). Wait for one to finish.",
                MAX_CONCURRENT_JOBS
            ));
        }

        let mut locks = Vec::new();
        for raw in [source_path, target_path] {
            let norm = normalize_lock_path(raw);
            if !norm.is_empty() && !locks.contains(&norm) {
                if inner.active_paths.contains(&norm) {
                    return Err(
                        "Another job is already using this file or folder. Wait for it to finish."
                            .to_string(),
                    );
                }
                locks.push(norm);
            }
        }

        let seq = self.next_seq.fetch_add(1, Ordering::Relaxed);
        let job_id = format!("{}-{}-{}", clean_profile, now_ms(), seq);
        let control = Arc::new(JobControl::new());

        for l in &locks {
            inner.active_paths.insert(l.clone());
        }
        inner.running.insert(
            job_id.clone(),
            ActiveJobSlot {
                profile_id: clean_profile.clone(),
                control: control.clone(),
                locked_paths: locks,
            },
        );
        inner.history.insert(
            job_id.clone(),
            JobRecord {
                job_id: job_id.clone(),
                profile_id: clean_profile,
                direction: direction.to_string(),
                source_path: source_path.to_string(),
                target_path: target_path.to_string(),
                status: "running".to_string(),
                done: 0,
                total: 0,
                bytes_freed: 0,
                error: None,
                updated_at_ms: now_ms(),
            },
        );

        Ok((job_id, control))
    }

    pub fn authorize_job(&self, profile_id: &str, job_id: &str) -> Result<Arc<JobControl>, String> {
        let clean_profile = sanitize_profile_id(profile_id);
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let Some(slot) = inner.running.get(job_id) else {
            return Err("That job is not running.".to_string());
        };
        if slot.profile_id != clean_profile {
            return Err("That job belongs to another profile.".to_string());
        }
        Ok(slot.control.clone())
    }

    pub fn finish_job(&self, job_id: &str, status: &str, error: Option<String>) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(slot) = inner.running.remove(job_id) {
            for l in &slot.locked_paths {
                inner.active_paths.remove(l);
            }
        }
        if let Some(rec) = inner.history.get_mut(job_id) {
            rec.status = status.to_string();
            rec.error = error;
            rec.updated_at_ms = now_ms();
        }
    }

    pub fn pause_all(&self, reason: &str) {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        for slot in inner.running.values() {
            slot.control.request_pause(Some(reason.to_string()));
        }
    }

    pub fn cancel_all(&self) {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        for slot in inner.running.values() {
            slot.control.request_cancel();
        }
    }

    pub fn list_for_profile(&self, profile_id: &str) -> Vec<JobRecord> {
        let clean_profile = sanitize_profile_id(profile_id);
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let mut list: Vec<JobRecord> = inner
            .history
            .values()
            .filter(|r| r.profile_id == clean_profile)
            .cloned()
            .collect();
        list.sort_by_key(|a| std::cmp::Reverse(a.updated_at_ms));
        list.truncate(20);
        list
    }

    #[cfg(test)]
    pub fn get_job_for_profile(&self, profile_id: &str, job_id: &str) -> Result<JobRecord, String> {
        let clean_profile = sanitize_profile_id(profile_id);
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let Some(rec) = inner.history.get(job_id) else {
            return Err("Job not found.".to_string());
        };
        if rec.profile_id != clean_profile {
            return Err("That job belongs to another profile.".to_string());
        }
        Ok(rec.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_profiles_run_concurrent_jobs_with_path_locking_and_isolation() {
        let dir = std::env::temp_dir().join(format!("halfway-prof-a-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = ProfileStore::new(dir.clone());
        let cat = store.create_profile("Alice", "#0B6B56").unwrap();
        let alice_id = cat.active_profile_id.clone();
        let cat2 = store.create_profile("Bob", "#2563EB").unwrap();
        let bob_id = cat2.active_profile_id.clone();

        let registry = JobRegistry::new();
        let (alice_job, _alice_ctrl) = registry
            .acquire_job(&alice_id, "extract", "a.zip", "out_a")
            .unwrap();
        let (bob_job, _bob_ctrl) = registry
            .acquire_job(&bob_id, "compress", "src_b", "b.zip")
            .unwrap();

        // Both profiles see only their own jobs
        assert_eq!(registry.list_for_profile(&alice_id).len(), 1);
        assert_eq!(registry.list_for_profile(&alice_id)[0].job_id, alice_job);
        assert_eq!(registry.list_for_profile(&bob_id).len(), 1);
        assert_eq!(registry.list_for_profile(&bob_id)[0].job_id, bob_job);

        // Path lock prevents another job from touching the same archive/target simultaneously
        let conflict = registry.acquire_job(&bob_id, "extract", "a.zip", "out_c");
        assert!(conflict.is_err());

        registry.finish_job(&alice_job, "done", None);
        registry.finish_job(&bob_job, "done", None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cross_profile_job_access_is_rejected() {
        let registry = JobRegistry::new();
        let (alice_job, _ctrl) = registry
            .acquire_job("alice", "extract", "archive_a.zip", "dest_a")
            .unwrap();

        let err = registry.authorize_job("bob", &alice_job);
        assert!(err.is_err());
        let get_err = registry.get_job_for_profile("bob", &alice_job);
        assert!(get_err.is_err());

        assert!(registry.authorize_job("alice", &alice_job).is_ok());
        registry.finish_job(&alice_job, "cancelled", None);
    }

    #[test]
    fn crash_recovery_and_temp_cleanup_are_isolated_per_profile() {
        let dir = std::env::temp_dir().join(format!("halfway-prof-b-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = ProfileStore::new(dir.clone());
        let cat_a = store.create_profile("Alice", "#0B6B56").unwrap();
        let alice = cat_a.active_profile_id;
        let cat_b = store.create_profile("Bob", "#2563EB").unwrap();
        let bob = cat_b.active_profile_id;

        // Write unfinished active-job pointers and temp files in both profiles
        let alice_ptr = store.profile_active_job_path(&alice);
        let bob_ptr = store.profile_active_job_path(&bob);
        std::fs::write(&alice_ptr, b"{\"archive\":\"a.zip\"}").unwrap();
        std::fs::write(&bob_ptr, b"{\"archive\":\"b.zip\"}").unwrap();

        let alice_tmp = store.profile_tmp_dir(&alice).join("leftover.part");
        let bob_tmp = store.profile_tmp_dir(&bob).join("leftover.part");
        std::fs::write(&alice_tmp, b"temp-a").unwrap();
        std::fs::write(&bob_tmp, b"temp-b").unwrap();

        // Cleaning Alice's temp only touches Alice's tmp/
        let removed = store.cleanup_profile_temp(&alice).unwrap();
        assert_eq!(removed, 1);
        assert!(!alice_tmp.exists());
        assert!(bob_tmp.exists());
        assert!(alice_ptr.exists());
        assert!(bob_ptr.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
