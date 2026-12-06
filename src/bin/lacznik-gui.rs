//! Łącznik desktop GUI.
//!
//! `lacznik-gui`                     normal start
//! `lacznik-gui --demo`              temp config + a fictional SQLite bookshop (nothing real is touched)
//! `lacznik-gui --screenshots DIR`   demo mode + scripted walk that saves PNG screenshots, then exits

use lacznik::config::{Config, Paths};
use lacznik::model::{DbKind, Profile};

fn main() -> eframe::Result {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let shots_dir = args.iter().position(|a| a == "--screenshots").and_then(|i| args.get(i + 1)).map(std::path::PathBuf::from);
    let demo = args.iter().any(|a| a == "--demo") || shots_dir.is_some();

    if !demo {
        return lacznik::gui::run(Paths::discover(), None);
    }

    let dir = std::env::temp_dir().join(format!("lacznik-demo-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let paths = Paths::in_dir(&dir);
    let db = dir.join("bookshop.db");
    let rt = tokio::runtime::Runtime::new().expect("runtime");
    rt.block_on(lacznik::demo::create_sqlite(&db)).expect("demo database");
    let mut p = Profile::new("Księgarnia Pod Kotem (demo)", DbKind::Sqlite);
    p.database = db.display().to_string();
    let id = p.id.clone();
    let mut cfg = Config::default();
    cfg.upsert(p);
    cfg.save(&paths).expect("config");
    // Never touch the real keyring in demo mode.
    // SAFETY: set before any other thread is started.
    unsafe { std::env::set_var("LACZNIK_SECRETS", "vault") };
    let shots = shots_dir.map(|d| lacznik::gui::Shots::new(d, id));
    let res = lacznik::gui::run(paths, shots);
    let _ = std::fs::remove_dir_all(&dir);
    res
}
