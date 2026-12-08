use crate::{error::AppError, models::OldMessage};
use rusqlite::Connection;
use std::{
    path::Path,
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

// Arc shares ownership across handlers; Mutex serializes access to the SQLite connection.
pub type Db = Arc<Mutex<Connection>>;

pub fn initialize(database_path: &Path) -> Result<Db, AppError> {
    let mut conn = Connection::open(database_path)?;
    conn.busy_timeout(Duration::from_secs(5))?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    migrate(&mut conn)?;
    import_at_startup(&mut conn, Path::new("messages.jsonl"))?;
    Ok(Arc::new(Mutex::new(conn)))
}

pub(crate) fn lock(db: &Db) -> MutexGuard<'_, Connection> {
    // SQLite keeps its own transactional invariants; a Rust panic need not disable future requests.
    db.lock().unwrap_or_else(|poisoned| {
        tracing::warn!("recovering poisoned database mutex");
        db.clear_poison();
        poisoned.into_inner()
    })
}

pub(crate) fn now() -> Result<i64, AppError> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs() as i64)
}

// Exposed so migration tests can use isolated files without changing the process working directory.
pub fn import_old_messages(conn: &mut Connection, path: &Path) -> Result<(), AppError> {
    let transaction = conn.transaction()?;
    import_if_empty(&transaction, path)?;
    transaction.commit()?;
    Ok(())
}

fn import_at_startup(conn: &mut Connection, path: &Path) -> Result<(), AppError> {
    let transaction = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let completed = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM legacy_import_state)",
        [],
        |row| row.get::<_, bool>(0),
    )?;
    if !completed {
        import_if_empty(&transaction, path)?;
        // Mark startup even when the file is absent or the database already holds messages.
        // A later restart must never undo deletion or retention.
        transaction.execute("INSERT INTO legacy_import_state VALUES (1)", [])?;
    }
    transaction.commit()?;
    Ok(())
}

fn import_if_empty(transaction: &rusqlite::Transaction<'_>, path: &Path) -> Result<(), AppError> {
    if transaction.query_row("SELECT EXISTS(SELECT 1 FROM messages)", [], |row| {
        row.get::<_, bool>(0)
    })? {
        return Ok(());
    }
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(source) => {
            return Err(AppError::Io {
                path: path.into(),
                source,
            });
        }
    };
    import_lines(transaction, path, &text)
}

/// Imports UTF-8 JSON lines inside a caller-owned transaction.
pub fn import_lines(
    transaction: &rusqlite::Transaction<'_>,
    path: &Path,
    text: &str,
) -> Result<(), AppError> {
    for (index, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let line_number = index + 1;
        let import_line = || -> Result<(), AppError> {
            let old =
                serde_json::from_str::<OldMessage>(line).map_err(|source| AppError::Json {
                    path: path.into(),
                    line: line_number,
                    source,
                })?;
            transaction.execute(
                "INSERT INTO messages (time, name, email, message, is_read) VALUES (?1, ?2, ?3, ?4, 0)",
                rusqlite::params![old.time, old.name, old.email, old.message],
            )?;
            Ok(())
        };
        import_line().map_err(|source| AppError::LegacyImport {
            line: line_number,
            source: Box::new(source),
        })?;
    }
    Ok(())
}

/// Each migration and its version marker commit together, including adoption of the old schema.
pub fn migrate(connection: &mut Connection) -> Result<(), AppError> {
    const MIGRATIONS: &[&str] = &[
        include_str!("../migrations/001_messages.sql"),
        include_str!("../migrations/002_retention_index.sql"),
        include_str!("../migrations/003_legacy_import.sql"),
    ];
    let transaction =
        connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let version: u32 = transaction.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version as usize > MIGRATIONS.len() {
        return Err(AppError::Config(
            "database schema is newer than this binary".into(),
        ));
    }
    for (index, sql) in MIGRATIONS.iter().enumerate().skip(version as usize) {
        transaction.execute_batch(sql)?;
        // Fail before recording adoption if an unversioned table has an incompatible shape.
        transaction.prepare("SELECT id,time,name,email,message,is_read FROM messages LIMIT 0")?;
        transaction.pragma_update(None, "user_version", (index + 1) as u32)?;
    }
    transaction.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_startup_does_not_reimport_deleted_messages() {
        let mut conn = Connection::open_in_memory().unwrap();
        migrate(&mut conn).unwrap();
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("legacy-test-{}.jsonl", std::process::id()));
        std::fs::write(
            &path,
            r#"{"time":1,"name":"Ada","email":"ada@example.com","message":"Hi"}"#,
        )
        .unwrap();
        let first = import_at_startup(&mut conn, &path);
        assert_eq!(conn.execute("DELETE FROM messages", []).unwrap(), 1);
        let second = import_at_startup(&mut conn, &path);
        std::fs::remove_file(path).unwrap();
        first.unwrap();
        second.unwrap();
        assert_eq!(
            conn.query_row("SELECT count(*) FROM messages", [], |row| row
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }

    #[test]
    fn poisoned_connection_recovers() {
        let db = Arc::new(Mutex::new(Connection::open_in_memory().unwrap()));
        let other = db.clone();
        assert!(
            std::thread::spawn(move || {
                let _guard = other.lock().unwrap();
                panic!("test poison");
            })
            .join()
            .is_err()
        );
        assert!(db.is_poisoned());
        let connection = lock(&db);
        assert_eq!(
            connection
                .query_row("SELECT 42", [], |row| row.get::<_, i64>(0))
                .unwrap(),
            42
        );
        assert!(!db.is_poisoned());
    }
}
