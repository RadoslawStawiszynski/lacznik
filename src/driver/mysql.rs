use super::{Driver, RunOptions, hex_preview, is_numeric_type, version_sql};
use crate::error::DbError;
use crate::model::{Cell, DbKind, Profile, QueryOutput, ServerInfo, TlsMode};
use async_trait::async_trait;
use futures_util::StreamExt;
use sqlx::mysql::{MySqlConnectOptions, MySqlConnection, MySqlRow, MySqlSslMode};
use sqlx::{AssertSqlSafe, SqlSafeStr, Statement, Column, ConnectOptions, Row, TypeInfo};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

pub struct MyDriver {
    opts: MySqlConnectOptions,
    read_only: bool,
    timeout: Duration,
}

impl MyDriver {
    pub fn new(p: &Profile, password: Option<String>, timeout: Duration) -> Self {
        let mut o = MySqlConnectOptions::new().host(&p.host).port(p.port);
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
            TlsMode::Disable => MySqlSslMode::Disabled,
            TlsMode::Prefer => MySqlSslMode::Preferred,
            TlsMode::Require => MySqlSslMode::Required,
            TlsMode::VerifyCa => MySqlSslMode::VerifyCa,
            TlsMode::VerifyFull => MySqlSslMode::VerifyIdentity,
        });
        if let Some(ca) = p.ca_cert.as_deref().filter(|c| !c.is_empty()) {
            o = o.ssl_ca(ca);
        }
        MyDriver { opts: o, read_only: p.read_only, timeout }
    }

    async fn connect(&self) -> Result<MySqlConnection, DbError> {
        let mut c = tokio::time::timeout(self.timeout, self.opts.connect())
            .await
            .map_err(|_| DbError::timeout("connect"))??;
        if self.read_only {
            sqlx::raw_sql("SET SESSION TRANSACTION READ ONLY").execute(&mut c).await?;
        }
        Ok(c)
    }
}

fn cell(row: &MySqlRow, i: usize) -> Cell {
    let ty = row.column(i).type_info().name().to_string();
    if ty.contains("BLOB") || ty.contains("BINARY") {
        return match row.try_get_unchecked::<Option<Vec<u8>>, _>(i) {
            Ok(None) => Cell::Null,
            Ok(Some(b)) => match String::from_utf8(b) {
                Ok(s) => Cell::Text(s),
                Err(e) => Cell::Bytes(hex_preview(e.as_bytes())),
            },
            Err(_) => Cell::Text(format!("<{}>", ty.to_lowercase())),
        };
    }
    match row.try_get_unchecked::<Option<String>, _>(i) {
        Ok(None) => Cell::Null,
        Ok(Some(s)) if is_numeric_type(&ty) => Cell::Num(s),
        Ok(Some(s)) => Cell::Text(s),
        Err(_) => Cell::Text(format!("<{}>", ty.to_lowercase())),
    }
}

async fn exec(conn: &mut MySqlConnection, sql: &str, opts: RunOptions) -> Result<QueryOutput, DbError> {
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
impl Driver for MyDriver {
    fn kind(&self) -> DbKind {
        DbKind::Mysql
    }

    async fn run(&self, sql: &str, opts: RunOptions, cancel: &CancellationToken) -> Result<QueryOutput, DbError> {
        let mut conn = self.connect().await?;
        let id: u64 = sqlx::query_scalar("SELECT CONNECTION_ID()").fetch_one(&mut conn).await?;
        tokio::select! {
            r = exec(&mut conn, sql, opts) => r,
            _ = cancel.cancelled() => {
                if let Ok(mut c2) = self.connect().await {
                    let _ = sqlx::raw_sql(AssertSqlSafe(format!("KILL QUERY {id}"))).execute(&mut c2).await;
                }
                Err(DbError::cancelled())
            }
        }
    }

    async fn ping(&self) -> Result<ServerInfo, DbError> {
        let mut conn = self.connect().await?;
        let v: String = sqlx::query_scalar(version_sql(DbKind::Mysql)).fetch_one(&mut conn).await?;
        Ok(ServerInfo { version: v })
    }
}
