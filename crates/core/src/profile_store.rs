//! Non-secret connection profile persistence.
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::Mutex,
};

use crate::model::{ConnectionProfile, ProfileId};

pub trait ProfileStore: Send + Sync {
    fn load(&self) -> Result<Vec<ConnectionProfile>, String>;
    fn save(&self, profile: &ConnectionProfile) -> Result<(), String>;
    fn delete(&self, id: ProfileId) -> Result<bool, String>;
}

#[derive(Default)]
pub struct MemoryProfileStore(Mutex<Vec<ConnectionProfile>>);
impl ProfileStore for MemoryProfileStore {
    fn load(&self) -> Result<Vec<ConnectionProfile>, String> {
        self.0.lock().map(|v| v.clone()).map_err(|e| e.to_string())
    }
    fn save(&self, profile: &ConnectionProfile) -> Result<(), String> {
        let mut profiles = self.0.lock().map_err(|e| e.to_string())?;
        if let Some(old) = profiles.iter_mut().find(|p| p.id == profile.id) {
            *old = profile.clone();
        } else {
            profiles.push(profile.clone());
        }
        Ok(())
    }
    fn delete(&self, id: ProfileId) -> Result<bool, String> {
        let mut profiles = self.0.lock().map_err(|e| e.to_string())?;
        let n = profiles.len();
        profiles.retain(|p| p.id != id);
        Ok(n != profiles.len())
    }
}

pub struct JsonProfileStore {
    path: PathBuf,
    lock: Mutex<()>,
}
impl JsonProfileStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            lock: Mutex::new(()),
        }
    }
    pub fn in_app_config_dir(app_name: &str) -> Result<Self, String> {
        let base =
            config_dir().ok_or_else(|| "could not determine OS config directory".to_owned())?;
        Ok(Self::new(base.join(app_name).join("profiles.json")))
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
    fn read_unlocked(&self) -> Result<Vec<ConnectionProfile>, String> {
        match fs::read(&self.path) {
            Ok(bytes) => {
                serde_json::from_slice(&bytes).map_err(|e| format!("invalid profile store: {e}"))
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(e.to_string()),
        }
    }
    fn write_unlocked(&self, profiles: &[ConnectionProfile]) -> Result<(), String> {
        let parent = self
            .path
            .parent()
            .ok_or_else(|| "profile path has no parent directory".to_owned())?;
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        let bytes = serde_json::to_vec_pretty(profiles).map_err(|e| e.to_string())?;
        let temp = self.path.with_extension(format!(
            "tmp-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        let result = (|| {
            use std::io::Write;
            let mut file = fs::File::create(&temp).map_err(|e| e.to_string())?;
            file.write_all(&bytes).map_err(|e| e.to_string())?;
            file.sync_all().map_err(|e| e.to_string())?;
            replace_file(&temp, &self.path)?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(temp);
        }
        result
    }
}

#[cfg(not(windows))]
fn replace_file(from: &Path, to: &Path) -> Result<(), String> {
    fs::rename(from, to).map_err(|e| e.to_string())
}
#[cfg(windows)]
fn replace_file(from: &Path, to: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    let from: Vec<u16> = from.as_os_str().encode_wide().chain(Some(0)).collect();
    let to: Vec<u16> = to.as_os_str().encode_wide().chain(Some(0)).collect();
    // MoveFileExW provides same-volume replace-existing semantics, preserving
    // the atomic rename boundary while supporting an existing destination.
    let ok = unsafe {
        windows_sys::Win32::Storage::FileSystem::MoveFileExW(
            from.as_ptr(),
            to.as_ptr(),
            windows_sys::Win32::Storage::FileSystem::MOVEFILE_REPLACE_EXISTING
                | windows_sys::Win32::Storage::FileSystem::MOVEFILE_WRITE_THROUGH,
        )
    };
    if ok == 0 {
        Err(io::Error::last_os_error().to_string())
    } else {
        Ok(())
    }
}
impl ProfileStore for JsonProfileStore {
    fn load(&self) -> Result<Vec<ConnectionProfile>, String> {
        let _guard = self.lock.lock().map_err(|e| e.to_string())?;
        self.read_unlocked()
    }
    fn save(&self, profile: &ConnectionProfile) -> Result<(), String> {
        let _guard = self.lock.lock().map_err(|e| e.to_string())?;
        let mut profiles = self.read_unlocked()?;
        if let Some(old) = profiles.iter_mut().find(|p| p.id == profile.id) {
            *old = profile.clone();
        } else {
            profiles.push(profile.clone());
        }
        self.write_unlocked(&profiles)
    }
    fn delete(&self, id: ProfileId) -> Result<bool, String> {
        let _guard = self.lock.lock().map_err(|e| e.to_string())?;
        let mut profiles = self.read_unlocked()?;
        let n = profiles.len();
        profiles.retain(|p| p.id != id);
        if n != profiles.len() {
            self.write_unlocked(&profiles)?;
        }
        Ok(n != profiles.len())
    }
}

fn config_dir() -> Option<PathBuf> {
    if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .map(|p| p.join("Library/Application Support"))
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME")
                    .map(PathBuf::from)
                    .map(|p| p.join(".config"))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Authentication, Protocol};
    #[test]
    fn persists_credential_ids_but_no_secret_payload() {
        let dir = tempfile::tempdir().unwrap();
        let store = JsonProfileStore::new(dir.path().join("profiles.json"));
        let mut profile = ConnectionProfile::new("test", Protocol::Ftp, "example.test");
        profile.authentication = Some(Authentication::Password {
            credential_id: "vault://credential/1".into(),
        });
        store.save(&profile).unwrap();
        let text = fs::read_to_string(store.path()).unwrap();
        assert!(text.contains("vault://credential/1"));
        assert!(!text.contains("secret-value"));
        assert_eq!(store.load().unwrap(), vec![profile]);
        let mut updated = store.load().unwrap().remove(0);
        updated.name = "updated".into();
        store.save(&updated).unwrap();
        assert_eq!(store.load().unwrap(), vec![updated]);
    }
}
