//! Integration tests against real databases.
//!
//! * SQLite runs always (a temp file, no services needed).
//! * PostgreSQL, MariaDB and SQL Server run only when `scripts/it.sh` (or you) export
//!   `LACZNIK_IT_<ENGINE>_PORT` and `LACZNIK_IT_<ENGINE>_PASSWORD` for a throw-away
//!   container on 127.0.0.1. Without those variables the tests print a note and pass,
//!   so a plain `cargo test` stays fast and needs no Docker.

use lacznik::demo;
use lacznik::driver::{self, RunOptions};
use lacznik::error::ErrorKind;
use lacznik::model::{Cell, DbKind, Profile, TlsMode};
use lacznik::session::{Session, test_connection};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

struct Target {
    kind: DbKind,
    port: u16,
    user: &'static str,
    password: String,
    database: String,
}

impl Target {
    fn profile(&self, read_only: bool) -> Profile {
        let mut p = Profile::new("it", self.kind);
        p.host = "127.0.0.1".into();
        p.port = self.port;
        p.user = self.user.into();
        p.database = self.database.clone();
        p.read_only = read_only;
        p.tls = TlsMode::Prefer;
        p.connect_timeout_secs = 20;
        p
    }

    fn session(&self, read_only: bool) -> Session {
        Session::new(self.profile(read_only), Some(self.password.clone()))
    }
}

fn from_env(engine: &str, kind: DbKind, user: &'static str, database: &str) -> Option<Target> {
    let port = std::env::var(format!("LACZNIK_IT_{engine}_PORT")).ok()?.parse().ok()?;
    let password = std::env::var(format!("LACZNIK_IT_{engine}_PASSWORD")).ok()?;
    Some(Target { kind, port, user, password, database: database.into() })
}

fn text(c: &Cell) -> String {
    c.display().into_owned()
}

async fn run(s: &Session, sql: &str) -> lacznik::model::QueryOutput {
    s.execute(sql, &CancellationToken::new()).await.unwrap_or_else(|e| panic!("{sql}: {e}"))
}

/// The shared suite, run against every engine.
async fn suite(t: &Target) {
    let kind = t.kind;
    let label = kind.label();

    // --- connection test, happy path -------------------------------------------------
    let report = test_connection(&t.profile(true), Some(t.password.clone())).await;
    assert!(report.ok(), "{label}: {:?}", report.error);
    assert!(report.version.as_deref().is_some_and(|v| !v.is_empty()), "{label}: version");
    let keys: Vec<_> = report.steps.iter().map(|s| s.key).collect();
    if kind.is_file_based() {
        assert_eq!(keys, ["step_file", "step_login"]);
    } else {
        assert_eq!(keys, ["step_dns", "step_tcp", "step_login"]);
    }

    // --- seed (write mode) -----------------------------------------------------------
    let rw = t.session(false);
    for stmt in demo::seed_sql(kind) {
        rw.execute(&stmt, &CancellationToken::new()).await.unwrap_or_else(|e| panic!("{label} seed `{stmt}`: {e}"));
    }

    // --- read-only mode: reads pass, writes are blocked by the parser ------------------
    let ro = t.session(true);
    let out = run(&ro, "SELECT COUNT(*) FROM books").await;
    assert_eq!(text(&out.rows[0][0]), demo::BOOK_COUNT.to_string(), "{label}: count");
    let blocked = ro.execute("DELETE FROM books", &CancellationToken::new()).await.unwrap_err();
    assert_eq!(blocked.kind, ErrorKind::ReadOnlyBlocked, "{label}");
    let smuggled = ro.execute("SELECT 1; DROP TABLE books", &CancellationToken::new()).await.unwrap_err();
    assert_eq!(smuggled.kind, ErrorKind::ReadOnlyBlocked, "{label}");
    assert_eq!(text(&run(&ro, "SELECT COUNT(*) FROM books").await.rows[0][0]), demo::BOOK_COUNT.to_string());

    // --- defence in depth: even if the parser were bypassed, the server session is read-only
    if kind != DbKind::Mssql {
        let driver = driver::open(&t.profile(true), Some(t.password.clone()));
        let err = driver
            .run("INSERT INTO authors (name, country, born) VALUES ('X', 'XX', 1)", RunOptions::default(), &CancellationToken::new())
            .await
            .expect_err("server-side read-only session must refuse writes");
        eprintln!("{label}: server refused write: {}", err.detail);
    }

    // --- result shape and types -------------------------------------------------------
    let out = run(&ro, "SELECT id, name, country, born FROM authors ORDER BY id").await;
    assert_eq!(out.columns.len(), 4);
    assert_eq!(out.rows.len(), demo::AUTHOR_COUNT);
    assert_eq!(text(&out.rows[0][1]), "Halina Wrzos");
    let n = if kind == DbKind::Mssql { "N" } else { "" };
    let out = run(&ro, &format!("SELECT title, price, published, in_stock FROM books WHERE title = {n}'Zażółć gęślą jaźń'")).await;
    assert_eq!(out.rows.len(), 1, "{label}: unicode round-trip");
    assert!(out.rows[0][1].is_numeric(), "{label}: price should be numeric, got {:?}", out.rows[0][1]);
    assert!(text(&out.rows[0][2]).starts_with("2019-11-02"), "{label}: date {:?}", out.rows[0][2]);
    let nulls = run(&ro, "SELECT NULL AS nada").await;
    assert!(nulls.rows[0][0].is_null(), "{label}: NULL");
    // Empty result sets still report their columns.
    let empty = run(&ro, "SELECT id, title FROM books WHERE 1 = 0").await;
    assert_eq!(empty.columns, ["id", "title"], "{label}");
    assert!(empty.rows.is_empty());

    // --- errors are classified ---------------------------------------------------------
    let syntax = rw.execute("SELECT 1 FROM WHERE", &CancellationToken::new()).await.unwrap_err();
    assert_eq!(syntax.kind, ErrorKind::Syntax, "{label}: {}", syntax.detail);
    let missing = ro.execute("SELECT * FROM no_such_table", &CancellationToken::new()).await.unwrap_err();
    assert_eq!(missing.kind, ErrorKind::Other, "{label}: {}", missing.detail);

    // --- schema browser ----------------------------------------------------------------
    let tables = ro.schema().await.unwrap();
    let books = tables.iter().find(|x| x.name == "books").unwrap_or_else(|| panic!("{label}: books missing in {tables:?}"));
    assert!(!books.is_view);
    assert_eq!(books.columns.len(), 6, "{label}");
    assert!(books.columns.iter().any(|c| c.name == "id" && c.primary_key), "{label}: pk flag");
    assert!(books.columns.iter().any(|c| c.name == "title" && !c.nullable), "{label}: not null");
    assert!(books.indexes.iter().any(|i| i.name == "idx_books_title" && i.columns == "title" && !i.unique), "{label}: {:?}", books.indexes);
    assert!(
        books.indexes.iter().any(|i| i.name == "idx_books_author_title" && i.unique && i.columns == "author_id, title"),
        "{label}: {:?}",
        books.indexes
    );
    assert!(tables.iter().any(|x| x.name == "v_bestsellers" && x.is_view), "{label}: view");
    let dbs = ro.databases().await.unwrap();
    assert_eq!(dbs.is_empty(), kind.is_file_based());

    // --- paging -------------------------------------------------------------------------
    let schema = books.schema.clone();
    let (page0, total) = ro.preview(&schema, "books", 0, 10).await.unwrap();
    assert_eq!(page0.rows.len(), 10, "{label}");
    assert_eq!(total, Some(demo::BOOK_COUNT as u64), "{label}");
    let (page1, _) = ro.preview(&schema, "books", 1, 10).await.unwrap();
    assert_eq!(page1.rows.len(), demo::BOOK_COUNT - 10, "{label}");

    // --- 100k rows ------------------------------------------------------------------------
    let started = Instant::now();
    let big = run(&ro, demo::hundred_thousand_rows_sql(kind)).await;
    assert_eq!(big.rows.len(), 100_000, "{label}");
    assert!(!big.truncated);
    eprintln!("{label}: 100k rows materialised in {:?}", started.elapsed());

    // --- row cap -----------------------------------------------------------------------------
    let mut capped = t.session(true);
    capped.max_rows = 500;
    let out = run(&capped, demo::hundred_thousand_rows_sql(kind)).await;
    assert_eq!(out.rows.len(), 500, "{label}");
    assert!(out.truncated);

    // --- write path (read-write profile) --------------------------------------------------------
    let ins = run(&rw, "INSERT INTO customers (name, email) VALUES ('Temp Person', 'temp@example.test')").await;
    assert_eq!(ins.affected, Some(1), "{label}");
    let del = run(&rw, "DELETE FROM customers WHERE email = 'temp@example.test'").await;
    assert_eq!(del.affected, Some(1), "{label}");
}

/// Cancelling a long statement returns quickly and (where the engine allows) stops it server-side.
async fn cancel_test(t: &Target) {
    // WAITFOR is (correctly) not provably read-only, so SQL Server uses a read-write profile here.
    let s = std::sync::Arc::new(t.session(t.kind != DbKind::Mssql));
    let token = CancellationToken::new();
    let sql = demo::sleep_sql(t.kind, 30);
    let started = Instant::now();
    let handle = {
        let (s, token) = (s.clone(), token.clone());
        tokio::spawn(async move { s.execute(&sql, &token).await })
    };
    tokio::time::sleep(Duration::from_millis(800)).await;
    token.cancel();
    let res = handle.await.unwrap();
    assert_eq!(res.unwrap_err().kind, ErrorKind::Cancelled, "{}", t.kind.label());
    assert!(started.elapsed() < Duration::from_secs(10), "{}: cancel took {:?}", t.kind.label(), started.elapsed());
}

async fn network_failures(t: &Target) {
    let pw = Some(t.password.clone());
    // Wrong password.
    if t.kind != DbKind::Sqlite {
        let r = test_connection(&t.profile(true), Some("definitely-wrong".into())).await;
        assert_eq!(r.error.as_ref().map(|e| e.kind), Some(ErrorKind::AuthFailed), "{}: {:?}", t.kind.label(), r.error);
        assert!(r.steps.iter().take(2).all(|s| s.ok), "DNS and TCP should have passed");
        assert!(!r.steps.last().unwrap().ok);
    }
    // Nothing listening: bind a port, then free it.
    let free = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let mut p = t.profile(true);
    p.port = free;
    let r = test_connection(&p, pw.clone()).await;
    assert_eq!(r.error.as_ref().map(|e| e.kind), Some(ErrorKind::ConnectionRefused), "{}: {:?}", t.kind.label(), r.error);
    assert_eq!(r.steps.last().unwrap().key, "step_tcp");
    // Unknown host (the .invalid TLD never resolves).
    let mut p = t.profile(true);
    p.host = "no-such-host.invalid".into();
    let r = test_connection(&p, pw).await;
    assert_eq!(r.error.as_ref().map(|e| e.kind), Some(ErrorKind::UnknownHost), "{}: {:?}", t.kind.label(), r.error);
    assert_eq!(r.steps.last().unwrap().key, "step_dns");
}

macro_rules! engine_test {
    ($name:ident, $engine:literal, $kind:expr, $user:literal, $db:literal) => {
        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn $name() {
            let Some(t) = from_env($engine, $kind, $user, $db) else {
                eprintln!("skipping {}: LACZNIK_IT_{}_* not set (see scripts/it.sh)", $engine, $engine);
                return;
            };
            prepare(&t).await;
            suite(&t).await;
            cancel_test(&t).await;
            network_failures(&t).await;
            tls_behaviour(&t).await;
        }
    };
}

/// Engine-specific preparation (SQL Server needs its own database).
async fn prepare(t: &Target) {
    if t.kind == DbKind::Mssql && t.database == "bookshop" {
        let mut p = t.profile(false);
        p.database = "master".into();
        let s = Session::new(p, Some(t.password.clone()));
        s.execute("IF DB_ID('bookshop') IS NULL CREATE DATABASE bookshop", &CancellationToken::new()).await.unwrap();
    }
}

/// What each engine does when TLS is demanded (the containers use their default setup).
async fn tls_behaviour(t: &Target) {
    let mut p = t.profile(true);
    p.tls = TlsMode::Require;
    let r = test_connection(&p, Some(t.password.clone())).await;
    match t.kind {
        // PostgreSQL's stock image has no TLS: the mismatch must be explained as such.
        DbKind::Postgres => assert_eq!(r.error.as_ref().map(|e| e.kind), Some(ErrorKind::TlsMismatch), "{:?}", r.error),
        // SQL Server always has a self-signed cert: `require` encrypts, `verify-full` must refuse it.
        DbKind::Mssql => {
            assert!(r.ok(), "{:?}", r.error);
            p.tls = TlsMode::VerifyFull;
            let r = test_connection(&p, Some(t.password.clone())).await;
            assert_eq!(r.error.as_ref().map(|e| e.kind), Some(ErrorKind::TlsMismatch), "{:?}", r.error);
        }
        // MariaDB: depends on the image build; either outcome is fine, but it must be classified.
        DbKind::Mysql => {
            if let Some(e) = &r.error {
                assert_eq!(e.kind, ErrorKind::TlsMismatch, "{e:?}");
            }
        }
        DbKind::Sqlite => {}
    }
}

engine_test!(postgres_live, "PG", DbKind::Postgres, "postgres", "postgres");
engine_test!(mariadb_live, "MARIADB", DbKind::Mysql, "root", "shop");
engine_test!(mssql_live, "MSSQL", DbKind::Mssql, "sa", "bookshop");

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sqlite_live() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("shop.db");
    // SQLite creates the file on first write-open; make it exist first.
    std::fs::File::create(&path).unwrap();
    let t = Target { kind: DbKind::Sqlite, port: 0, user: "", password: String::new(), database: path.display().to_string() };
    suite(&t).await;
    // Cancel is cooperative for SQLite: the future is dropped immediately.
    cancel_test(&t).await;
    let missing = Profile { database: dir.path().join("nope.db").display().to_string(), ..t.profile(true) };
    let r = test_connection(&missing, None).await;
    assert_eq!(r.error.as_ref().map(|e| e.kind), Some(ErrorKind::FileNotFound), "{:?}", r.error);
}
