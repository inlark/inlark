use crate::{Res, V};
use rusqlite::{Connection, OptionalExtension, params};
use std::fs::{self, File, OpenOptions};
use std::path::{Path, PathBuf};

const DB_ERROR: &str =
    "Could not read or save the local mail profile. Your files have been preserved.";

pub(crate) struct Store {
    pub dir: PathBuf,
    db: parking_lot::ReentrantMutex<Connection>,
    _lock: File,
}

impl Store {
    pub fn open(root: &Path) -> Res<Self> {
        let dir = root.join("native-v1");
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&dir).map_err(|_| DB_ERROR)?;
        if fs::symlink_metadata(&dir)
            .map_err(|_| DB_ERROR)?
            .file_type()
            .is_symlink()
        {
            return Err("The native mail profile must be a directory.".into());
        }
        let dir = dir.canonicalize().map_err(|_| DB_ERROR)?;
        let private_file = |name| -> Res<File> {
            let path = dir.join(name);
            if fs::symlink_metadata(&path).is_ok_and(|s| !s.is_file()) {
                return Err(DB_ERROR.into());
            }
            let mut opts = OpenOptions::new();
            opts.create(true).read(true).write(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            opts.open(path).map_err(|_| DB_ERROR.into())
        };
        let lock = private_file("mail.lock")?;
        lock.try_lock()
            .map_err(|_| "Another instance is using this mail profile.")?;
        let new = !dir.join("mail.sqlite3").exists();
        drop(private_file("mail.sqlite3")?);
        let db = Connection::open(dir.join("mail.sqlite3")).map_err(|_| DB_ERROR)?;
        let version: u32 = db
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .map_err(|_| DB_ERROR)?;
        if new {
            db.execute_batch(
                "BEGIN IMMEDIATE;
                CREATE TABLE records (kind TEXT NOT NULL, owner TEXT NOT NULL, id TEXT NOT NULL,
                    data TEXT NOT NULL, PRIMARY KEY(kind,owner,id)) WITHOUT ROWID;
                CREATE INDEX records_id ON records(kind,id);
                PRAGMA user_version = 1;
                COMMIT;",
            )
            .map_err(|_| DB_ERROR)?;
        } else if version != 1 {
            return Err(
                "Unsupported native profile version. Your files have been preserved.".into(),
            );
        }
        db.execute_batch("PRAGMA synchronous=FULL; PRAGMA secure_delete=ON;")
            .map_err(|_| DB_ERROR)?;
        Ok(Self {
            dir,
            db: parking_lot::ReentrantMutex::new(db),
            _lock: lock,
        })
    }

    pub fn get(&self, kind: &str, owner: &str, id: &str) -> Res<Option<V>> {
        let raw: Option<String> = self
            .db
            .lock()
            .query_row(
                "SELECT data FROM records WHERE kind=? AND owner=? AND id=?",
                params![kind, owner, id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|_| DB_ERROR)?;
        raw.map(|s| serde_json::from_str(&s).map_err(|_| DB_ERROR.into()))
            .transpose()
    }

    pub fn find(&self, kind: &str, id: &str) -> Res<Option<(String, V)>> {
        let row: Option<(String, String)> = self
            .db
            .lock()
            .query_row(
                "SELECT owner,data FROM records WHERE kind=? AND id=?",
                params![kind, id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|_| DB_ERROR)?;
        row.map(|(owner, s)| Ok((owner, serde_json::from_str(&s).map_err(|_| DB_ERROR)?)))
            .transpose()
    }

    pub fn list(&self, kind: &str, owner: Option<&str>) -> Res<Vec<V>> {
        let db = self.db.lock();
        let mut stmt = db.prepare("SELECT data FROM records WHERE kind=?1 AND (?2 IS NULL OR owner=?2) ORDER BY owner,id").map_err(|_| DB_ERROR)?;
        let rows = stmt
            .query_map(params![kind, owner], |r| r.get::<_, String>(0))
            .map_err(|_| DB_ERROR)?;
        rows.map(|r| serde_json::from_str(&r.map_err(|_| DB_ERROR)?).map_err(|_| DB_ERROR.into()))
            .collect()
    }

    /// SQLite checks references in place so collecting old files does not load their bytes.
    pub fn collect_stages(
        &self,
        owner: Option<&str>,
        include_unbound: bool,
        reservations: &std::collections::BTreeSet<String>,
    ) -> Res<()> {
        let db = self.db.lock();
        let mut stmt=db.prepare("SELECT s.owner,s.id FROM records s WHERE s.kind='stage'
            AND (?1 IS NULL OR s.owner=?1) AND (?2 OR s.owner<>'') AND NOT EXISTS (
                SELECT 1 FROM records d WHERE d.kind='draft' AND d.owner=s.owner AND (
                    EXISTS (SELECT 1 FROM json_each(d.data,'$.attachments') a WHERE json_extract(a.value,'$.id')=s.id)
                    OR EXISTS (SELECT 1 FROM json_each(d.data,'$.stageIds') i WHERE i.value=s.id)
                    OR (json_type(d.data,'$.sealed') IS NOT NULL AND json_type(d.data,'$.stageIds') IS NULL)
                    OR json_extract(d.data,'$.legacyLocked')=1
                )
            )").map_err(|_|DB_ERROR)?;
        let rows = stmt
            .query_map(params![owner, include_unbound], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(|_| DB_ERROR)?;
        let unused: Vec<_> = rows.collect::<Result<_, _>>().map_err(|_| DB_ERROR)?;
        drop(stmt);
        for (aid, k) in unused {
            if !reservations.contains(&k) {
                self.remove("stage", &aid, &k)?;
            }
        }
        Ok(())
    }
    pub fn put(&self, kind: &str, owner: &str, id: &str, data: &V) -> Res<()> {
        self.db
            .lock()
            .execute(
                "INSERT OR REPLACE INTO records(kind,owner,id,data) VALUES(?,?,?,?)",
                params![kind, owner, id, data.to_string()],
            )
            .map(|_| ())
            .map_err(|_| DB_ERROR.into())
    }
    pub fn remove(&self, kind: &str, owner: &str, id: &str) -> Res<()> {
        self.db
            .lock()
            .execute(
                "DELETE FROM records WHERE kind=? AND owner=? AND id=?",
                params![kind, owner, id],
            )
            .map(|_| ())
            .map_err(|_| DB_ERROR.into())
    }
    pub fn purge(&self, owner: &str, kind: Option<&str>) -> Res<()> {
        self.db
            .lock()
            .execute(
                "DELETE FROM records WHERE owner=? AND (?2 IS NULL OR kind=?2)",
                params![owner, kind],
            )
            .map(|_| ())
            .map_err(|_| DB_ERROR.into())
    }
    pub fn atomic<T>(&self, f: impl FnOnce() -> Res<T>) -> Res<T> {
        let db = self.db.lock();
        let tx = db.unchecked_transaction().map_err(|_| DB_ERROR)?;
        let out = f()?;
        tx.commit().map_err(|_| DB_ERROR)?;
        Ok(out)
    }
}
