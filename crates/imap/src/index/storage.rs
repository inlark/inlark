use super::{DB_ERROR, DB_NAME, LocalResult};
use crate::MailResult;
use rusqlite::Connection;
use serde_json::{Value, json};
use std::collections::{BTreeMap, btree_map::Entry};
use std::fs::OpenOptions;
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

pub(super) fn endpoint(account: &Value) -> String {
    let remote = &account["config"]["incoming"];
    json!([
        remote["host"].as_str().unwrap_or("").to_ascii_lowercase(),
        remote["port"],
        remote["username"]
    ])
    .to_string()
}

// Clients supplying no profile still page through the same metadata for the lifetime of the
// account. Pin a named :memory: database; every request gets its own TEMP scope and hit tables.
type Keepers = BTreeMap<String, (String, Connection)>;
fn keepers() -> &'static Mutex<Keepers> {
    static KEEPERS: OnceLock<Mutex<Keepers>> = OnceLock::new();
    KEEPERS.get_or_init(Default::default)
}
fn memory_key(account: &Value) -> String {
    json!([account["id"], endpoint(account)]).to_string()
}
pub(crate) fn close(account: &Value) {
    if account["profileDirectory"].as_str().is_none() {
        keepers()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&memory_key(account));
    }
}
pub(super) fn connection(account: &Value, create: bool) -> MailResult<Option<Connection>> {
    if let Some(dir) = account["profileDirectory"].as_str().map(Path::new) {
        if !create && !dir.join(DB_NAME).try_exists().map_err(|_| DB_ERROR)? {
            return Ok(None);
        }
        return file(dir).map(Some);
    }
    let mut memory = keepers().lock().map_err(|_| DB_ERROR)?;
    let entry = match memory.entry(memory_key(account)) {
        Entry::Occupied(entry) => entry.into_mut(),
        Entry::Vacant(entry) if create => {
            let uri = format!(
                "file:inlark-{}?mode=memory&cache=shared",
                uuid::Uuid::new_v4()
            );
            let keeper = Connection::open(&uri).local()?;
            entry.insert((uri, keeper))
        }
        Entry::Vacant(_) => return Ok(None),
    };
    let db = Connection::open(&entry.0).local()?;
    drop(memory);
    prepare(db).map(Some)
}
pub(super) fn file(dir: &Path) -> MailResult<Connection> {
    let path = dir.join(DB_NAME);
    if std::fs::symlink_metadata(&path).is_ok_and(|s| !s.is_file()) {
        return Err(DB_ERROR.into());
    }
    let mut opts = OpenOptions::new();
    opts.create(true).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    drop(opts.open(&path).map_err(|_| DB_ERROR)?);
    prepare(Connection::open(path).local()?)
}
fn prepare(mut db: Connection) -> MailResult<Connection> {
    db.busy_timeout(Duration::from_secs(5)).local()?;
    db.execute_batch("PRAGMA foreign_keys=ON; PRAGMA secure_delete=ON;
        CREATE TABLE IF NOT EXISTS origins(account TEXT PRIMARY KEY, endpoint TEXT NOT NULL) WITHOUT ROWID;
        CREATE TABLE IF NOT EXISTS listings(account TEXT PRIMARY KEY, listing TEXT NOT NULL,
            FOREIGN KEY(account) REFERENCES origins(account) ON DELETE CASCADE) WITHOUT ROWID;
        CREATE TABLE IF NOT EXISTS cursors(
            seq INTEGER PRIMARY KEY,account TEXT NOT NULL,query_key BLOB NOT NULL,position INTEGER NOT NULL,
            received TEXT NOT NULL,thread TEXT NOT NULL,UNIQUE(account,query_key,position),
            FOREIGN KEY(account) REFERENCES origins(account) ON DELETE CASCADE);
        CREATE INDEX IF NOT EXISTS account_cursors ON cursors(account,seq DESC);
        CREATE TABLE IF NOT EXISTS folders (
            account TEXT NOT NULL, path TEXT NOT NULL, validity INTEGER NOT NULL,
            stamp TEXT NOT NULL, checked INTEGER NOT NULL, generation TEXT NOT NULL,
            search_key BLOB, search_hits TEXT, PRIMARY KEY(account,path)
        ) WITHOUT ROWID;
        CREATE TABLE IF NOT EXISTS messages (
            account TEXT NOT NULL, path TEXT NOT NULL, uid INTEGER NOT NULL,
            thread TEXT, received TEXT, data TEXT, attached INTEGER, seen INTEGER, starred INTEGER,
            flags_checked INTEGER, PRIMARY KEY(account,path,uid),
            FOREIGN KEY(account,path) REFERENCES folders(account,path) ON DELETE CASCADE
        ) WITHOUT ROWID;
        CREATE INDEX IF NOT EXISTS thread_messages ON messages(account,thread,received) WHERE thread IS NOT NULL;
        CREATE TABLE IF NOT EXISTS progress (
            account TEXT NOT NULL,path TEXT NOT NULL,indexed INTEGER NOT NULL,total INTEGER NOT NULL,
            PRIMARY KEY(account,path), FOREIGN KEY(account,path) REFERENCES folders(account,path) ON DELETE CASCADE
        ) WITHOUT ROWID;
        CREATE INDEX IF NOT EXISTS folder_threads ON messages(account,path,thread,received,seen,starred,attached) WHERE thread IS NOT NULL;
        CREATE INDEX IF NOT EXISTS missing_headers ON messages(account,path,uid) WHERE data IS NULL;
        CREATE INDEX IF NOT EXISTS old_flags ON messages(account,path,flags_checked) WHERE data IS NOT NULL;
        CREATE TABLE IF NOT EXISTS thread_keys(
            seq INTEGER PRIMARY KEY,account TEXT NOT NULL,key TEXT NOT NULL,thread TEXT NOT NULL,
            UNIQUE(account,key), FOREIGN KEY(account) REFERENCES origins(account) ON DELETE CASCADE);
            CREATE INDEX IF NOT EXISTS thread_members ON thread_keys(account,thread);
            CREATE TABLE IF NOT EXISTS gmail_accounts(account TEXT PRIMARY KEY,
                FOREIGN KEY(account) REFERENCES origins(account) ON DELETE CASCADE) WITHOUT ROWID;
            CREATE TABLE IF NOT EXISTS pending_identities(
                account TEXT NOT NULL,path TEXT NOT NULL,uid INTEGER NOT NULL, PRIMARY KEY(account,path,uid),
                FOREIGN KEY(account,path,uid) REFERENCES messages(account,path,uid) ON DELETE CASCADE,
                FOREIGN KEY(account) REFERENCES gmail_accounts(account) ON DELETE CASCADE
            ) WITHOUT ROWID;
        CREATE TEMP TABLE scope(path TEXT PRIMARY KEY,generation TEXT NOT NULL) WITHOUT ROWID;
        CREATE TEMP TABLE hits(path TEXT NOT NULL,uid INTEGER NOT NULL,PRIMARY KEY(path,uid)) WITHOUT ROWID;")
        .local()?;
    super::threads::migrate(&mut db)?;
    Ok(db)
}
