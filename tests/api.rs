use std::{
    error::Error,
    net::SocketAddr,
    sync::{Arc, Mutex},
};

use axum::{
    Router,
    body::{Body, to_bytes},
    extract::ConnectInfo,
    http::{Method, Request, StatusCode},
};
use hello_rust::{
    db::Db,
    routes,
    state::{AppConfig, AppState},
};
use rusqlite::Connection;
use tower::ServiceExt;

fn test_database(seed_count: usize) -> Result<Db, Box<dyn Error>> {
    let connection = Connection::open_in_memory()?;
    connection.execute_batch(
        "CREATE TABLE messages (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            time INTEGER NOT NULL,
            name TEXT NOT NULL,
            email TEXT NOT NULL,
            message TEXT NOT NULL,
            is_read INTEGER NOT NULL DEFAULT 0
        );",
    )?;
    for _ in 0..seed_count {
        connection.execute(
            "INSERT INTO messages (time, name, email, message, is_read)
             VALUES (1700000000, 'Ada', 'ada@example.com', 'Hello', 0)",
            [],
        )?;
    }

    Ok(Arc::new(Mutex::new(connection)))
}

fn test_router(seed_message: bool) -> Result<Router, Box<dyn Error>> {
    let config = AppConfig::new("test-admin-token", "unused.db")?;
    Ok(routes::router(AppState::new(
        test_database(usize::from(seed_message))?,
        config,
    )))
}

fn make_request(
    method: Method,
    uri: &str,
    token: Option<&str>,
    body: Option<&str>,
    client_ip: Option<SocketAddr>,
) -> Result<Request<Body>, Box<dyn Error>> {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(token) = token {
        builder = builder.header("x-admin-token", token);
    }
    if body.is_some() {
        builder = builder.header("content-type", "application/json");
    }

    let request_body = match body {
        Some(body) => Body::from(body.to_owned()),
        None => Body::empty(),
    };
    let mut request = builder.body(request_body)?;
    let address = client_ip.unwrap_or_else(|| SocketAddr::from(([127, 0, 0, 1], 12345)));
    request.extensions_mut().insert(ConnectInfo(address));
    Ok(request)
}

#[tokio::test]
async fn admin_auth_and_restful_message_actions_work() -> Result<(), Box<dyn Error>> {
    let app = test_router(true)?;

    let response = app
        .clone()
        .oneshot(make_request(
            Method::GET,
            "/api/messages",
            None,
            None,
            None,
        )?)
        .await?;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

    let response = app
        .clone()
        .oneshot(make_request(
            Method::GET,
            "/api/messages",
            Some("test-admin-token"),
            None,
            None,
        )?)
        .await?;
    assert_eq!(response.status(), StatusCode::OK);
    let body = to_bytes(response.into_body(), 1024 * 1024).await?;
    let page: serde_json::Value = serde_json::from_slice(&body)?;
    let messages = page["items"].as_array().expect("paginated items");
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0]["name"], "Ada");
    assert_eq!(messages[0]["is_read"], false);

    let response = app
        .clone()
        .oneshot(make_request(
            Method::PATCH,
            "/api/messages/1",
            Some("test-admin-token"),
            None,
            None,
        )?)
        .await?;
    assert_eq!(response.status(), StatusCode::OK);

    let response = app
        .clone()
        .oneshot(make_request(
            Method::GET,
            "/api/messages",
            Some("test-admin-token"),
            None,
            None,
        )?)
        .await?;
    let body = to_bytes(response.into_body(), 1024 * 1024).await?;
    let page: serde_json::Value = serde_json::from_slice(&body)?;
    let messages = page["items"].as_array().expect("paginated items");
    assert_eq!(messages[0]["is_read"], true);

    let response = app
        .clone()
        .oneshot(make_request(
            Method::DELETE,
            "/api/messages/1",
            Some("test-admin-token"),
            None,
            None,
        )?)
        .await?;
    assert_eq!(response.status(), StatusCode::OK);

    let response = app
        .oneshot(make_request(
            Method::GET,
            "/api/messages",
            Some("test-admin-token"),
            None,
            None,
        )?)
        .await?;
    let body = to_bytes(response.into_body(), 1024 * 1024).await?;
    let page: serde_json::Value = serde_json::from_slice(&body)?;
    let messages = page["items"].as_array().expect("paginated items");
    assert!(messages.is_empty());

    Ok(())
}

#[tokio::test]
async fn contact_endpoint_limits_requests_per_client_ip() -> Result<(), Box<dyn Error>> {
    let app = test_router(false)?;
    let address = SocketAddr::from(([127, 0, 0, 1], 12345));
    let body = r#"{"name":"Ada","email":"ada@example.com","message":"Hello"}"#;

    for _ in 0..5 {
        let response = app
            .clone()
            .oneshot(make_request(
                Method::POST,
                "/api/contact",
                None,
                Some(body),
                Some(address),
            )?)
            .await?;
        assert_eq!(response.status(), StatusCode::OK);
    }

    let response = app
        .oneshot(make_request(
            Method::POST,
            "/api/contact",
            None,
            Some(body),
            Some(address),
        )?)
        .await?;
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(
        response
            .headers()
            .get("retry-after")
            .is_some_and(|value| value == "60")
    );

    Ok(())
}

async fn json_body(
    response: axum::response::Response,
) -> Result<serde_json::Value, Box<dyn Error>> {
    assert_eq!(response.headers()["content-type"], "application/json");
    Ok(serde_json::from_slice(
        &to_bytes(response.into_body(), 1024 * 1024).await?,
    )?)
}

#[tokio::test]
async fn validation_failures_have_useful_json_errors() -> Result<(), Box<dyn Error>> {
    let invalid = [
        serde_json::json!({"name":" ","email":"ada@example.com","message":"Hi"}),
        serde_json::json!({"name":"a".repeat(101),"email":"ada@example.com","message":"Hi"}),
        serde_json::json!({"name":"Ada","email":"ada@@example.com","message":"Hi"}),
        serde_json::json!({"name":"Ada","email":"ada@example","message":"Hi"}),
        serde_json::json!({"name":"Ada","email":"ada @example.com","message":"Hi"}),
        serde_json::json!({"name":"Ada","email":"ada@.com","message":"Hi"}),
        serde_json::json!({"name":"Ada","email":format!("{}@example.com", "a".repeat(243)),"message":"Hi"}),
        serde_json::json!({"name":"Ada","email":"ada@example.com","message":" \n "}),
        serde_json::json!({"name":"Ada","email":"ada@example.com","message":"🦀".repeat(2001)}),
    ];
    for payload in invalid {
        let response = test_router(false)?
            .oneshot(make_request(
                Method::POST,
                "/api/contact",
                None,
                Some(&payload.to_string()),
                None,
            )?)
            .await?;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let body = json_body(response).await?;
        assert_eq!(body["ok"], false);
        assert!(!body["message"].as_str().unwrap().is_empty());
    }
    Ok(())
}

#[tokio::test]
async fn unicode_boundaries_and_trimmed_fields_are_saved() -> Result<(), Box<dyn Error>> {
    let db = test_database(0)?;
    let app = routes::router(AppState::new(
        db.clone(),
        AppConfig::new("test-admin-token", "unused.db")?,
    ));
    let name = "🦀".repeat(100);
    let message = "🌍".repeat(2000);
    let email = format!(
        "{}@{}.{}.{}",
        "a".repeat(64),
        "b".repeat(63),
        "c".repeat(62),
        "d".repeat(62)
    );
    assert_eq!(email.len(), 254);
    let payload = serde_json::json!({"name":format!(" {name} "), "email":format!(" {email} "), "message":format!("\n{message}\n")});
    let response = app
        .oneshot(make_request(
            Method::POST,
            "/api/contact",
            None,
            Some(&payload.to_string()),
            None,
        )?)
        .await?;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(json_body(response).await?["ok"], true);
    let saved: (String, String, String) =
        db.lock()
            .unwrap()
            .query_row("SELECT name, email, message FROM messages", [], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })?;
    assert_eq!(saved, (name, email, message));
    Ok(())
}

#[tokio::test]
async fn extractor_errors_and_oversized_bodies_are_json() -> Result<(), Box<dyn Error>> {
    for body in [
        "{",
        r#"{"name":3,"email":"ada@example.com","message":"Hi"}"#,
        r#"{"name":"Ada"}"#,
    ] {
        let response = test_router(false)?
            .oneshot(make_request(
                Method::POST,
                "/api/contact",
                None,
                Some(body),
                None,
            )?)
            .await?;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert_eq!(json_body(response).await?["ok"], false);
    }
    let mut request = make_request(Method::POST, "/api/contact", None, Some("{}"), None)?;
    request.headers_mut().remove("content-type");
    let response = test_router(false)?.oneshot(request).await?;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(json_body(response).await?["ok"], false);

    let payload =
        serde_json::json!({"name":"Ada","email":"ada@example.com","message":"a".repeat(17 * 1024)})
            .to_string();
    let response = test_router(false)?
        .oneshot(make_request(
            Method::POST,
            "/api/contact",
            None,
            Some(&payload),
            None,
        )?)
        .await?;
    assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
    assert!(
        json_body(response).await?["message"]
            .as_str()
            .unwrap()
            .contains("16 KB")
    );
    Ok(())
}

#[tokio::test]
async fn missing_or_bad_tokens_are_throttled_per_ip() -> Result<(), Box<dyn Error>> {
    let app = test_router(true)?;
    for token in [
        None,
        Some("wrong"),
        Some("x"),
        Some("a-much-longer-wrong-token"),
        None,
    ] {
        let response = app
            .clone()
            .oneshot(make_request(
                Method::GET,
                "/api/messages",
                token,
                None,
                None,
            )?)
            .await?;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(json_body(response).await?["ok"], false);
    }
    let response = app
        .clone()
        .oneshot(make_request(
            Method::GET,
            "/api/messages",
            Some("wrong"),
            None,
            None,
        )?)
        .await?;
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(response.headers()["retry-after"], "60");
    assert_eq!(json_body(response).await?["ok"], false);

    let other = SocketAddr::from(([127, 0, 0, 2], 12345));
    let response = app
        .clone()
        .oneshot(make_request(
            Method::GET,
            "/api/messages",
            None,
            None,
            Some(other),
        )?)
        .await?;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    // Lockout rejects all verification work from this address until the cooldown ends.
    let response = app
        .oneshot(make_request(
            Method::GET,
            "/api/messages",
            Some("test-admin-token"),
            None,
            None,
        )?)
        .await?;
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    Ok(())
}

#[tokio::test]
async fn protected_writes_require_auth_and_missing_ids_return_json_404()
-> Result<(), Box<dyn Error>> {
    let app = test_router(true)?;
    for method in [Method::PATCH, Method::DELETE] {
        let response = app
            .clone()
            .oneshot(make_request(
                method.clone(),
                "/api/messages/1",
                Some("wrong"),
                None,
                None,
            )?)
            .await?;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        let response = app
            .clone()
            .oneshot(make_request(
                method,
                "/api/messages/999",
                Some("test-admin-token"),
                None,
                None,
            )?)
            .await?;
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        let error = json_body(response).await?;
        assert_eq!(error["ok"], false);
        assert_eq!(error["message"], "Message not found.");
        assert!(error["request_id"].is_string());
    }
    // The failed writes must leave the seeded message intact and unread.
    let response = app
        .oneshot(make_request(
            Method::GET,
            "/api/messages",
            Some("test-admin-token"),
            None,
            None,
        )?)
        .await?;
    let page = json_body(response).await?;
    assert_eq!(page["items"].as_array().unwrap().len(), 1);
    assert_eq!(page["items"][0]["is_read"], false);
    Ok(())
}

#[tokio::test]
async fn pagination_is_bounded_and_cursor_stable_across_inserts_and_deletes()
-> Result<(), Box<dyn Error>> {
    let db = test_database(205)?;
    // Timestamps can arrive out of order in a legacy import; IDs define the cursor ordering.
    db.lock()
        .unwrap()
        .execute("UPDATE messages SET time = 9999999999 WHERE id = 1", [])?;
    let app = routes::router(AppState::new(
        db.clone(),
        AppConfig::new("test-admin-token", "unused.db")?,
    ));
    let response = app
        .clone()
        .oneshot(make_request(
            Method::GET,
            "/api/messages",
            Some("test-admin-token"),
            None,
            None,
        )?)
        .await?;
    let page = json_body(response).await?;
    assert_eq!(page["items"].as_array().unwrap().len(), 50);
    assert_eq!(page["items"][0]["id"], 205);
    assert_eq!(page["next_cursor"], 156);

    let response = app
        .clone()
        .oneshot(make_request(
            Method::GET,
            "/api/messages?limit=999",
            Some("test-admin-token"),
            None,
            None,
        )?)
        .await?;
    let page = json_body(response).await?;
    assert_eq!(page["items"].as_array().unwrap().len(), 200);
    assert_eq!(page["next_cursor"], 6);

    db.lock()
        .unwrap()
        .execute("DELETE FROM messages WHERE id = 156", [])?;
    db.lock().unwrap().execute("INSERT INTO messages (time, name, email, message) VALUES (1,'New','new@example.com','Hello')", [])?;
    let response = app
        .clone()
        .oneshot(make_request(
            Method::GET,
            "/api/messages?limit=200&before_id=156",
            Some("test-admin-token"),
            None,
            None,
        )?)
        .await?;
    let page = json_body(response).await?;
    let items = page["items"].as_array().unwrap();
    assert_eq!(items.len(), 155);
    assert_eq!(items.first().unwrap()["id"], 155);
    assert_eq!(items.last().unwrap()["id"], 1);
    assert!(page["next_cursor"].is_null());

    for uri in [
        "/api/messages?before_id=0",
        "/api/messages?before_id=oops",
        "/api/messages?limit=-1",
    ] {
        let response = app
            .clone()
            .oneshot(make_request(
                Method::GET,
                uri,
                Some("test-admin-token"),
                None,
                None,
            )?)
            .await?;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert_eq!(json_body(response).await?["ok"], false);
    }
    Ok(())
}

#[tokio::test]
async fn empty_inbox_has_a_null_cursor() -> Result<(), Box<dyn Error>> {
    let response = test_router(false)?
        .oneshot(make_request(
            Method::GET,
            "/api/messages",
            Some("test-admin-token"),
            None,
            None,
        )?)
        .await?;
    assert_eq!(
        json_body(response).await?,
        serde_json::json!({"items":[],"next_cursor":null})
    );
    Ok(())
}

#[tokio::test]
async fn health_security_headers_and_static_caching_are_applied() -> Result<(), Box<dyn Error>> {
    let app = test_router(false)?;
    for (uri, expected) in [
        ("/api/health", StatusCode::OK),
        ("/api/messages", StatusCode::UNAUTHORIZED),
        ("/", StatusCode::OK),
    ] {
        let response = app
            .clone()
            .oneshot(make_request(Method::GET, uri, None, None, None)?)
            .await?;
        assert_eq!(response.status(), expected);
        assert_eq!(response.headers()["x-content-type-options"], "nosniff");
        assert_eq!(
            response.headers()["referrer-policy"],
            "strict-origin-when-cross-origin"
        );
        let csp = response.headers()["content-security-policy"].to_str()?;
        assert!(csp.contains("default-src 'self'"));
        assert!(csp.contains("object-src 'none'"));
        assert!(csp.contains("frame-ancestors 'none'"));
        assert!(!csp.contains("unsafe-inline"));
        if uri == "/" {
            assert_eq!(
                response.headers()["cache-control"],
                "public, max-age=0, must-revalidate"
            );
        } else {
            assert_eq!(response.headers()["cache-control"], "no-store");
        }
        if uri == "/api/health" {
            assert_eq!(json_body(response).await?["ok"], true);
        }
    }
    let mut request = make_request(Method::GET, "/style.css", None, None, None)?;
    request
        .headers_mut()
        .insert("accept-encoding", "gzip".parse()?);
    let response = app.oneshot(request).await?;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["content-encoding"], "gzip");
    let compressed = to_bytes(response.into_body(), 1024 * 1024).await?;
    assert!(compressed.starts_with(&[0x1f, 0x8b]));
    Ok(())
}

// Each test owns its directory. Drop cleans it even when an assertion unwinds.
struct TestDirectory(std::path::PathBuf);
impl TestDirectory {
    fn new() -> Result<Self, std::io::Error> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/test-data")
            .join(format!(
                "{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
        std::fs::create_dir_all(&path)?;
        Ok(Self(path))
    }
}
impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn legacy_import_skips_blank_lines_is_atomic_and_reports_line_context() -> Result<(), Box<dyn Error>>
{
    let directory = TestDirectory::new()?;
    let path = directory.0.join("messages.jsonl");
    let db = test_database(0)?;
    let valid = r#"{"time":1700000000,"name":"Ada","email":"ada@example.com","message":"Hello"}"#;
    std::fs::write(&path, format!("\n{valid}\n  \nnot json\n"))?;
    {
        let mut connection = db.lock().unwrap();
        let error = hello_rust::db::import_old_messages(&mut connection, &path).unwrap_err();
        assert!(matches!(
            &error,
            hello_rust::error::AppError::LegacyImport { line: 4, .. }
        ));
        let text = error.to_string();
        assert!(text.contains("line 4"));
        assert!(text.contains(path.to_str().unwrap()));
        let count: i64 =
            connection.query_row("SELECT COUNT(*) FROM messages", [], |row| row.get(0))?;
        assert_eq!(
            count, 0,
            "valid lines must be rolled back on a later parse error"
        );
    }
    std::fs::write(&path, format!("\n{valid}\n  \n{valid}\n"))?;
    let mut connection = db.lock().unwrap();
    hello_rust::db::import_old_messages(&mut connection, &path)?;
    let count: i64 = connection.query_row("SELECT COUNT(*) FROM messages", [], |row| row.get(0))?;
    assert_eq!(count, 2);
    // Existing data prevents repeat import, even if the legacy file is now malformed.
    std::fs::write(&path, "bad")?;
    hello_rust::db::import_old_messages(&mut connection, &path)?;
    let count: i64 = connection.query_row("SELECT COUNT(*) FROM messages", [], |row| row.get(0))?;
    assert_eq!(count, 2);
    Ok(())
}

#[test]
fn sqlite_initialization_enables_wal_and_busy_timeout() -> Result<(), Box<dyn Error>> {
    let directory = TestDirectory::new()?;
    let path = directory.0.join("messages.db");
    // Seed a nonempty database to avoid reading any real messages.jsonl in the workspace.
    {
        let source = test_database(1)?;
        let sql = source.lock().unwrap();
        let schema: String = sql.query_row(
            "SELECT sql FROM sqlite_master WHERE name='messages'",
            [],
            |row| row.get(0),
        )?;
        let connection = Connection::open(&path)?;
        connection.execute_batch(&schema)?;
        connection.execute("INSERT INTO messages (time,name,email,message) VALUES (1,'Ada','ada@example.com','Hello')", [])?;
    }
    let db = hello_rust::db::initialize(&path)?;
    let connection = db.lock().unwrap();
    let journal: String = connection.query_row("PRAGMA journal_mode", [], |row| row.get(0))?;
    let timeout: i64 = connection.query_row("PRAGMA busy_timeout", [], |row| row.get(0))?;
    assert_eq!(journal, "wal");
    assert_eq!(timeout, 5000);
    Ok(())
}

#[test]
fn inline_theme_initializers_match_the_csp_allowlist() {
    use sha2::{Digest, Sha256};
    let expected_hex = "6fe47d410589d4cc7e57dff38e5d681f15a141a5e83d14de8133834669ede9b5";
    let expected_base64 = "b+R9QQWJ1Mx+V9/zjl1oHxWhQaXoPRTegTODRmnt6bU=";
    for html in [
        include_str!("../public/index.html"),
        include_str!("../public/admin.html"),
    ] {
        let script = html
            .split_once("<script>")
            .unwrap()
            .1
            .split_once("</script>")
            .unwrap()
            .0;
        assert_eq!(
            format!("{:x}", Sha256::digest(script.as_bytes())),
            expected_hex
        );
        assert!(html.find("<script>").unwrap() < html.find("rel=\"stylesheet\"").unwrap());
    }
    assert!(
        hello_rust::routes::CONTENT_SECURITY_POLICY
            .contains(&format!("'sha256-{expected_base64}'"))
    );
}

#[tokio::test]
async fn requests_recover_after_a_database_mutex_is_poisoned() -> Result<(), Box<dyn Error>> {
    let db = test_database(1)?;
    let poisoned = db.clone();
    assert!(
        std::thread::spawn(move || {
            let _guard = poisoned.lock().unwrap();
            panic!("simulate a failed database task");
        })
        .join()
        .is_err()
    );
    let app = routes::router(AppState::new(
        db.clone(),
        AppConfig::new("test-admin-token", "unused.db")?,
    ));
    let response = app
        .oneshot(make_request(
            Method::GET,
            "/api/messages",
            Some("test-admin-token"),
            None,
            None,
        )?)
        .await?;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(json_body(response).await?["items"][0]["name"], "Ada");
    assert!(!db.is_poisoned());
    Ok(())
}

#[test]
fn online_backup_restores_committed_wal_data_and_cannot_overwrite() -> Result<(), Box<dyn Error>> {
    let dir = TestDirectory::new()?;
    let source = dir.0.join("source.db");
    let snapshot = dir.0.join("backup.db");
    let mut live = Connection::open(&source)?;
    live.pragma_update(None, "journal_mode", "WAL")?;
    live.pragma_update(None, "wal_autocheckpoint", 0)?;
    hello_rust::db::migrate(&mut live)?;
    live.execute("INSERT INTO messages (time,name,email,message) VALUES (1,'Ada','ada@example.com','snapshot')",[])?;
    hello_rust::backup::snapshot(&source, &snapshot)?;
    live.execute("DELETE FROM messages", [])?;
    assert!(hello_rust::backup::snapshot(&source, &snapshot).is_err());
    let restored = Connection::open(&snapshot)?;
    assert_eq!(
        restored.query_row("PRAGMA integrity_check", [], |row| row.get::<_, String>(0))?,
        "ok"
    );
    let message = restored.query_row("SELECT message FROM messages WHERE id=1", [], |row| {
        row.get::<_, String>(0)
    })?;
    assert_eq!(message, "snapshot");
    Ok(())
}

#[tokio::test]
async fn openapi_describes_the_public_and_protected_routes() -> Result<(), Box<dyn Error>> {
    let app = test_router(true)?;
    let response = app
        .clone()
        .oneshot(make_request(
            Method::GET,
            "/api/docs.json",
            None,
            None,
            None,
        )?)
        .await?;
    assert_eq!(response.status(), StatusCode::OK);
    let document = json_body(response).await?;
    assert_eq!(
        document["components"]["securitySchemes"]["admin_token"]["name"],
        "x-admin-token"
    );
    for (path, method, protected) in [
        ("/api/docs.json", "get", false),
        ("/api/health", "get", false),
        ("/healthz", "get", false),
        ("/readyz", "get", false),
        ("/metrics", "get", true),
        ("/api/contact", "post", false),
        ("/api/messages", "get", true),
        ("/api/messages/{id}", "patch", true),
        ("/api/messages/{id}", "delete", true),
    ] {
        let operation = &document["paths"][path][method];
        assert!(operation["responses"]["200"].is_object(), "{method} {path}");
        assert_eq!(
            operation["security"][0]["admin_token"].is_array(),
            protected
        );
        let actual = path.replace("{id}", "1");
        let method = method.to_uppercase().parse::<Method>()?;
        let expected = if protected {
            StatusCode::UNAUTHORIZED
        } else if method == Method::POST {
            StatusCode::BAD_REQUEST
        } else {
            StatusCode::OK
        };
        let response = app
            .clone()
            .oneshot(make_request(method, &actual, None, None, None)?)
            .await?;
        assert_eq!(response.status(), expected, "{path}");
    }
    assert!(
        document["components"]["schemas"]["MessagePage"]["properties"]["next_cursor"].is_object()
    );
    Ok(())
}

#[test]
fn cli_hashes_standard_input_and_rejects_unknown_commands() -> Result<(), Box<dyn Error>> {
    use argon2::{Argon2, PasswordHash, PasswordVerifier};
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    let binary = env!("CARGO_BIN_EXE_hello_rust");
    let mut child = Command::new(binary)
        .arg("hash-admin-token")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"fixture-credential\n")?;
    let output = child.wait_with_output()?;
    assert!(output.status.success());
    let hash = String::from_utf8(output.stdout)?;
    let hash = PasswordHash::new(hash.trim()).expect("Argon2id PHC output");
    assert!(
        Argon2::default()
            .verify_password(b"fixture-credential", &hash)
            .is_ok()
    );
    let invalid = Command::new(binary).arg("unsupported").output()?;
    assert!(!invalid.status.success());
    Ok(())
}

#[test]
fn backup_cli_uses_database_path_without_admin_credentials() -> Result<(), Box<dyn Error>> {
    let directory = TestDirectory::new()?;
    let source = directory.0.join("source.db");
    let destination = directory.0.join("copy.db");
    let mut database = Connection::open(&source)?;
    hello_rust::db::migrate(&mut database)?;
    let command = std::process::Command::new(env!("CARGO_BIN_EXE_hello_rust"))
        .env("DATABASE_PATH", &source)
        .env_remove("ADMIN_TOKEN_HASH")
        .arg("backup")
        .arg(&destination)
        .output()?;
    assert!(
        command.status.success(),
        "{}",
        String::from_utf8_lossy(&command.stderr)
    );
    assert!(destination.is_file());
    Ok(())
}
