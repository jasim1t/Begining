use criterion::{Criterion, criterion_group, criterion_main};
use hello_rust::{
    db,
    rate_limit::ContactRateLimiter,
    repository::{MessageRepository, SqliteRepository},
};
use rusqlite::Connection;
use std::{
    hint::black_box,
    net::IpAddr,
    sync::{Arc, Mutex},
};

fn benchmarks(c: &mut Criterion) {
    let limiter = ContactRateLimiter::new();
    let ip = IpAddr::from([127, 0, 0, 1]);
    for _ in 0..5 {
        limiter.check(ip).unwrap();
    }
    c.bench_function("contact limiter existing saturated client", |b| {
        b.iter(|| black_box(limiter.check(black_box(ip))));
    });

    let mut connection = Connection::open_in_memory().unwrap();
    db::migrate(&mut connection).unwrap();
    connection.execute_batch(
        "WITH RECURSIVE seq(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM seq WHERE n<100000)
         INSERT INTO messages (time,name,email,message) SELECT n,'Ada','ada@example.com','Hello' FROM seq;",
    ).unwrap();
    let repository = SqliteRepository(Arc::new(Mutex::new(connection)));
    c.bench_function("sqlite 100k rows list 50 from middle", |b| {
        b.iter(|| black_box(repository.list(50, Some(black_box(50_000))).unwrap()));
    });
}
criterion_group!(benches, benchmarks);
criterion_main!(benches);
