use super::{Driver, RunOptions, hex_preview, version_sql};
use crate::error::{DbError, ErrorKind};
use crate::model::{Cell, DbKind, Profile, QueryOutput, ServerInfo, TlsMode};
use async_trait::async_trait;
use futures_util::TryStreamExt;
use tiberius::{AuthMethod, Client, ColumnData, Config, EncryptionLevel, FromSql, QueryItem};
use tokio::net::TcpStream;
use tokio_util::compat::{Compat, TokioAsyncWriteCompatExt};
use tokio_util::sync::CancellationToken;
use std::time::{Duration, Instant};

type MsClient = Client<Compat<TcpStream>>;

pub struct MsDriver {
    config: Config,
    addr: String,
    timeout: Duration,
}

impl MsDriver {
    pub fn new(p: &Profile, password: Option<String>, timeout: Duration) -> Self {
        let mut c = Config::new();
        c.host(&p.host);
        c.port(p.port);
        c.application_name("lacznik");
        if !p.database.is_empty() {
            c.database(&p.database);
        }
        c.authentication(AuthMethod::sql_server(&p.user, password.unwrap_or_default()));
        c.readonly(p.read_only);
        match p.tls {
            TlsMode::Disable => c.encryption(EncryptionLevel::NotSupported),
            TlsMode::Prefer => {
                c.encryption(EncryptionLevel::On);
                c.trust_cert();
            }
            TlsMode::Require => {
                c.encryption(EncryptionLevel::Required);
                c.trust_cert();
            }
            TlsMode::VerifyCa | TlsMode::VerifyFull => {
                c.encryption(EncryptionLevel::Required);
                if let Some(ca) = p.ca_cert.as_deref().filter(|c| !c.is_empty()) {
                    c.trust_cert_ca(ca);
                }
            }
        }
        let addr = c.get_addr();
        MsDriver { config: c, addr, timeout }
    }

    async fn connect(&self) -> Result<MsClient, DbError> {
        let fut = async {
            let tcp = TcpStream::connect(&self.addr).await.map_err(|e| DbError::classify(None, &e.to_string(), Some(e.kind())))?;
            tcp.set_nodelay(true).ok();
            Ok::<_, DbError>(Client::connect(self.config.clone(), tcp.compat_write()).await?)
        };
        tokio::time::timeout(self.timeout, fut).await.map_err(|_| DbError::timeout("connect"))?
    }
}

fn cell(data: &ColumnData<'static>) -> Cell {
    use chrono::{DateTime, FixedOffset, NaiveDate, NaiveDateTime, NaiveTime};
    macro_rules! temporal {
        ($t:ty, $fmt:expr) => {
            match <$t>::from_sql(data) {
                Ok(Some(v)) => Cell::Text(v.format($fmt).to_string()),
                Ok(None) => Cell::Null,
                Err(_) => Cell::Text("<datetime>".into()),
            }
        };
    }
    match data {
        ColumnData::U8(v) => v.map(|x| Cell::Int(x.into())).unwrap_or(Cell::Null),
        ColumnData::I16(v) => v.map(|x| Cell::Int(x.into())).unwrap_or(Cell::Null),
        ColumnData::I32(v) => v.map(|x| Cell::Int(x.into())).unwrap_or(Cell::Null),
        ColumnData::I64(v) => v.map(Cell::Int).unwrap_or(Cell::Null),
        ColumnData::F32(v) => v.map(|x| Cell::Float(x.into())).unwrap_or(Cell::Null),
        ColumnData::F64(v) => v.map(Cell::Float).unwrap_or(Cell::Null),
        ColumnData::Bit(v) => v.map(Cell::Bool).unwrap_or(Cell::Null),
        ColumnData::String(v) => v.as_ref().map(|s| Cell::Text(s.to_string())).unwrap_or(Cell::Null),
        ColumnData::Guid(v) => v.map(|g| Cell::Text(g.to_string())).unwrap_or(Cell::Null),
        ColumnData::Binary(v) => v.as_ref().map(|b| Cell::Bytes(hex_preview(b))).unwrap_or(Cell::Null),
        ColumnData::Numeric(v) => v.map(|n| Cell::Num(n.to_string())).unwrap_or(Cell::Null),
        ColumnData::Xml(v) => v.as_ref().map(|x| Cell::Text(x.as_ref().to_string())).unwrap_or(Cell::Null),
        ColumnData::DateTime(_) | ColumnData::SmallDateTime(_) | ColumnData::DateTime2(_) => {
            temporal!(NaiveDateTime, "%Y-%m-%d %H:%M:%S%.f")
        }
        ColumnData::Date(_) => temporal!(NaiveDate, "%Y-%m-%d"),
        ColumnData::Time(_) => temporal!(NaiveTime, "%H:%M:%S%.f"),
        ColumnData::DateTimeOffset(_) => temporal!(DateTime<FixedOffset>, "%Y-%m-%d %H:%M:%S%.f %:z"),
    }
}

fn is_dml(sql: &str) -> bool {
    let w = sql.trim_start().split_whitespace().next().unwrap_or("").to_ascii_lowercase();
    matches!(w.as_str(), "insert" | "update" | "delete" | "merge")
}

async fn exec(client: &mut MsClient, sql: &str, opts: RunOptions) -> Result<QueryOutput, DbError> {
    let started = Instant::now();
    let mut out = QueryOutput::default();
    if opts.expect_rows {
        let mut stream = client.simple_query(sql).await?;
        let mut seen_meta = false;
        while let Some(item) = stream.try_next().await? {
            match item {
                QueryItem::Metadata(m) => {
                    if seen_meta {
                        break; // only the first result set is shown
                    }
                    seen_meta = true;
                    out.columns = m.columns().iter().map(|c| c.name().to_string()).collect();
                }
                QueryItem::Row(row) => {
                    if out.rows.len() >= opts.max_rows {
                        out.truncated = true;
                        break;
                    }
                    out.rows.push(row.cells().map(|(_, d)| cell(d)).collect());
                }
            }
        }
        if !seen_meta {
            out.affected = Some(0);
        }
    } else if is_dml(sql) {
        let res = client.execute(sql, &[]).await?;
        out.affected = Some(res.total());
    } else {
        // DDL such as CREATE VIEW must be the first statement of a batch, which
        // `execute` (sp_executesql) cannot guarantee; send it as a plain batch.
        client.simple_query(sql).await?.into_results().await?;
        out.affected = Some(0);
    }
    out.elapsed_ms = started.elapsed().as_millis();
    Ok(out)
}

#[async_trait]
impl Driver for MsDriver {
    fn kind(&self) -> DbKind {
        DbKind::Mssql
    }

    async fn run(&self, sql: &str, opts: RunOptions, cancel: &CancellationToken) -> Result<QueryOutput, DbError> {
        let mut client = self.connect().await?;
        let spid: i16 = client
            .simple_query("SELECT @@SPID")
            .await?
            .into_row()
            .await?
            .and_then(|r| r.get::<i16, _>(0))
            .unwrap_or(0);
        tokio::select! {
            r = exec(&mut client, sql, opts) => r,
            _ = cancel.cancelled() => {
                if spid > 0 {
                    if let Ok(mut c2) = self.connect().await {
                        let _ = c2.simple_query(format!("KILL {spid}")).await;
                    }
                }
                Err(DbError::cancelled())
            }
        }
    }

    async fn ping(&self) -> Result<ServerInfo, DbError> {
        let mut client = self.connect().await?;
        let row = client
            .simple_query(version_sql(DbKind::Mssql))
            .await?
            .into_row()
            .await?
            .ok_or_else(|| DbError::new(ErrorKind::Other, "empty reply"))?;
        let v: &str = row.get(0).unwrap_or("SQL Server");
        Ok(ServerInfo { version: v.lines().next().unwrap_or(v).to_string() })
    }
}
