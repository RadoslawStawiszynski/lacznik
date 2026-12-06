use super::{Driver, RunOptions, hex_preview, version_sql};
use crate::error::{DbError, ErrorKind};
use crate::model::{Cell, DbKind, Profile, QueryOutput, ServerInfo};
use async_trait::async_trait;
use futures_util::StreamExt;
use sqlx::sqlite::{SqliteConnectOptions, SqliteConnection, SqliteRow};
use sqlx::{AssertSqlSafe, SqlSafeStr, Statement, Column, ConnectOptions, Row, TypeInfo, ValueRef};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

pub struct LiteDriver {
    path: PathBuf,
    read_only: bool,
    timeout: Duration,
}

impl LiteDriver {
    pub fn new(p: &Profile, timeout: Duration) -> Self {
        LiteDriver { path: PathBuf::from(&p.database), read_only: p.read_only, timeout }
    }

    async fn connect(&self) -> Result<SqliteConnection, DbError> {
        if !self.path.exists() {
            return Err(DbError::new(ErrorKind::FileNotFound, format!("no such file: {}", self.path.display())));
        }
        let o = SqliteConnectOptions::new().filename(&self.path).read_only(self.read_only).create_if_missing(false);
        let mut c = tokio::time::timeout(self.timeout, o.connect()).await.map_err(|_| DbError::timeout("open"))??;
        if self.read_only {
            sqlx::raw_sql("PRAGMA query_only = ON").execute(&mut c).await?;
        }
        Ok(c)
    }
}

fn cell(row: &SqliteRow, i: usize) -> Cell {
    let Ok(raw) = row.try_get_raw(i) else {
        return Cell::Null;
    };
    if raw.is_null() {
        return Cell::Null;
    }
    let ty = raw.type_info().name().to_ascii_uppercase();
    drop(raw);
    match ty.as_str() {
        "INTEGER" | "INT" | "INT8" | "BOOLEAN" => {
            row.try_get_unchecked::<i64, _>(i).map(Cell::Int).unwrap_or_else(|_| Cell::Text("<int>".into()))
        }
        "REAL" | "FLOAT" | "DOUBLE" => {
            row.try_get_unchecked::<f64, _>(i).map(Cell::Float).unwrap_or_else(|_| Cell::Text("<real>".into()))
        }
        "BLOB" => match row.try_get_unchecked::<Vec<u8>, _>(i) {
            Ok(b) => Cell::Bytes(hex_preview(&b)),
            Err(_) => Cell::Text("<blob>".into()),
        },
        _ => row.try_get_unchecked::<String, _>(i).map(Cell::Text).unwrap_or_else(|_| Cell::Text(format!("<{}>", ty.to_lowercase()))),
    }
}

async fn exec(conn: &mut SqliteConnection, sql: &str, opts: RunOptions) -> Result<QueryOutput, DbError> {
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
impl Driver for LiteDriver {
    fn kind(&self) -> DbKind {
        DbKind::Sqlite
    }

    /// SQLite has no server to ask, so cancelling drops the future and the
    /// connection; the worker thread finishes the current step in the background.
    async fn run(&self, sql: &str, opts: RunOptions, cancel: &CancellationToken) -> Result<QueryOutput, DbError> {
        let mut conn = self.connect().await?;
        tokio::select! {
            r = exec(&mut conn, sql, opts) => r,
            _ = cancel.cancelled() => Err(DbError::cancelled()),
        }
    }

    async fn ping(&self) -> Result<ServerInfo, DbError> {
        let mut conn = self.connect().await?;
        let v: String = sqlx::query_scalar(version_sql(DbKind::Sqlite)).fetch_one(&mut conn).await?;
        Ok(ServerInfo { version: v })
    }
}
