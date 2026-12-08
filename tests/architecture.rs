use hello_rust::{
    db,
    error::AppError,
    models::{ContactForm, MessageQuery},
    repository::{MemoryRepository, MessageRepository, SqliteRepository},
    service::{Clock, MessageService},
    state::AppConfig,
};
use rusqlite::Connection;
use std::sync::{
    Arc,
    atomic::{AtomicI64, Ordering},
};

fn form() -> ContactForm {
    ContactForm {
        name: " Ada ".into(),
        email: "ada@example.com".into(),
        message: " Hello ".into(),
    }
}

#[tokio::test]
async fn both_repositories_obey_the_same_contract() {
    let mut connection = Connection::open_in_memory().unwrap();
    db::migrate(&mut connection).unwrap();
    let repositories: Vec<Arc<dyn MessageRepository>> = vec![
        Arc::new(MemoryRepository::default()),
        Arc::new(SqliteRepository(Arc::new(std::sync::Mutex::new(
            connection,
        )))),
    ];
    for repository in repositories {
        let service = MessageService::new(repository);
        service.ready().await.unwrap();
        service.submit(form()).await.unwrap();
        let page = service
            .list(MessageQuery {
                limit: None,
                before_id: None,
            })
            .await
            .unwrap();
        assert_eq!(page.items[0].name, "Ada");
        service.mark_read(page.items[0].id).await.unwrap();
        assert!(
            service
                .list(MessageQuery {
                    limit: None,
                    before_id: None
                })
                .await
                .unwrap()
                .items[0]
                .is_read
        );
        service.delete(page.items[0].id).await.unwrap();
        assert!(matches!(
            service.delete(page.items[0].id).await,
            Err(AppError::NotFound)
        ));
    }
}

#[test]
fn migrations_are_idempotent_and_preserve_unversioned_data() {
    let mut connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(include_str!("../migrations/001_messages.sql"))
        .unwrap();
    connection.execute("INSERT INTO messages (time,name,email,message) VALUES (1,'Ada','ada@example.com','Hi')",[]).unwrap();
    for _ in 0..2 {
        db::migrate(&mut connection).unwrap();
    }
    let count: i64 = connection
        .query_row("SELECT COUNT(*) FROM messages", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 1);
    let version: u32 = connection
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(version, 3);
    connection.pragma_update(None, "user_version", 999).unwrap();
    assert!(db::migrate(&mut connection).is_err());
}

#[test]
fn failed_schema_adoption_does_not_record_a_version() {
    let mut connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch("CREATE TABLE messages(id INTEGER PRIMARY KEY)")
        .unwrap();
    assert!(db::migrate(&mut connection).is_err());
    let version: u32 = connection
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(version, 0);
}

#[test]
fn configuration_reports_every_invalid_setting_together() {
    let values = std::collections::HashMap::from([
        ("BIND_ADDR", "wrong"),
        ("TRUSTED_PROXY", "maybe"),
        ("DATABASE_PATH", "/missing-parent/messages.db"),
        ("PUBLIC_DIR", "missing-public"),
    ]);
    let error = AppConfig::from_values(|key| values.get(key).map(|s| s.to_string()))
        .err()
        .unwrap()
        .to_string();
    for key in [
        "ADMIN_TOKEN",
        "BIND_ADDR",
        "TRUSTED_PROXY",
        "DATABASE_PATH",
        "PUBLIC_DIR",
    ] {
        assert!(error.contains(key), "{error}");
    }
}

struct FakeClock(AtomicI64);
impl Clock for FakeClock {
    fn now(&self) -> Result<i64, AppError> {
        Ok(self.0.load(Ordering::Relaxed))
    }
}
#[tokio::test]
async fn retention_uses_an_injected_clock_and_keeps_the_boundary() {
    let clock = Arc::new(FakeClock(AtomicI64::new(100)));
    let service = MessageService::with_clock(Arc::new(MemoryRepository::default()), clock.clone());
    service.submit(form()).await.unwrap();
    clock.0.store(86_500, Ordering::Relaxed);
    assert_eq!(service.retain_days(1).await.unwrap(), 0);
    clock.0.store(86_501, Ordering::Relaxed);
    assert_eq!(service.retain_days(1).await.unwrap(), 1);
}

#[tokio::test(start_paused = true)]
async fn scheduled_retention_ticks_and_stops() {
    let clock = Arc::new(FakeClock(AtomicI64::new(100)));
    let service = MessageService::with_clock(Arc::new(MemoryRepository::default()), clock.clone());
    service.submit(form()).await.unwrap();
    let (stop, receiver) = tokio::sync::watch::channel(false);
    let period = std::time::Duration::from_secs(3600);
    let job = tokio::spawn(hello_rust::server::retention_job(
        service.clone(),
        1,
        period,
        receiver,
    ));
    tokio::task::yield_now().await;
    clock.0.store(90_000, Ordering::Relaxed);
    tokio::time::advance(period).await;
    let query = || MessageQuery {
        limit: None,
        before_id: None,
    };
    for _ in 0..100 {
        if service.list(query()).await.unwrap().items.is_empty() {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert!(service.list(query()).await.unwrap().items.is_empty());
    stop.send(true).unwrap();
    job.await.unwrap();
    service.submit(form()).await.unwrap();
    clock.0.store(180_000, Ordering::Relaxed);
    tokio::time::advance(period).await;
    assert_eq!(service.list(query()).await.unwrap().items.len(), 1);
}
