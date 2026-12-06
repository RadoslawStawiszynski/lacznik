//! `lacznik` command line: manage profiles, test connections, run queries.

use clap::{Parser, Subcommand};
use lacznik::config::{Config, Paths};
use lacznik::export;
use lacznik::i18n::Lang;
use lacznik::model::{DbKind, Profile, TlsMode};
use lacznik::secrets::Store;
use lacznik::session::{Session, test_connection};
use std::io::Read;
use tokio_util::sync::CancellationToken;

#[derive(Parser)]
#[command(name = "lacznik", version, about = "Łącznik: a fast, safe database client (CLI)")]
struct Cli {
    /// Language of messages
    #[arg(long, global = true, default_value = "en", value_parser = ["en", "pl"])]
    lang: String,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// List saved profiles
    Profiles,
    /// Save a profile (the password is read from $LACZNIK_PASSWORD or stdin with --password-stdin)
    Add {
        name: String,
        /// postgres | mysql | mssql | sqlite
        #[arg(long)]
        kind: String,
        #[arg(long, default_value = "127.0.0.1")]
        host: String,
        #[arg(long)]
        port: Option<u16>,
        /// Database name, or file path for SQLite
        #[arg(long, default_value = "")]
        database: String,
        #[arg(long, default_value = "")]
        user: String,
        /// disable | prefer | require | verify-ca | verify-full
        #[arg(long, default_value = "prefer")]
        tls: String,
        #[arg(long)]
        ca_cert: Option<String>,
        /// Allow writes (profiles are read-only by default)
        #[arg(long)]
        read_write: bool,
        #[arg(long)]
        password_stdin: bool,
    },
    /// Create a SQLite demo database (fictional bookshop) and save a read-only profile for it
    Demo { path: String },
    /// Delete a profile and its stored password
    Remove { profile: String },
    /// Test a connection, step by step, with a plain-language diagnosis
    Test { profile: String },
    /// Run SQL and print the result
    Query {
        profile: String,
        sql: String,
        #[arg(long, conflicts_with = "json")]
        csv: bool,
        #[arg(long)]
        json: bool,
    },
}

fn password_from_env_or_stdin(stdin: bool) -> anyhow::Result<Option<String>> {
    if stdin {
        let mut s = String::new();
        std::io::stdin().read_to_string(&mut s)?;
        return Ok(Some(s.trim_end_matches(['\r', '\n']).to_string()));
    }
    Ok(std::env::var("LACZNIK_PASSWORD").ok())
}

fn unlock_if_needed(store: &Store) -> anyhow::Result<()> {
    if let Some(v) = &store.vault
        && !v.is_unlocked()
    {
        let master = match std::env::var("LACZNIK_MASTER_PASSWORD") {
            Ok(m) => m,
            Err(_) => rpassword::prompt_password("Master password for the encrypted vault: ")?,
        };
        v.unlock(&master)?;
    }
    Ok(())
}

fn find<'a>(cfg: &'a Config, name: &str) -> anyhow::Result<&'a Profile> {
    cfg.find(name).ok_or_else(|| anyhow::anyhow!("no such profile: {name} (see `lacznik profiles`)"))
}

fn stored_password(store: &Store, p: &Profile) -> anyhow::Result<Option<String>> {
    if p.kind.is_file_based() {
        return Ok(None);
    }
    unlock_if_needed(store)?;
    Ok(store.inner.get(&p.id)?)
}

#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    let lang = if cli.lang == "pl" { Lang::Pl } else { Lang::En };
    if let Err(e) = real_main(cli.cmd, lang).await {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

async fn real_main(cmd: Cmd, lang: Lang) -> anyhow::Result<()> {
    let paths = Paths::discover();
    let mut cfg = Config::load(&paths)?;
    match cmd {
        Cmd::Profiles => {
            for p in &cfg.profiles {
                println!(
                    "{:<20} {:<16} {:<40} {}",
                    p.name,
                    p.kind.label(),
                    p.endpoint(),
                    if p.read_only { "read-only" } else { "READ-WRITE" }
                );
            }
        }
        Cmd::Add { name, kind, host, port, database, user, tls, ca_cert, read_write, password_stdin } => {
            let kind = DbKind::parse(&kind).ok_or_else(|| anyhow::anyhow!("unknown kind `{kind}`"))?;
            let mut p = Profile::new(&name, kind);
            p.host = if kind.is_file_based() { String::new() } else { host };
            p.port = port.unwrap_or(kind.default_port());
            p.database = database;
            p.user = user;
            p.tls = TlsMode::parse(&tls).ok_or_else(|| anyhow::anyhow!("unknown TLS mode `{tls}`"))?;
            p.ca_cert = ca_cert;
            p.read_only = !read_write;
            if let Some(old) = cfg.profiles.iter().find(|x| x.name == name) {
                p.id = old.id.clone();
            }
            if let Some(pw) = password_from_env_or_stdin(password_stdin)? {
                let store = Store::open(&paths);
                unlock_if_needed(&store)?;
                store.inner.set(&p.id, &pw)?;
                eprintln!("password stored in: {}", store.backend_name());
            }
            cfg.upsert(p);
            cfg.save(&paths)?;
            println!("saved profile `{name}`");
        }
        Cmd::Demo { path } => {
            let abs = std::path::absolute(&path)?;
            lacznik::demo::create_sqlite(&abs).await?;
            let mut p = Profile::new("demo-bookshop", DbKind::Sqlite);
            p.database = abs.display().to_string();
            if let Some(old) = cfg.profiles.iter().find(|x| x.name == p.name) {
                p.id = old.id.clone();
            }
            cfg.upsert(p);
            cfg.save(&paths)?;
            println!("created {} and profile `demo-bookshop` (read-only)", abs.display());
        }
        Cmd::Remove { profile } => {
            let p = find(&cfg, &profile)?.clone();
            let store = Store::open(&paths);
            if !p.kind.is_file_based() {
                unlock_if_needed(&store)?;
                store.inner.delete(&p.id)?;
            }
            cfg.remove(&p.id);
            cfg.save(&paths)?;
            println!("removed `{}`", p.name);
        }
        Cmd::Test { profile } => {
            let p = find(&cfg, &profile)?.clone();
            let store = Store::open(&paths);
            let pw = stored_password(&store, &p)?;
            let r = test_connection(&p, pw).await;
            for s in &r.steps {
                println!("[{}] {:<28} {:>5} ms  {}", if s.ok { " ok " } else { "FAIL" }, lacznik::i18n::tr(lang, s.key), s.ms, s.detail);
            }
            match &r.error {
                None => println!("\n{}: {}", lacznik::i18n::tr(lang, "test_ok"), r.version.unwrap_or_default()),
                Some(e) => {
                    let x = e.explain(lang);
                    println!("\n{}\n{}\n\n{}: {}", x.title, x.hint, lacznik::i18n::tr(lang, "technical_details"), e.detail);
                    std::process::exit(2);
                }
            }
        }
        Cmd::Query { profile, sql, csv, json } => {
            let p = find(&cfg, &profile)?.clone();
            let store = Store::open(&paths);
            let pw = stored_password(&store, &p)?;
            let session = Session::new(p, pw);
            let cancel = CancellationToken::new();
            let c2 = cancel.clone();
            tokio::spawn(async move {
                let _ = tokio::signal::ctrl_c().await;
                c2.cancel();
            });
            let out = match session.execute(&sql, &cancel).await {
                Ok(o) => o,
                Err(e) => {
                    let x = e.explain(lang);
                    eprintln!("{}: {}\n{}", x.title, e.detail, x.hint);
                    std::process::exit(2);
                }
            };
            let stdout = std::io::stdout().lock();
            if csv {
                export::write_csv(&out, stdout)?;
            } else if json {
                export::write_json(&out, stdout)?;
                println!();
            } else if out.columns.is_empty() {
                println!("OK, {} rows affected", out.affected.unwrap_or(0));
            } else {
                print_table(&out);
            }
            if out.truncated {
                eprintln!("(truncated at {} rows)", out.rows.len());
            }
        }
    }
    Ok(())
}

fn print_table(out: &lacznik::model::QueryOutput) {
    let mut widths: Vec<usize> = out.columns.iter().map(|c| c.chars().count()).collect();
    for r in &out.rows {
        for (i, c) in r.iter().enumerate() {
            widths[i] = widths[i].max(c.display().chars().count().min(60));
        }
    }
    let line = |cells: Vec<String>| {
        let parts: Vec<String> = cells.iter().zip(&widths).map(|(c, w)| format!("{c:<w$}", w = *w)).collect();
        println!("{}", parts.join("  "));
    };
    line(out.columns.clone());
    println!("{}", widths.iter().map(|w| "-".repeat(*w)).collect::<Vec<_>>().join("  "));
    for r in &out.rows {
        line(r.iter().map(|c| c.display().chars().take(60).collect()).collect());
    }
    println!("\n({} rows, {} ms)", out.rows.len(), out.elapsed_ms);
}
