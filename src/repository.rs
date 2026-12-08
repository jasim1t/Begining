//! Storage is synchronous. The service runs it on Tokio's blocking pool, so no async-trait is needed.
use crate::{
    db::{self, Db},
    domain::NewMessage,
    error::AppError,
    models::{MessagePage, StoredMessage},
};
use std::{collections::BTreeMap, sync::Mutex};

pub trait MessageRepository: Send + Sync {
    fn insert(&self, message: NewMessage, time: i64) -> Result<(), AppError>;
    fn list(&self, limit: usize, before_id: Option<i64>) -> Result<MessagePage, AppError>;
    fn mark_read(&self, id: i64) -> Result<(), AppError>;
    fn delete(&self, id: i64) -> Result<(), AppError>;
    fn ready(&self) -> Result<(), AppError>;
    fn purge_before(&self, cutoff: i64) -> Result<usize, AppError>;
}

pub struct SqliteRepository(pub Db);
impl MessageRepository for SqliteRepository {
    fn insert(&self, message: NewMessage, time: i64) -> Result<(), AppError> {
        db::lock(&self.0).execute(
            "INSERT INTO messages (time,name,email,message,is_read) VALUES (?1,?2,?3,?4,0)",
            rusqlite::params![
                time,
                message.name.as_str(),
                message.email.as_str(),
                message.message.as_str()
            ],
        )?;
        Ok(())
    }
    fn list(&self, limit: usize, before_id: Option<i64>) -> Result<MessagePage, AppError> {
        let connection = db::lock(&self.0);
        // Separate queries let SQLite seek the primary key rather than scan an OR predicate.
        let sql = if before_id.is_some() {
            "SELECT id,time,name,email,message,is_read FROM messages WHERE id < :before ORDER BY id DESC LIMIT :limit"
        } else {
            "SELECT id,time,name,email,message,is_read FROM messages ORDER BY id DESC LIMIT :limit"
        };
        let mut statement = connection.prepare(sql)?;
        let count = (limit.clamp(1, 200) + 1) as i64;
        let parameters = rusqlite::named_params! {":limit": count, ":before": before_id};
        let mut rows = if before_id.is_some() {
            statement.query(parameters)?
        } else {
            statement.query(rusqlite::named_params! {":limit": count})?
        };
        let mut items = Vec::new();
        while let Some(row) = rows.next()? {
            items.push(StoredMessage {
                id: row.get(0)?,
                time: row.get(1)?,
                name: row.get(2)?,
                email: row.get(3)?,
                message: row.get(4)?,
                is_read: row.get(5)?,
            });
        }
        Ok(page(items, limit))
    }
    fn mark_read(&self, id: i64) -> Result<(), AppError> {
        affected(db::lock(&self.0).execute("UPDATE messages SET is_read=1 WHERE id=?1", [id])?)
    }
    fn delete(&self, id: i64) -> Result<(), AppError> {
        affected(db::lock(&self.0).execute("DELETE FROM messages WHERE id=?1", [id])?)
    }
    fn ready(&self) -> Result<(), AppError> {
        db::lock(&self.0)
            .query_row("SELECT 1 FROM messages LIMIT 1", [], |_| Ok(()))
            .or_else(|error| {
                if matches!(error, rusqlite::Error::QueryReturnedNoRows) {
                    Ok(())
                } else {
                    Err(error)
                }
            })?;
        Ok(())
    }
    fn purge_before(&self, cutoff: i64) -> Result<usize, AppError> {
        Ok(db::lock(&self.0).execute("DELETE FROM messages WHERE time < ?1", [cutoff])?)
    }
}
fn affected(count: usize) -> Result<(), AppError> {
    if count == 0 {
        Err(AppError::NotFound)
    } else {
        Ok(())
    }
}
fn page(mut items: Vec<StoredMessage>, limit: usize) -> MessagePage {
    let limit = limit.clamp(1, 200);
    let more = items.len() > limit;
    items.truncate(limit);
    let next_cursor = if more {
        items.last().map(|item| item.id)
    } else {
        None
    };
    MessagePage { items, next_cursor }
}

#[derive(Default)]
struct MemoryState {
    next_id: i64,
    messages: BTreeMap<i64, StoredMessage>,
}
#[derive(Default)]
pub struct MemoryRepository(Mutex<MemoryState>);
impl MessageRepository for MemoryRepository {
    fn insert(&self, message: NewMessage, time: i64) -> Result<(), AppError> {
        let mut state = self.0.lock().unwrap_or_else(|error| error.into_inner());
        state.next_id += 1;
        let id = state.next_id;
        state.messages.insert(
            id,
            StoredMessage {
                id,
                time,
                name: message.name.into_string(),
                email: message.email.into_string(),
                message: message.message.into_string(),
                is_read: false,
            },
        );
        Ok(())
    }
    fn list(&self, limit: usize, before_id: Option<i64>) -> Result<MessagePage, AppError> {
        let state = self.0.lock().unwrap_or_else(|error| error.into_inner());
        let items = state
            .messages
            .values()
            .rev()
            .filter(|item| before_id.is_none_or(|id| item.id < id))
            .take(limit.clamp(1, 200) + 1)
            .cloned()
            .collect();
        Ok(page(items, limit))
    }
    fn mark_read(&self, id: i64) -> Result<(), AppError> {
        let mut state = self.0.lock().unwrap_or_else(|error| error.into_inner());
        state
            .messages
            .get_mut(&id)
            .ok_or(AppError::NotFound)?
            .is_read = true;
        Ok(())
    }
    fn delete(&self, id: i64) -> Result<(), AppError> {
        affected(usize::from(
            self.0
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .messages
                .remove(&id)
                .is_some(),
        ))
    }
    fn ready(&self) -> Result<(), AppError> {
        Ok(())
    }
    fn purge_before(&self, cutoff: i64) -> Result<usize, AppError> {
        let mut state = self.0.lock().unwrap_or_else(|error| error.into_inner());
        let before = state.messages.len();
        state.messages.retain(|_, message| message.time >= cutoff);
        Ok(before - state.messages.len())
    }
}
