use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use anyhow::{anyhow, Context, Result};
use chrono::Local;
use fs2::FileExt;

use crate::model::Db;

pub fn default_data_path() -> Result<PathBuf> {
    let d =
        crate::util::project_dirs().ok_or_else(|| anyhow!("cannot determine a data directory"))?;
    Ok(d.data_dir().join("reminders.json"))
}

#[derive(Debug, Clone)]
pub struct Store {
    pub path: PathBuf,
    notice: Arc<Mutex<Option<String>>>,
}

impl Store {
    pub fn new(path: PathBuf) -> Self {
        Store {
            path,
            notice: Arc::new(Mutex::new(None)),
        }
    }

    /// Set when a corrupt data file was moved aside. Taken once.
    pub fn take_notice(&self) -> Option<String> {
        crate::util::lock_or_recover(&self.notice).take()
    }

    fn open_lock(&self) -> Result<File> {
        if let Some(p) = self.path.parent() {
            fs::create_dir_all(p)
                .with_context(|| format!("cannot create data dir {}", p.display()))?;
        }
        let lp = self.path.with_extension("lock");
        let f = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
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
                db.dedupe_ids()?;
                Ok(db)
            }
            Err(e) => {
                let ts = Local::now().format("%Y%m%d%H%M%S");
                let backup = self.path.with_extension(format!("json.corrupt-{ts}"));
                fs::rename(&self.path, &backup).with_context(|| {
                    format!("data file corrupt ({e}) and cannot be moved aside")
                })?;
                let msg = format!(
                    "data file was corrupt ({e}); moved to {} and started empty",
                    backup.display()
                );
                log::error!("{msg}");
                *crate::util::lock_or_recover(&self.notice) = Some(msg);
                Ok(Db::default())
            }
        }
    }

    fn save(&self, db: &Db) -> Result<()> {
        let tmp = self.path.with_extension("tmp");
        let json = serde_json::to_string_pretty(db).context("cannot serialize data")?;
        let result = (|| {
            let mut f =
                File::create(&tmp).with_context(|| format!("cannot create {}", tmp.display()))?;
            f.write_all(json.as_bytes())
                .with_context(|| format!("cannot write {}", tmp.display()))?;
            f.sync_all().context("cannot flush data file")?;
            drop(f);
            fs::rename(&tmp, &self.path)
                .with_context(|| format!("cannot replace {}", self.path.display()))
        })();
        if result.is_err() {
            // Don't leave a stale temp file behind on failure.
            let _ = fs::remove_file(&tmp);
        }
        result
    }

    /// Takes the lock file and loads the database under it. The lock guard
    /// must stay alive for the whole read/modify.
    fn locked_db(&self) -> Result<(File, Db)> {
        let lock = self.open_lock()?;
        Ok((lock, self.load()?))
    }

    pub fn modify<T>(&self, f: impl FnOnce(&mut Db) -> Result<T>) -> Result<T> {
        let (_lock, mut db) = self.locked_db()?;
        let out = f(&mut db)?;
        self.save(&db)?;
        Ok(out)
    }

    pub fn read<T>(&self, f: impl FnOnce(&Db) -> Result<T>) -> Result<T> {
        let (_lock, db) = self.locked_db()?;
        f(&db)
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
                s.modify(|db| {
                    db.add(
                        &format!("t{i}"),
                        now + Duration::hours(1),
                        None,
                        vec![],
                        now,
                    )
                })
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

    #[test]
    fn duplicate_ids_are_repaired() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("r.json");
        fs::write(
            &p,
            r#"{"version":1,"next_id":1,"reminders":[
                {"id":1,"message":"a","due":"2030-01-01T10:00:00+00:00"},
                {"id":1,"message":"b","due":"2030-01-02T10:00:00+00:00"}
            ]}"#,
        )
        .unwrap();
        let store = Store::new(p);
        let (ids, next_id) = store
            .read(|db| {
                let mut ids: Vec<u64> = db.reminders.iter().map(|r| r.id).collect();
                ids.sort();
                Ok((ids, db.next_id))
            })
            .unwrap();
        assert_eq!(ids, vec![1, 2]);
        assert_eq!(next_id, 2);
    }
}
