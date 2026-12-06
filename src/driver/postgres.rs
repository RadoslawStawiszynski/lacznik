use super::{Driver, RunOptions, hex_preview, is_numeric_type, version_sql};
use crate::error::DbError;
use crate::model::{Cell, DbKind, Profile, QueryOutput, ServerInfo, TlsMode};
use async_trait::async_trait;
use futures_util::StreamExt;
use sqlx::postgres::{PgConnectOptions, PgConnection, PgRow, PgSslMode};
use sqlx::{AssertSqlSafe, SqlSafeStr, Statement, Column, ConnectOptions, Row, TypeInfo};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

pub struct PgDriver {
    opts: PgConnectOptions,
    read_only: bool,
    timeout: Duration,
}

impl PgDriver {
    pub fn new(p: &Profile, password: Option<String>, timeout: Duration) -> Self {
        let mut o = PgConnectOptions::new().host(&p.host).port(p.port).application_name("lacznik");
        if !p.user.is_empty() {
            o = o.username(&p.user);
        }
        if let Some(pw) = &password {
            o = o.password(pw);
        }
        if !p.database.is_empty() {
            o = o.database(&p.database);
        }
        o = o.ssl_mode(match p.tls {
            TlsMode::Disable => PgSslMode::Disable,
            TlsMode::Prefer => PgSslMode::Prefer,
            TlsMode::Require => PgSslMode::Require,
            TlsMode::VerifyCa => PgSslMode::VerifyCa,
            TlsMode::VerifyFull => PgSslMode::VerifyFull,
        });
        if let Some(ca) = p.ca_cert.as_deref().filter(|c| !c.is_empty()) {
            o = o.ssl_root_cert(ca);
        }
        PgDriver { opts: o, read_only: p.read_only, timeout }
    }

    async fn connect(&self) -> Result<PgConnection, DbError> {
        let mut c = tokio::time::timeout(self.timeout, self.opts.connect())
            .await
            .map_err(|_| DbError::timeout("connect"))??;
        if self.read_only {
            sqlx::raw_sql("SET default_transaction_read_only = on").execute(&mut c).await?;
        }
        Ok(c)
    }
}

fn cell(row: &PgRow, i: usize) -> Cell {
    let ty = row.column(i).type_info().name().to_string();
    match row.try_get_unchecked::<Option<String>, _>(i) {
        Ok(None) => Cell::Null,
        Ok(Some(s)) => match ty.as_str() {
            "BOOL" => Cell::Bool(s == "t" || s == "true"),
            "BYTEA" => Cell::Bytes(truncate_bytea(&s)),
            t if is_numeric_type(t) => Cell::Num(s),
            _ => Cell::Text(s),
        },
        Err(_) => Cell::Text(format!("<{}>", ty.to_lowercase())),
    }
}

/// PostgreSQL renders bytea as `\xDEADBEEF`; keep only a preview.
fn truncate_bytea(s: &str) -> String {
    match s.strip_prefix("\\x") {
        Some(hex) if hex.len() / 2 > 32 => {
            let bytes: Vec<u8> = (0..64).filter_map(|i| u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok()).collect();
            format!("{} ({} bytes)", hex_preview(&bytes[..32]), hex.len() / 2)
        }
        Some(hex) => format!("0x{hex}"),
        None => s.to_string(),
    }
}

async fn exec(conn: &mut PgConnection, sql: &str, opts: RunOptions) -> Result<QueryOutput, DbError> {
    use either::Either;
    let started = Instant::now();
    let mut out = QueryOutput::default();
    let mut affected = 0u64;
    {
        let mut stream = sqlx::raw_sql(AssertSqlSafe(sql.to_string())).fetch_many(&mut *conn);
        while let Some(item) = stream.next().await {
            match item? {
                Either::Left(done) => affected += done.rows_affected(),
                Either::Right(row) => {
                    if out.columns.is_empty() {
                        out.columns = row.columns().iter().map(|c| c.name().to_string()).collect();
                    }
                    if out.rows.len() >= opts.max_rows {
                        out.truncated = true;
                        break;
                    }
                    out.rows.push((0..row.len()).map(|i| cell(&row, i)).collect());
                }
            }
        }
    }
    if out.columns.is_empty() && opts.expect_rows {
        // Empty result set: ask the server for the column names.
        if let Ok(stmt) = sqlx::Executor::prepare(&mut *conn, AssertSqlSafe(sql.to_string()).into_sql_str()).await {
            out.columns = stmt.columns().iter().map(|c| c.name().to_string()).collect();
        }
    }
    if out.columns.is_empty() {
        out.affected = Some(affected);
    }
    out.elapsed_ms = started.elapsed().as_millis();
    Ok(out)
}

#[async_trait]
impl Driver for PgDriver {
    fn kind(&self) -> DbKind {
        DbKind::Postgres
    }

    async fn run(&self, sql: &str, opts: RunOptions, cancel: &CancellationToken) -> Result<QueryOutput, DbError> {
        let mut conn = self.connect().await?;
        let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()").fetch_one(&mut conn).await?;
        tokio::select! {
            r = exec(&mut conn, sql, opts) => r,
            _ = cancel.cancelled() => {
                // Ask the server to stop the statement from a second connection.
                if let Ok(mut c2) = self.connect().await {
                    let _ = sqlx::query("SELECT pg_cancel_backend($1)").bind(pid).execute(&mut c2).await;
                }
                Err(DbError::cancelled())
            }
        }
    }

    async fn ping(&self) -> Result<ServerInfo, DbError> {
        let mut conn = self.connect().await?;
        let v: String = sqlx::query_scalar(version_sql(DbKind::Postgres)).fetch_one(&mut conn).await?;
        Ok(ServerInfo { version: v })
    }
}
