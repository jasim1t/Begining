use crate::error::AppError;
use rusqlite::{
    Connection, OpenFlags,
    backup::{Backup, StepResult},
};
use std::{
    fs::OpenOptions,
    path::Path,
    time::{Duration, Instant},
};

/// Publish a complete online snapshot without replacing an existing file.
pub fn snapshot(source: &Path, destination: &Path) -> Result<(), AppError> {
    let input = Connection::open_with_flags(source, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    input.busy_timeout(Duration::from_secs(5))?;
    let mut suffix = [0; 8];
    getrandom::fill(&mut suffix)
        .map_err(|_| AppError::Config("OS randomness unavailable".into()))?;
    let temporary =
        destination.with_file_name(format!(".snapshot-{:016x}.db", u64::from_ne_bytes(suffix)));
    let io = |path: &Path, source| AppError::Io {
        path: path.into(),
        source,
    };
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options
        .open(&temporary)
        .map_err(|source| io(&temporary, source))?;
    let result = (|| {
        let mut output =
            Connection::open_with_flags(&temporary, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        let deadline = Instant::now() + Duration::from_secs(30);
        {
            let backup = Backup::new(&input, &mut output)?;
            loop {
                match backup.step(256)? {
                    StepResult::Done => break,
                    _ if Instant::now() >= deadline => {
                        return Err(AppError::Config("SQLite backup deadline exceeded".into()));
                    }
                    _ => std::thread::sleep(Duration::from_millis(5)),
                }
            }
        }
        // Publish one self-contained file even if the source uses WAL.
        output.pragma_update(None, "journal_mode", "DELETE")?;
        drop(output);
        file.sync_all().map_err(|source| io(&temporary, source))?;
        std::fs::hard_link(&temporary, destination).map_err(|source| io(destination, source))?;
        Ok(())
    })();
    let cleanup = std::fs::remove_file(&temporary).map_err(|source| io(&temporary, source));
    result.and(cleanup)
}
