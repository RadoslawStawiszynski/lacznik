//! The `Driver` abstraction: one async trait, four engines.
//!
//! Every operation opens its own short-lived connection. That keeps cancelling
//! trivial (kill the backend from a second connection, drop the first) and makes a
//! read-only session impossible to "leave" by accident. The trade-off is that
//! session state (temp tables, `BEGIN` without `COMMIT`) does not survive between
//! executions; it is documented in the README.

use crate::error::DbError;
use crate::model::{DbKind, Profile, QueryOutput, ServerInfo};
use async_trait::async_trait;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

mod mssql;
mod mysql;
mod postgres;
mod sqlite;

#[derive(Debug, Clone, Copy)]
pub struct RunOptions {
    /// Hard cap on materialised rows; more rows set `QueryOutput::truncated`.
    pub max_rows: usize,
    /// Hint: the statement is expected to return a result set (SQL Server needs to know).
    pub expect_rows: bool,
}

impl Default for RunOptions {
    fn default() -> Self {
        RunOptions { max_rows: 200_000, expect_rows: true }
    }
}

#[async_trait]
pub trait Driver: Send + Sync {
    fn kind(&self) -> DbKind;

    /// Execute a single statement. Cancelling the token aborts the statement,
    /// asking the server to stop it where the engine allows.
    async fn run(&self, sql: &str, opts: RunOptions, cancel: &CancellationToken) -> Result<QueryOutput, DbError>;

    /// Connect, log in and ask the server for its version.
    async fn ping(&self) -> Result<ServerInfo, DbError>;
}

/// Build a driver for a profile. No network traffic happens here.
pub fn open(profile: &Profile, password: Option<String>) -> Box<dyn Driver> {
    let t = Duration::from_secs(profile.connect_timeout_secs.max(1));
    match profile.kind {
        DbKind::Postgres => Box::new(postgres::PgDriver::new(profile, password, t)),
        DbKind::Mysql => Box::new(mysql::MyDriver::new(profile, password, t)),
        DbKind::Mssql => Box::new(mssql::MsDriver::new(profile, password, t)),
        DbKind::Sqlite => Box::new(sqlite::LiteDriver::new(profile, t)),
    }
}

/// `SELECT version()` equivalent per engine.
pub fn version_sql(kind: DbKind) -> &'static str {
    match kind {
        DbKind::Postgres => "SELECT version()",
        DbKind::Mysql => "SELECT VERSION()",
        DbKind::Mssql => "SELECT @@VERSION",
        DbKind::Sqlite => "SELECT 'SQLite ' || sqlite_version()",
    }
}

pub(crate) fn hex_preview(bytes: &[u8]) -> String {
    const MAX: usize = 32;
    let mut s = String::with_capacity(2 + bytes.len().min(MAX) * 2);
    s.push_str("0x");
    for b in bytes.iter().take(MAX) {
        s.push_str(&format!("{b:02x}"));
    }
    if bytes.len() > MAX {
        s.push_str(&format!("... ({} bytes)", bytes.len()));
    }
    s
}

pub(crate) fn is_numeric_type(name: &str) -> bool {
    let n = name.to_ascii_uppercase();
    ["INT", "SERIAL", "FLOAT", "DOUBLE", "REAL", "NUMERIC", "DECIMAL", "MONEY", "OID", "YEAR"]
        .iter()
        .any(|p| n.contains(p))
        && !n.contains("INTERVAL")
        && !n.contains("POINT")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_is_truncated() {
        assert_eq!(hex_preview(&[0xde, 0xad]), "0xdead");
        assert!(hex_preview(&[0u8; 100]).ends_with("(100 bytes)"));
    }

    #[test]
    fn numeric_type_detection() {
        assert!(is_numeric_type("INT4"));
        assert!(is_numeric_type("bigint"));
        assert!(is_numeric_type("NUMERIC"));
        assert!(!is_numeric_type("TEXT"));
        assert!(!is_numeric_type("INTERVAL"));
    }
}
