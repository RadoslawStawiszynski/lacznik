//! Core data types shared by the library, the CLI and the GUI.

use serde::{Deserialize, Serialize};
use std::borrow::Cow;

/// Supported database engines.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DbKind {
    Postgres,
    Mysql,
    Mssql,
    Sqlite,
}

impl DbKind {
    pub const ALL: [DbKind; 4] = [DbKind::Postgres, DbKind::Mysql, DbKind::Mssql, DbKind::Sqlite];

    pub fn label(self) -> &'static str {
        match self {
            DbKind::Postgres => "PostgreSQL",
            DbKind::Mysql => "MySQL / MariaDB",
            DbKind::Mssql => "SQL Server",
            DbKind::Sqlite => "SQLite",
        }
    }

    pub fn default_port(self) -> u16 {
        match self {
            DbKind::Postgres => 5432,
            DbKind::Mysql => 3306,
            DbKind::Mssql => 1433,
            DbKind::Sqlite => 0,
        }
    }

    pub fn is_file_based(self) -> bool {
        self == DbKind::Sqlite
    }

    /// Parse a CLI-friendly name (`pg`, `postgres`, `mariadb`, `sqlserver`, ...).
    pub fn parse(s: &str) -> Option<DbKind> {
        match s.to_ascii_lowercase().as_str() {
            "pg" | "postgres" | "postgresql" => Some(DbKind::Postgres),
            "mysql" | "mariadb" => Some(DbKind::Mysql),
            "mssql" | "sqlserver" | "sql-server" => Some(DbKind::Mssql),
            "sqlite" | "sqlite3" => Some(DbKind::Sqlite),
            _ => None,
        }
    }
}

/// TLS policy for a connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum TlsMode {
    /// Never use TLS.
    Disable,
    /// Use TLS when the server offers it, fall back to plain text.
    #[default]
    Prefer,
    /// Require TLS but do not verify the certificate (encrypts, does not authenticate).
    Require,
    /// Require TLS and verify the certificate chain against the CA.
    VerifyCa,
    /// Require TLS, verify the chain and the host name.
    VerifyFull,
}

impl TlsMode {
    pub const ALL: [TlsMode; 5] = [
        TlsMode::Disable,
        TlsMode::Prefer,
        TlsMode::Require,
        TlsMode::VerifyCa,
        TlsMode::VerifyFull,
    ];

    pub fn label(self) -> &'static str {
        match self {
            TlsMode::Disable => "disable",
            TlsMode::Prefer => "prefer",
            TlsMode::Require => "require",
            TlsMode::VerifyCa => "verify-ca",
            TlsMode::VerifyFull => "verify-full",
        }
    }

    pub fn parse(s: &str) -> Option<TlsMode> {
        TlsMode::ALL.into_iter().find(|m| m.label() == s)
    }
}

fn default_true() -> bool {
    true
}

fn default_timeout() -> u64 {
    10
}

/// A saved connection profile. The password is **never** part of this struct:
/// it lives in the OS keyring or the encrypted vault, keyed by `id`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub kind: DbKind,
    #[serde(default)]
    pub host: String,
    #[serde(default)]
    pub port: u16,
    /// Database name, or the file path for SQLite.
    #[serde(default)]
    pub database: String,
    #[serde(default)]
    pub user: String,
    #[serde(default)]
    pub tls: TlsMode,
    #[serde(default)]
    pub ca_cert: Option<String>,
    /// Safe by default: new profiles block anything but read queries.
    #[serde(default = "default_true")]
    pub read_only: bool,
    #[serde(default = "default_timeout")]
    pub connect_timeout_secs: u64,
}

impl Profile {
    pub fn new(name: &str, kind: DbKind) -> Self {
        Profile {
            id: uuid::Uuid::new_v4().to_string(),
            name: name.to_string(),
            kind,
            host: if kind.is_file_based() { String::new() } else { "127.0.0.1".into() },
            port: kind.default_port(),
            database: String::new(),
            user: String::new(),
            tls: TlsMode::Prefer,
            ca_cert: None,
            read_only: true,
            connect_timeout_secs: default_timeout(),
        }
    }

    /// Human-readable `host:port/db` line, safe to display (no secrets).
    pub fn endpoint(&self) -> String {
        if self.kind.is_file_based() {
            self.database.clone()
        } else if self.database.is_empty() {
            format!("{}:{}", self.host, self.port)
        } else {
            format!("{}:{}/{}", self.host, self.port, self.database)
        }
    }
}

/// A single result cell.
#[derive(Debug, Clone, PartialEq)]
pub enum Cell {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    /// Exact decimal kept as text so no precision is lost.
    Num(String),
    Text(String),
    /// Binary data, shown as a truncated hex string.
    Bytes(String),
}

impl Cell {
    pub fn display(&self) -> Cow<'_, str> {
        match self {
            Cell::Null => Cow::Borrowed("NULL"),
            Cell::Bool(b) => Cow::Borrowed(if *b { "true" } else { "false" }),
            Cell::Int(i) => Cow::Owned(i.to_string()),
            Cell::Float(f) => Cow::Owned(f.to_string()),
            Cell::Num(s) | Cell::Text(s) | Cell::Bytes(s) => Cow::Borrowed(s),
        }
    }

    /// Text used for exports: NULL becomes an empty string for CSV.
    pub fn export_text(&self) -> Cow<'_, str> {
        match self {
            Cell::Null => Cow::Borrowed(""),
            other => other.display(),
        }
    }

    pub fn is_null(&self) -> bool {
        matches!(self, Cell::Null)
    }

    pub fn is_numeric(&self) -> bool {
        matches!(self, Cell::Int(_) | Cell::Float(_) | Cell::Num(_))
    }
}

/// Output of one executed statement.
#[derive(Debug, Clone, Default)]
pub struct QueryOutput {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Cell>>,
    /// True when the row cap was hit and more rows existed.
    pub truncated: bool,
    /// Rows affected, for statements that return no result set.
    pub affected: Option<u64>,
    pub elapsed_ms: u128,
}

/// A table or view with its columns and indexes.
#[derive(Debug, Clone, PartialEq)]
pub struct TableInfo {
    pub schema: String,
    pub name: String,
    pub is_view: bool,
    pub columns: Vec<ColumnInfo>,
    pub indexes: Vec<IndexInfo>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ColumnInfo {
    pub name: String,
    pub data_type: String,
    pub nullable: bool,
    pub primary_key: bool,
    pub default: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct IndexInfo {
    pub name: String,
    pub columns: String,
    pub unique: bool,
    pub primary: bool,
}

/// What the server told us about itself during a connection test.
#[derive(Debug, Clone, Default)]
pub struct ServerInfo {
    pub version: String,
}
