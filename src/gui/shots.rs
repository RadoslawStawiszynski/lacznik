//! Scripted walk through the UI that saves screenshots (`lacznik-gui --screenshots DIR`).
//! The screenshots come from egui's own renderer, so nothing outside the window is captured.

use super::{App, ProfileForm, TestState};
use crate::config::Theme;
use crate::i18n::Lang;
use crate::model::{DbKind, Profile};
use eframe::egui;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

pub struct Shots {
    pub dir: PathBuf,
    pub demo_profile_id: String,
    step: usize,
    phase: Phase,
    frames: u32,
    saved: Arc<AtomicBool>,
}

enum Phase {
    Act,
    Wait,
    Saving,
}

impl Shots {
    pub fn new(dir: PathBuf, demo_profile_id: String) -> Shots {
        Shots { dir, demo_profile_id, step: 0, phase: Phase::Act, frames: 0, saved: Arc::new(AtomicBool::new(false)) }
    }
}

const NAMES: [&str; 6] =
    ["01-main-dark", "02-connection-test-error", "03-read-only-block", "04-100k-rows", "05-light-polish", "06-table-preview"];

pub fn drive(app: &mut App, ctx: &egui::Context) {
    let Some(mut s) = app.shots.take() else { return };
    ctx.request_repaint();
    s.frames += 1;
    let idle = app.running.is_none() && !app.connecting;
    match s.phase {
        Phase::Act => {
            // Step 0 waits for the connection that was started below.
            if s.step == 0 && s.frames == 3 {
                let id = s.demo_profile_id.clone();
                app.connect(ctx, &id);
            }
            if s.step == 0 && s.frames > 5 && idle && app.conn.is_some() {
                app.sql = "SELECT b.title, a.name AS author, b.price, b.published, b.in_stock\nFROM books b\nJOIN authors a ON a.id = b.author_id\nWHERE b.price > 30\nORDER BY b.price DESC;".into();
                let sql = app.sql.clone();
                app.run_sql(ctx, sql);
                s.phase = Phase::Wait;
                s.frames = 0;
            }
            if s.step == 1 {
                let mut p = Profile::new("Production PG (demo)", DbKind::Postgres);
                p.host = "127.0.0.1".into();
                p.port = 1; // nothing listens here: shows the human-readable explanation
                p.database = "shop".into();
                p.user = "app".into();
                let mut f = ProfileForm::new(p, true);
                f.password = "not-a-real-password".into();
                app.form = Some(f);
                app.test_form(ctx);
                s.phase = Phase::Wait;
                s.frames = 0;
            }
            if s.step == 2 {
                app.form = None;
                app.sql = "DELETE FROM books WHERE in_stock = 0;".into();
                let sql = app.sql.clone();
                app.run_sql(ctx, sql);
                s.phase = Phase::Wait;
                s.frames = 0;
            }
            if s.step == 3 {
                app.sql = crate::demo::hundred_thousand_rows_sql(DbKind::Sqlite).to_string();
                let sql = app.sql.clone();
                app.run_sql(ctx, sql);
                s.phase = Phase::Wait;
                s.frames = 0;
            }
            if s.step == 4 {
                app.cfg.settings.theme = Theme::Light;
                app.cfg.settings.lang = Lang::Pl;
                super::theme::apply(ctx, Theme::Light);
                app.sql = "SELECT name AS autor, country AS kraj, born AS rok_urodzenia\nFROM authors\nORDER BY born;".into();
                let sql = app.sql.clone();
                app.run_sql(ctx, sql);
                s.phase = Phase::Wait;
                s.frames = 0;
            }
            if s.step == 5 {
                app.cfg.settings.theme = Theme::Dark;
                app.cfg.settings.lang = Lang::En;
                super::theme::apply(ctx, Theme::Dark);
                app.load_preview(ctx, "main", "books", 0);
                s.phase = Phase::Wait;
                s.frames = 0;
            }
        }
        Phase::Wait => {
            let ready = match s.step {
                1 => matches!(app.form.as_ref().map(|f| &f.test), Some(TestState::Done(_))),
                2 => idle && app.error.is_some(),
                _ => idle && app.results.is_some(),
            };
            if ready && s.frames > 20 {
                s.saved.store(false, Ordering::SeqCst);
                let (dir, name, flag) = (s.dir.clone(), NAMES[s.step], s.saved.clone());
                ctx.request_screenshot(move |img| {
                    let (w, h) = (img.width() as u32, img.height() as u32);
                    let rgba: Vec<u8> = img.pixels().iter().flat_map(|c| c.to_array()).collect();
                    if let Some(buf) = image::RgbaImage::from_raw(w, h, rgba) {
                        let _ = std::fs::create_dir_all(&dir);
                        let _ = buf.save(dir.join(format!("{name}.png")));
                    }
                    flag.store(true, Ordering::SeqCst);
                });
                s.phase = Phase::Saving;
            }
        }
        Phase::Saving => {
            if s.saved.load(Ordering::SeqCst) {
                s.step += 1;
                s.frames = 0;
                s.phase = Phase::Act;
                if s.step >= NAMES.len() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    return;
                }
            }
        }
    }
    app.shots = Some(s);
}
