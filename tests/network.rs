use hello_rust::{
    repository::MemoryRepository,
    server,
    state::{AppConfig, AppState},
};
use std::{sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::oneshot,
};

#[tokio::test]
async fn loopback_serves_real_http_and_drains_on_shutdown() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (stop, stopped) = oneshot::channel();
    let state = AppState::with_repository(
        Arc::new(MemoryRepository::default()),
        AppConfig::new("test-token", "unused.db").unwrap(),
    );
    let task = tokio::spawn(server::serve(listener, state, async {
        let _ = stopped.await;
    }));
    let mut stream = TcpStream::connect(address).await.unwrap();
    stream.write_all(b"GET /readyz HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nx-request-id: network-test\r\n\r\n").await.unwrap();
    let mut reply = String::new();
    tokio::time::timeout(Duration::from_secs(3), stream.read_to_string(&mut reply))
        .await
        .unwrap()
        .unwrap();
    assert!(reply.starts_with("HTTP/1.1 200"), "{reply}");
    assert!(reply.contains("x-request-id: network-test"));
    stop.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(3), task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires oha in PATH and runs a timed loopback load test"]
async fn readiness_load_baseline() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (stop, stopped) = oneshot::channel();
    let mut connection = rusqlite::Connection::open_in_memory().unwrap();
    hello_rust::db::migrate(&mut connection).unwrap();
    let state = AppState::new(
        Arc::new(std::sync::Mutex::new(connection)),
        AppConfig::new("fixture-token", "unused.db").unwrap(),
    );
    let server = tokio::spawn(server::serve(listener, state, async {
        let _ = stopped.await;
    }));
    let outcome = tokio::process::Command::new("scripts/load-test.sh")
        .arg(format!("http://{address}/readyz"))
        .status()
        .await;
    stop.send(()).unwrap();
    server.await.unwrap().unwrap();
    assert!(outcome.unwrap().success());
}
