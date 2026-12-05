use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use anyhow::{anyhow, Context, Result};
use chrono::Local;
use directories::ProjectDirs;
use fs2::FileExt;

use crate::model::Db;

pub fn default_data_path() -> Result<PathBuf> {
    let d = ProjectDirs::from("", "", "remind")
        .ok_or_else(|| anyhow!("cannot determine a data directory; pass --data-file"))?;
    Ok(d.data_dir().join("reminders.json"))
}

/// Non-blocking exclusive lock. Ok(None) means someone else holds it.
/// Keep the returned File alive for as long as you want to hold the lock.
pub fn try_lock(path: &Path) -> Result<Option<File>> {
    if let Some(p) = path.parent() {
        fs::create_dir_all(p).with_context(|| format!("cannot create {}", p.display()))?;
    }
    let f = OpenOptions::new()
        .create(true)
        .write(true)
        .open(path)
        .with_context(|| format!("cannot open lock file {}", path.display()))?;
    match f.try_lock_exclusive() {
        Ok(()) => Ok(Some(f)),
        Err(e) => {
            if e.raw_os_error() == fs2::lock_contended_error().raw_os_error() {
                Ok(None)
            } else {
                Err(e).with_context(|| format!("cannot lock {}", path.display()))
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct Store {
    pub path: PathBuf,
    notice: Arc<Mutex<Option<String>>>,
}

impl Store {
    pub fn new(path: PathBuf) -> Self {
        Store { path, notice: Arc::new(Mutex::new(None)) }
    }

    pub fn daemon_lock_path(&self) -> PathBuf {
        self.path.with_extension("daemon.lock")
    }

    pub fn gui_lock_path(&self) -> PathBuf {
        self.path.with_extension("gui.lock")
    }

    /// Set when a corrupt data file was moved aside. Taken once.
    pub fn take_notice(&self) -> Option<String> {
        self.notice.lock().unwrap_or_else(|p| p.into_inner()).take()
    }

    fn open_lock(&self) -> Result<File> {
        if let Some(p) = self.path.parent() {
            fs::create_dir_all(p).with_context(|| format!("cannot create data dir {}", p.display()))?;
        }
        let lp = self.path.with_extension("lock");
        let f = OpenOptions::new()
            .create(true)
            .write(true)
            .open(&lp)
            .with_context(|| format!("cannot open lock file {}", lp.display()))?;
        f.lock_exclusive()
            .with_context(|| format!("cannot lock {}", lp.display()))?;
        Ok(f)
    }

    fn load(&self) -> Result<Db> {
        if !self.path.exists() {
            return Ok(Db::default());
        }
        let text = fs::read_to_string(&self.path)
            .with_context(|| format!("cannot read {}", self.path.display()))?;
        if text.trim().is_empty() {
            return Ok(Db::default());
        }
        match serde_json::from_str::<Db>(&text) {
            Ok(mut db) => {
                db.migrate();
                Ok(db)
            }
            Err(e) => {
                let ts = Local::now().format("%Y%m%d%H%M%S");
                let backup = self.path.with_extension(format!("json.corrupt-{ts}"));
                fs::rename(&self.path, &backup)
                    .with_context(|| format!("data file corrupt ({e}) and cannot be moved aside"))?;
                let msg = format!(
                    "data file was corrupt ({e}); moved to {} and started empty",
                    backup.display()
                );
                log::error!("{msg}");
                *self.notice.lock().unwrap_or_else(|p| p.into_inner()) = Some(msg);
                Ok(Db::default())
            }
        }
    }

    fn save(&self, db: &Db) -> Result<()> {
        let tmp = self.path.with_extension("tmp");
        let json = serde_json::to_string_pretty(db).context("cannot serialize data")?;
        let mut f = File::create(&tmp).with_context(|| format!("cannot create {}", tmp.display()))?;
        f.write_all(json.as_bytes())
            .with_context(|| format!("cannot write {}", tmp.display()))?;
        f.sync_all().context("cannot flush data file")?;
        drop(f);
        fs::rename(&tmp, &self.path)
            .with_context(|| format!("cannot replace {}", self.path.display()))
    }

    pub fn modify<T>(&self, f: impl FnOnce(&mut Db) -> Result<T>) -> Result<T> {
        let _lock = self.open_lock()?;
        let mut db = self.load()?;
        let out = f(&mut db)?;
        self.save(&db)?;
        Ok(out)
    }

    pub fn read<T>(&self, f: impl FnOnce(&Db) -> Result<T>) -> Result<T> {
        let _lock = self.open_lock()?;
        let db = self.load()?;
        f(&db)
    }

    pub fn mtime(&self) -> Option<SystemTime> {
        fs::metadata(&self.path).and_then(|m| m.modified()).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;
    use std::thread;

    #[test]
    fn two_threads_do_not_corrupt() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().join("r.json"));
        let mut hs = vec![];
        for i in 0..8 {
            let s = store.clone();
            hs.push(thread::spawn(move || {
                let now = Local::now();
                s.modify(|db| db.add(&format!("t{i}"), now + Duration::hours(1), None, vec![], now))
                    .unwrap();
            }));
        }
        for h in hs {
            h.join().unwrap();
        }
        let (n, ids) = store
            .read(|db| {
                let mut ids: Vec<u64> = db.reminders.iter().map(|r| r.id).collect();
                ids.sort();
                ids.dedup();
                Ok((db.reminders.len(), ids.len()))
            })
            .unwrap();
        assert_eq!(n, 8);
        assert_eq!(ids, 8);
    }

    #[test]
    fn corrupt_file_is_moved_aside() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("r.json");
        fs::write(&p, "{not json").unwrap();
        let store = Store::new(p.clone());
        let n = store.read(|db| Ok(db.reminders.len())).unwrap();
        assert_eq!(n, 0);
        assert!(store.take_notice().is_some());
        let backups = fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains("corrupt"))
            .count();
        assert_eq!(backups, 1);
    }

    #[test]
    fn v01_file_migrates() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("r.json");
        fs::write(
            &p,
            r#"{"next_id":3,"reminders":[{"id":3,"message":"old","due":"2030-01-01T10:00:00+00:00","repeat_secs":null,"fired":false}]}"#,
        )
        .unwrap();
        let store = Store::new(p);
        let (v, next, has_created) = store
            .read(|db| Ok((db.version, db.next_id, db.reminders[0].created.is_some())))
            .unwrap();
        assert_eq!(v, 1);
        assert_eq!(next, 3);
        assert!(has_created);
    }
}