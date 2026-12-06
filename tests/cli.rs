//! End-to-end tests of the `lacznik` binary against a SQLite demo database.

use std::process::{Command, Output};

fn lacznik(home: &std::path::Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_lacznik"))
        .env("LACZNIK_HOME", home)
        .env("LACZNIK_SECRETS", "vault") // never touch the real keyring from tests
        .args(args)
        .output()
        .unwrap()
}

fn s(o: &[u8]) -> String {
    String::from_utf8_lossy(o).into_owned()
}

#[test]
fn demo_test_query_and_read_only() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("shop.db");
    let h = dir.path();

    let o = lacznik(h, &["demo", db.to_str().unwrap()]);
    assert!(o.status.success(), "{}", s(&o.stderr));

    let o = lacznik(h, &["profiles"]);
    assert!(s(&o.stdout).contains("demo-bookshop") && s(&o.stdout).contains("read-only"));

    let o = lacznik(h, &["test", "demo-bookshop"]);
    assert!(o.status.success(), "{}", s(&o.stdout));
    assert!(s(&o.stdout).contains("SQLite"));

    let o = lacznik(h, &["query", "demo-bookshop", "SELECT name, born FROM authors ORDER BY id LIMIT 2", "--csv"]);
    assert_eq!(s(&o.stdout), "name,born\r\nHalina Wrzos,1951\r\nTomasz Kierunek,1978\r\n");

    let o = lacznik(h, &["query", "demo-bookshop", "SELECT title FROM books WHERE id = 1", "--json"]);
    let v: serde_json::Value = serde_json::from_str(&s(&o.stdout)).unwrap();
    assert_eq!(v[0]["title"], "Zimowy ogród");

    // Writes are refused with a clear message and a non-zero exit code.
    let o = lacznik(h, &["query", "demo-bookshop", "DELETE FROM books"]);
    assert_eq!(o.status.code(), Some(2));
    assert!(s(&o.stderr).contains("read-only"), "{}", s(&o.stderr));
    let o = lacznik(h, &["--lang", "pl", "query", "demo-bookshop", "DROP TABLE books"]);
    assert!(s(&o.stderr).contains("tylko do odczytu"), "{}", s(&o.stderr));
}

#[test]
fn missing_file_is_explained() {
    let dir = tempfile::tempdir().unwrap();
    let h = dir.path();
    let o = lacznik(h, &["add", "ghost", "--kind", "sqlite", "--database", "/nonexistent/x.db"]);
    assert!(o.status.success());
    let o = lacznik(h, &["test", "ghost"]);
    assert_eq!(o.status.code(), Some(2));
    assert!(s(&o.stdout).contains("Database file not found"), "{}", s(&o.stdout));
}
