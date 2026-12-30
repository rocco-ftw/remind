use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use anyhow::{anyhow, bail, Context, Result};
use chrono::Local;
use fs2::FileExt;

use crate::model::{Db, Reminder, DB_VERSION};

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

    /// Move the data file aside (millis-unique backup name), record a
    /// notice, and start from an empty Db.
    fn move_corrupt_aside(&self, reason: &str) -> Result<Db> {
        let now = Local::now();
        let ts = format!("{}-{}", now.format("%Y%m%d%H%M%S"), now.timestamp_millis());
        let backup = self.path.with_extension(format!("json.corrupt-{ts}"));
        fs::rename(&self.path, &backup)
            .with_context(|| format!("{reason} and cannot be moved aside"))?;
        let msg = format!("{reason}; moved to {} and started empty", backup.display());
        log::error!("{msg}");
        *crate::util::lock_or_recover(&self.notice) = Some(msg);
        Ok(Db::default())
    }

    fn load(&self) -> Result<Db> {
        if !self.path.exists() {
            return Ok(Db::default());
        }
        let text = match fs::read_to_string(&self.path) {
            Ok(t) => t,
            // Invalid UTF-8 is corruption too: move aside and start empty,
            // like unparsable JSON, instead of erroring on every load.
            Err(e) if e.kind() == std::io::ErrorKind::InvalidData => {
                return self.move_corrupt_aside("data file is not valid UTF-8");
            }
            Err(e) => {
                return Err(e).with_context(|| format!("cannot read {}", self.path.display()))
            }
        };
        if text.trim().is_empty() {
            return self.move_corrupt_aside("data file was empty");
        }
        match serde_json::from_str::<Db>(&text) {
            Ok(mut db) => {
                // A future version errors here and propagates: the
                // file is left untouched for a newer binary.
                db.migrate()?;
                match db.dedupe_ids() {
                    Ok(()) => Ok(db),
                    // e.g. duplicate ids with the u64 id space
                    // exhausted: treat like corruption instead of an
                    // error on every load.
                    Err(e) => self.move_corrupt_aside(&format!(
                        "data file could not be repaired (duplicate ids: {e})"
                    )),
                }
            }
            Err(e) => {
                // Salvage: decode reminders one by one so a single
                // bad record does not nuke the whole database.
                let value = serde_json::from_str::<serde_json::Value>(&text);
                if let Ok(v) = &value {
                    if let Some(ver) = v.get("version").and_then(|x| x.as_u64()) {
                        if ver > DB_VERSION as u64 {
                            bail!(
                                "data file version {ver} is newer than supported version {DB_VERSION}; refusing to downgrade"
                            );
                        }
                    }
                }
                let salvaged = value.ok().and_then(|v| {
                    let obj = v.as_object()?;
                    let arr = obj.get("reminders")?.as_array()?;
                    let mut reminders = Vec::new();
                    let mut skipped = 0usize;
                    for item in arr {
                        match serde_json::from_value::<Reminder>(item.clone()) {
                            Ok(r) => reminders.push(r),
                            Err(_) => skipped += 1,
                        }
                    }
                    Some((
                        Db {
                            version: obj.get("version").and_then(|x| x.as_u64()).unwrap_or(0)
                                as u32,
                            next_id: obj.get("next_id").and_then(|x| x.as_u64()).unwrap_or(0),
                            reminders,
                        },
                        skipped,
                    ))
                });
                match salvaged {
                    Some((mut db, skipped)) => {
                        db.migrate()?;
                        match db.dedupe_ids() {
                            Ok(()) => {
                                if skipped > 0 {
                                    let msg = format!(
                                        "skipped {skipped} invalid reminder(s) in data file; kept the rest"
                                    );
                                    log::warn!("{msg}");
                                    *crate::util::lock_or_recover(&self.notice) = Some(msg);
                                }
                                Ok(db)
                            }
                            Err(de) => self.move_corrupt_aside(&format!(
                                "data file could not be repaired (duplicate ids: {de})"
                            )),
                        }
                    }
                    None => self.move_corrupt_aside(&format!("data file corrupt ({e})")),
                }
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

    /// Writes the current store as pretty JSON to `dest` (export/backup).
    /// Atomic via temp file + rename, like `save`: a crash mid-export or
    /// exporting onto the live data path can never truncate the target.
    pub fn export_to(&self, dest: &std::path::Path) -> Result<()> {
        let json =
            self.read(|db| serde_json::to_string_pretty(db).context("cannot serialize data"))?;
        if let Some(parent) = dest.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)
                    .with_context(|| format!("cannot create dir {}", parent.display()))?;
            }
        }
        let tmp = dest.with_extension("tmp");
        let result = (|| {
            let mut f =
                File::create(&tmp).with_context(|| format!("cannot create {}", tmp.display()))?;
            f.write_all(json.as_bytes())
                .with_context(|| format!("cannot write {}", tmp.display()))?;
            f.sync_all().context("cannot flush backup file")?;
            drop(f);
            fs::rename(&tmp, dest).with_context(|| format!("cannot replace {}", dest.display()))
        })();
        if result.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        result
    }

    /// Replaces the store with the backup at `src_path`. The previous
    /// store is kept aside as `<name>.pre-import-<timestamp>` first, and
    /// the import file goes through the same load/salvage rules as the
    /// live store (a future-version file is refused untouched).
    ///
    /// A missing, empty or corrupt import is REFUSED: `load()` returns an
    /// empty Db in all three cases, so importing one would silently wipe
    /// the live store. The backup is also parsed under the live lock, so
    /// a concurrent writer cannot be overwritten mid-import.
    pub fn import_from(&self, src_path: &std::path::Path) -> Result<usize> {
        // Hold the live lock for the whole import: validate, parse, set
        // the live file aside, and save, with no window for a concurrent
        // writer to be overwritten.
        let _lock = self.open_lock()?;
        if !src_path.exists() {
            bail!("backup file {} does not exist", src_path.display());
        }
        let text = fs::read_to_string(src_path)
            .with_context(|| format!("cannot read backup {}", src_path.display()))?
            .trim()
            .to_string();
        if text.is_empty() {
            bail!("backup file {} is empty", src_path.display());
        }
        // Parse + salvage via a throwaway store over the import file. The
        // throwaway's load moves a corrupt file aside and returns an empty
        // Db; detect that (file gone after load) and refuse. A valid
        // backup with zero reminders stays in place and is legitimate.
        let other = Store::new(src_path.to_path_buf());
        let imported = other.load()?;
        if !src_path.exists() {
            bail!(
                "backup file {} is corrupt and cannot be imported",
                src_path.display()
            );
        }
        let count = imported.reminders.len();
        if self.path.exists() {
            let ts = Local::now().format("%Y%m%d%H%M%S");
            let keep = self.path.with_extension(format!("pre-import-{ts}.json"));
            fs::rename(&self.path, &keep)
                .with_context(|| format!("cannot set aside current data to {}", keep.display()))?;
        }
        self.save(&imported)?;
        Ok(count)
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
    fn import_refuses_missing_empty_and_corrupt() {
        let dir = tempfile::tempdir().unwrap();
        let live = dir.path().join("r.json");
        fs::write(
            &live,
            r#"{"version":1,"next_id":1,"reminders":[{"id":1,"message":"keep me","due":"2030-01-01T10:00:00+00:00"}]}"#,
        )
        .unwrap();
        let store = Store::new(live.clone());

        // Missing backup.
        assert!(store.import_from(&dir.path().join("nope.json")).is_err());
        // Empty backup.
        let empty = dir.path().join("empty.json");
        fs::write(&empty, "").unwrap();
        assert!(store.import_from(&empty).is_err());
        // Corrupt backup.
        let corrupt = dir.path().join("bad.json");
        fs::write(&corrupt, "{not json").unwrap();
        assert!(store.import_from(&corrupt).is_err());

        // Live data untouched: still exactly the one reminder.
        let n = store.read(|db| Ok(db.reminders.len())).unwrap();
        assert_eq!(n, 1);
        let msg = store
            .read(|db| Ok(db.reminders[0].message.clone()))
            .unwrap();
        assert_eq!(msg, "keep me");
    }

    #[test]
    fn import_valid_backup_replaces_live() {
        let dir = tempfile::tempdir().unwrap();
        let live = dir.path().join("r.json");
        fs::write(
            &live,
            r#"{"version":1,"next_id":1,"reminders":[{"id":1,"message":"old","due":"2030-01-01T10:00:00+00:00"}]}"#,
        )
        .unwrap();
        let backup = dir.path().join("backup.json");
        fs::write(
            &backup,
            r#"{"version":1,"next_id":3,"reminders":[{"id":2,"message":"new","due":"2030-02-02T10:00:00+00:00"}]}"#,
        )
        .unwrap();
        let store = Store::new(live);
        let count = store.import_from(&backup).unwrap();
        assert_eq!(count, 1);
        let msg = store
            .read(|db| Ok(db.reminders[0].message.clone()))
            .unwrap();
        assert_eq!(msg, "new");
    }

    #[test]
    fn invalid_utf8_is_moved_aside() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("r.json");
        let mut bytes = b"{\"version\":1,\"reminders\":[]}".to_vec();
        bytes.push(0xff);
        fs::write(&p, &bytes).unwrap();
        let store = Store::new(p.clone());
        // Must not error forever: salvage path moves it aside, empty Db.
        let n = store.read(|db| Ok(db.reminders.len())).unwrap();
        assert_eq!(n, 0);
        assert!(store.take_notice().is_some());
        // Second load works (file is gone now, fresh empty store).
        let n2 = store.read(|db| Ok(db.reminders.len())).unwrap();
        assert_eq!(n2, 0);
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
