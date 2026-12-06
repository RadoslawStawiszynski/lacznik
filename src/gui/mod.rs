//! The egui/eframe desktop GUI.

pub mod highlight;
mod shots;
pub mod theme;

use crate::config::{Config, Paths, Theme};
use crate::error::DbError;
use crate::export;
use crate::history::{self, HistoryEntry};
use crate::i18n::{Lang, tr};
use crate::model::{Cell, DbKind, Profile, QueryOutput, TableInfo, TlsMode};
use crate::secrets::Store;
use crate::session::{Session, TestReport, test_connection};
use eframe::egui::{self, Align, Color32, Layout, RichText};
use egui_extras::{Column, TableBuilder};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender};
use theme::{Palette, palette, tok_color};
use tokio_util::sync::CancellationToken;

const PAGE_SIZE: usize = 100;

enum Msg {
    Tested(TestReport),
    Connected { profile: Profile, session: Arc<Session>, schema: Vec<TableInfo>, databases: Vec<String> },
    ConnectFailed(DbError),
    Query { sql: String, result: Result<QueryOutput, DbError> },
    Preview { meta: PreviewMeta, result: Result<(QueryOutput, Option<u64>), DbError> },
    Schema(Result<Vec<TableInfo>, DbError>),
}

#[derive(Clone, Debug, PartialEq)]
struct PreviewMeta {
    schema: String,
    table: String,
    page: usize,
    total: Option<u64>,
}

struct Conn {
    profile: Profile,
    session: Arc<Session>,
    schema: Vec<TableInfo>,
    databases: Vec<String>,
}

enum TestState {
    Idle,
    Running,
    Done(TestReport),
}

struct ProfileForm {
    profile: Profile,
    is_new: bool,
    port: String,
    timeout: String,
    password: String,
    test: TestState,
}

impl ProfileForm {
    fn new(profile: Profile, is_new: bool) -> Self {
        ProfileForm {
            port: profile.port.to_string(),
            timeout: profile.connect_timeout_secs.to_string(),
            profile,
            is_new,
            password: String::new(),
            test: TestState::Idle,
        }
    }

    /// The profile as typed, with numeric fields parsed leniently.
    fn current(&self) -> Profile {
        let mut p = self.profile.clone();
        p.port = self.port.trim().parse().unwrap_or(p.kind.default_port());
        p.connect_timeout_secs = self.timeout.trim().parse().unwrap_or(10);
        p
    }
}

#[derive(Clone)]
enum Pending {
    Connect(String),
    Test,
    Save,
}

struct ExportDialog {
    json: bool,
    path: String,
    message: Option<String>,
}

pub struct App {
    rt: tokio::runtime::Runtime,
    paths: Paths,
    cfg: Config,
    store: Store,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,

    conn: Option<Conn>,
    connecting: bool,
    form: Option<ProfileForm>,
    confirm_delete: Option<String>,
    unlock: Option<(String, Option<String>, Pending)>,
    export: Option<ExportDialog>,

    sql: String,
    selection: Option<String>,
    results: Option<QueryOutput>,
    result_gen: u64,
    error: Option<DbError>,
    preview: Option<PreviewMeta>,
    selected: Option<(usize, usize)>,
    running: Option<CancellationToken>,
    history: Vec<HistoryEntry>,
    show_history: bool,
    toast: Option<(String, std::time::Instant)>,

    pub(crate) shots: Option<shots::Shots>,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, paths: Paths, shots: Option<shots::Shots>) -> App {
        let cfg = Config::load(&paths).unwrap_or_default();
        theme::apply(&cc.egui_ctx, cfg.settings.theme);
        let (tx, rx) = std::sync::mpsc::channel();
        let store = Store::open(&paths);
        let history = history::load(&paths.history_file());
        App {
            rt: tokio::runtime::Builder::new_multi_thread().worker_threads(4).enable_all().build().expect("tokio runtime"),
            paths,
            cfg,
            store,
            tx,
            rx,
            conn: None,
            connecting: false,
            form: None,
            confirm_delete: None,
            unlock: None,
            export: None,
            sql: "SELECT * FROM books\nORDER BY price DESC;".into(),
            selection: None,
            results: None,
            result_gen: 0,
            error: None,
            preview: None,
            selected: None,
            running: None,
            history,
            show_history: false,
            toast: None,
            shots,
        }
    }

    fn lang(&self) -> Lang {
        self.cfg.settings.lang
    }

    fn t(&self, key: &'static str) -> &'static str {
        tr(self.lang(), key)
    }

    fn pal(&self) -> Palette {
        palette(self.cfg.settings.theme)
    }

    fn save_cfg(&mut self) {
        if let Err(e) = self.cfg.save(&self.paths) {
            self.toast(format!("config: {e}"));
        }
    }

    fn toast(&mut self, s: String) {
        self.toast = Some((s, std::time::Instant::now()));
    }

    // ------------------------------------------------------------ async glue

    fn spawn<F: std::future::Future<Output = ()> + Send + 'static>(&self, ctx: &egui::Context, f: impl FnOnce(Sender<Msg>) -> F) {
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let fut = f(tx);
        self.rt.spawn(async move {
            fut.await;
            ctx.request_repaint();
        });
    }

    /// Returns false (and opens the unlock dialog) when the encrypted vault is locked.
    fn ensure_unlocked(&mut self, pending: Pending) -> bool {
        if self.store.needs_unlock() {
            self.unlock = Some((String::new(), None, pending));
            false
        } else {
            true
        }
    }

    fn connect(&mut self, ctx: &egui::Context, id: &str) {
        let Some(profile) = self.cfg.find(id).cloned() else { return };
        if !profile.kind.is_file_based() && !self.ensure_unlocked(Pending::Connect(id.to_string())) {
            return;
        }
        self.connecting = true;
        self.error = None;
        let store = self.store.inner.clone();
        self.spawn(ctx, |tx| async move {
            let pw = if profile.kind.is_file_based() {
                None
            } else {
                let (s, pid) = (store, profile.id.clone());
                tokio::task::spawn_blocking(move || s.get(&pid)).await.ok().and_then(|r| r.ok()).flatten()
            };
            let session = Arc::new(Session::new(profile.clone(), pw));
            let msg = match session.schema().await {
                Ok(schema) => {
                    let databases = session.databases().await.unwrap_or_default();
                    Msg::Connected { profile, session, schema, databases }
                }
                Err(e) => Msg::ConnectFailed(e),
            };
            let _ = tx.send(msg);
        });
    }

    fn switch_database(&mut self, ctx: &egui::Context, db: &str) {
        let Some(c) = &self.conn else { return };
        let mut p = c.profile.clone();
        p.database = db.to_string();
        // Connect with a transient profile that keeps the same id (and thus the same stored password).
        let store = self.store.inner.clone();
        self.connecting = true;
        self.spawn(ctx, |tx| async move {
            let (s, pid) = (store, p.id.clone());
            let pw = tokio::task::spawn_blocking(move || s.get(&pid)).await.ok().and_then(|r| r.ok()).flatten();
            let session = Arc::new(Session::new(p.clone(), pw));
            let msg = match session.schema().await {
                Ok(schema) => {
                    let databases = session.databases().await.unwrap_or_default();
                    Msg::Connected { profile: p, session, schema, databases }
                }
                Err(e) => Msg::ConnectFailed(e),
            };
            let _ = tx.send(msg);
        });
    }

    fn run_sql(&mut self, ctx: &egui::Context, sql: String) {
        let Some(c) = &self.conn else { return };
        if self.running.is_some() || sql.trim().is_empty() {
            return;
        }
        let token = CancellationToken::new();
        self.running = Some(token.clone());
        self.error = None;
        let session = c.session.clone();
        self.spawn(ctx, |tx| async move {
            let result = session.execute(&sql, &token).await;
            let _ = tx.send(Msg::Query { sql, result });
        });
    }

    fn load_preview(&mut self, ctx: &egui::Context, schema: &str, table: &str, page: usize) {
        let Some(c) = &self.conn else { return };
        if self.running.is_some() {
            return;
        }
        self.running = Some(CancellationToken::new());
        self.error = None;
        let session = c.session.clone();
        let meta = PreviewMeta { schema: schema.to_string(), table: table.to_string(), page, total: None };
        self.spawn(ctx, |tx| async move {
            let result = session.preview(&meta.schema, &meta.table, meta.page, PAGE_SIZE).await;
            let _ = tx.send(Msg::Preview { meta, result });
        });
    }

    fn test_form(&mut self, ctx: &egui::Context) {
        let Some(f) = &self.form else { return };
        let needs_stored = f.password.is_empty() && !f.is_new && !f.profile.kind.is_file_based();
        if needs_stored && !self.ensure_unlocked(Pending::Test) {
            return;
        }
        let Some(f) = &mut self.form else { return };
        f.test = TestState::Running;
        let (p, typed) = (f.current(), f.password.clone());
        let store = self.store.inner.clone();
        self.spawn(ctx, |tx| async move {
            let pw = if !typed.is_empty() {
                Some(typed)
            } else {
                let (s, pid) = (store, p.id.clone());
                tokio::task::spawn_blocking(move || s.get(&pid)).await.ok().and_then(|r| r.ok()).flatten()
            };
            let _ = tx.send(Msg::Tested(test_connection(&p, pw).await));
        });
    }

    fn save_form(&mut self) {
        let Some(f) = &self.form else { return };
        if !f.password.is_empty() && !self.ensure_unlocked(Pending::Save) {
            return;
        }
        let Some(f) = self.form.take() else { return };
        let p = f.current();
        if !f.password.is_empty()
            && let Err(e) = self.store.inner.set(&p.id, &f.password)
        {
            self.toast(format!("{e}"));
        }
        self.cfg.upsert(p);
        self.save_cfg();
    }

    fn resume(&mut self, ctx: &egui::Context, p: Pending) {
        match p {
            Pending::Connect(id) => self.connect(ctx, &id),
            Pending::Test => self.test_form(ctx),
            Pending::Save => self.save_form(),
        }
    }

    fn poll(&mut self, ctx: &egui::Context) {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Tested(r) => {
                    if let Some(f) = &mut self.form {
                        f.test = TestState::Done(r);
                    }
                }
                Msg::Connected { profile, session, schema, databases } => {
                    self.connecting = false;
                    self.results = None;
                    self.preview = None;
                    self.error = None;
                    self.conn = Some(Conn { profile, session, schema, databases });
                }
                Msg::ConnectFailed(e) => {
                    self.connecting = false;
                    self.error = Some(e);
                }
                Msg::Query { sql, result } => {
                    self.running = None;
                    let name = self.conn.as_ref().map(|c| c.profile.name.clone()).unwrap_or_default();
                    let entry = HistoryEntry {
                        when: chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
                        profile: name,
                        sql,
                        ok: result.is_ok(),
                        millis: result.as_ref().map(|r| r.elapsed_ms).unwrap_or(0),
                        rows: result.as_ref().ok().map(|r| r.rows.len()),
                    };
                    let _ = history::append(&self.paths.history_file(), &entry);
                    self.history.push(entry);
                    self.preview = None;
                    match result {
                        Ok(out) => self.set_results(out),
                        Err(e) => self.error = Some(e),
                    }
                }
                Msg::Preview { mut meta, result } => {
                    self.running = None;
                    match result {
                        Ok((out, total)) => {
                            meta.total = total;
                            self.preview = Some(meta);
                            self.set_results(out);
                        }
                        Err(e) => self.error = Some(e),
                    }
                }
                Msg::Schema(r) => match r {
                    Ok(s) => {
                        if let Some(c) = &mut self.conn {
                            c.schema = s;
                        }
                    }
                    Err(e) => self.error = Some(e),
                },
            }
        }
        let _ = ctx;
    }

    fn set_results(&mut self, out: QueryOutput) {
        self.results = Some(out);
        self.selected = None;
        self.result_gen += 1;
    }

    // ------------------------------------------------------------------- UI

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        let p = self.pal();
        egui::Panel::top("top").show(ui, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Łącznik").size(20.0).strong().color(p.accent));
                ui.label(RichText::new("db client").color(p.muted));
                ui.add_space(12.0);
                if let Some(c) = &self.conn {
                    let ro = c.profile.read_only;
                    ui.label(RichText::new(format!("{} {}", self.t("connected_to"), c.profile.name)).strong());
                    ui.label(RichText::new(c.profile.kind.label()).color(p.muted));
                    let (txt, col) = if ro { (self.t("read_only_on"), p.ok) } else { (self.t("read_write"), p.danger) };
                    ui.label(RichText::new(format!(" {txt} ")).strong().color(Color32::BLACK).background_color(col));
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button(self.lang().label()).on_hover_text(self.t("language")).clicked() {
                        self.cfg.settings.lang = self.lang().toggled();
                        self.save_cfg();
                    }
                    let label = if self.cfg.settings.theme == Theme::Dark { self.t("theme_light") } else { self.t("theme_dark") };
                    if ui.button(label).clicked() {
                        self.cfg.settings.theme = if self.cfg.settings.theme == Theme::Dark { Theme::Light } else { Theme::Dark };
                        theme::apply(ui.ctx(), self.cfg.settings.theme);
                        self.save_cfg();
                    }
                    if self.conn.is_some() && ui.button(self.t("disconnect")).clicked() {
                        self.conn = None;
                        self.results = None;
                        self.preview = None;
                    }
                });
            });
            ui.add_space(4.0);
        });
    }

    fn side_panel(&mut self, ui: &mut egui::Ui) {
        let p = self.pal();
        let ctx = ui.ctx().clone();
        egui::Panel::left("side").default_size(290.0).min_size(220.0).resizable(true).show(ui, |ui| {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(self.t("connections")).strong().size(15.0));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button(format!("+ {}", self.t("new_connection"))).clicked() {
                        self.form = Some(ProfileForm::new(Profile::new("", DbKind::Postgres), true));
                    }
                });
            });
            ui.separator();
            if self.cfg.profiles.is_empty() {
                ui.label(RichText::new(self.t("no_connections")).color(p.muted));
            }
            let profiles = self.cfg.profiles.clone();
            for pr in &profiles {
                let active = self.conn.as_ref().is_some_and(|c| c.profile.id == pr.id);
                egui::Frame::group(ui.style()).fill(if active { p.accent.gamma_multiply(0.14) } else { p.card }).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&pr.name).strong());
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let (txt, col) = if pr.read_only { ("RO", p.ok) } else { ("RW", p.danger) };
                            ui.label(RichText::new(txt).small().color(col));
                        });
                    });
                    ui.label(RichText::new(format!("{} · {}", pr.kind.label(), pr.endpoint())).small().color(p.muted));
                    ui.horizontal(|ui| {
                        if ui.small_button(self.t("connect")).clicked() {
                            self.connect(&ctx, &pr.id);
                        }
                        if ui.small_button(self.t("edit")).clicked() {
                            self.form = Some(ProfileForm::new(pr.clone(), false));
                        }
                        if ui.small_button(self.t("delete")).clicked() {
                            self.confirm_delete = Some(pr.id.clone());
                        }
                    });
                });
            }
            if self.connecting {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(self.t("running"));
                });
            }

            let Some(conn) = &self.conn else { return };
            ui.add_space(8.0);
            ui.separator();
            let mut switch_to: Option<String> = None;
            let mut refresh = false;
            ui.horizontal(|ui| {
                ui.label(RichText::new(self.t("schema")).strong().size(15.0));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.small_button(self.t("refresh")).clicked() {
                        refresh = true;
                    }
                });
            });
            if conn.databases.len() > 1 {
                let cur = conn.profile.database.clone();
                egui::ComboBox::from_id_salt("dbpick")
                    .selected_text(format!("{}: {}", self.t("database"), cur))
                    .width(ui.available_width() - 8.0)
                    .show_ui(ui, |ui| {
                        for d in &conn.databases {
                            if ui.selectable_label(*d == cur, d).clicked() && *d != cur {
                                switch_to = Some(d.clone());
                            }
                        }
                    });
            }
            let mut preview: Option<(String, String)> = None;
            let lang = self.lang();
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                let mut last_schema: Option<&str> = None;
                for t in &conn.schema {
                    if last_schema != Some(t.schema.as_str()) && !conn.profile.kind.is_file_based() {
                        ui.add_space(4.0);
                        ui.label(RichText::new(&t.schema).small().strong().color(p.muted));
                    }
                    last_schema = Some(&t.schema);
                    let icon = if t.is_view { "view" } else { "tbl" };
                    let id = ui.make_persistent_id(("tbl", &t.schema, &t.name));
                    egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, false)
                        .show_header(ui, |ui| {
                            let r = ui.selectable_label(false, format!("{} {icon}", t.name)).on_hover_text(tr(lang, "preview"));
                            if r.clicked() || r.double_clicked() {
                                preview = Some((t.schema.clone(), t.name.clone()));
                            }
                        })
                        .body(|ui| {
                            for c in &t.columns {
                                let key = if c.primary_key { "PK " } else { "     " };
                                let null = if c.nullable { "" } else { " ·NN" };
                                ui.label(RichText::new(format!("{key}{}", c.name)).monospace())
                                    .on_hover_text(format!("{}{null}", c.data_type));
                                ui.label(RichText::new(format!("      {}{null}", c.data_type)).small().color(p.muted));
                            }
                            if !t.indexes.is_empty() {
                                ui.label(RichText::new(tr(lang, "indexes")).small().strong().color(p.muted));
                                for i in &t.indexes {
                                    let u = if i.unique { "unique " } else { "" };
                                    ui.label(RichText::new(format!("idx {}", i.name)).small()).on_hover_text(format!("{u}({})", i.columns));
                                }
                            }
                        });
                }
            });
            if let Some(d) = switch_to {
                self.switch_database(&ctx, &d);
            }
            if refresh && let Some(c) = &self.conn {
                let s = c.session.clone();
                self.spawn(&ctx, |tx| async move {
                    let _ = tx.send(Msg::Schema(s.schema().await));
                });
            }
            if let Some((s, t)) = preview {
                self.load_preview(&ctx, &s, &t, 0);
            }
        });
    }

    fn editor(&mut self, ui: &mut egui::Ui) {
        let p = self.pal();
        let ctx = ui.ctx().clone();
        let mut run_now = false;
        ui.horizontal(|ui| {
            ui.label(RichText::new(self.t("sql_editor")).strong());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.selectable_label(self.show_history, self.t("history").to_string()).clicked() {
                    self.show_history = !self.show_history;
                }
                if self.running.is_some() {
                    if ui.button(RichText::new(self.t("cancel").to_string()).color(p.danger)).clicked()
                        && let Some(t) = &self.running
                    {
                        t.cancel();
                    }
                    ui.spinner();
                } else {
                    let label = if self.selection.is_some() { self.t("run_selection") } else { self.t("run_all") };
                    let b = egui::Button::new(RichText::new(label.to_string()).strong().color(Color32::BLACK)).fill(p.accent);
                    if ui.add_enabled(self.conn.is_some(), b).on_hover_text(self.t("shortcut_hint")).clicked() {
                        run_now = true;
                    }
                }
            });
        });
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter)) {
            run_now = true;
        }

        let mut layouter = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, wrap: f32| {
            let text = buf.as_str();
            let mut job = egui::text::LayoutJob::default();
            let font = egui::FontId::monospace(14.0);
            for (range, kind) in highlight::tokenize(text) {
                job.append(&text[range], 0.0, egui::TextFormat::simple(font.clone(), tok_color(&p, kind)));
            }
            job.wrap.max_width = wrap;
            ui.fonts_mut(|f| f.layout_job(job))
        };
        egui::ScrollArea::vertical().id_salt("editor_scroll").auto_shrink([false, false]).show(ui, |ui| {
            let out = egui::TextEdit::multiline(&mut self.sql)
                .code_editor()
                .desired_width(f32::INFINITY)
                .desired_rows(8)
                .lock_focus(true)
                .layouter(&mut layouter)
                .show(ui);
            self.selection = out
                .cursor_range
                .filter(|r| r.primary != r.secondary)
                .map(|r| r.slice_str(&self.sql).to_string())
                .filter(|s| !s.trim().is_empty());
        });
        if run_now {
            let sql = self.selection.clone().unwrap_or_else(|| self.sql.clone());
            self.run_sql(&ctx, sql);
        }
    }

    fn results_view(&mut self, ui: &mut egui::Ui) {
        let p = self.pal();
        let ctx = ui.ctx().clone();

        // Header line: status, paging, export.
        let mut go_page: Option<usize> = None;
        let mut open_export: Option<bool> = None;
        ui.horizontal(|ui| {
            if let Some(out) = &self.results {
                if let Some(m) = &self.preview {
                    ui.label(RichText::new(m.table.to_string()).strong().color(p.accent));
                    let pages = m.total.map(|t| (t as usize).div_ceil(PAGE_SIZE).max(1));
                    if ui.add_enabled(m.page > 0, egui::Button::new("<")).on_hover_text(self.t("prev")).clicked() {
                        go_page = Some(m.page - 1);
                    }
                    ui.label(format!("{} {}{}", self.t("page"), m.page + 1, pages.map(|n| format!(" / {n}")).unwrap_or_default()));
                    if ui.add_enabled(pages.is_none_or(|n| m.page + 1 < n), egui::Button::new(">")).on_hover_text(self.t("next")).clicked()
                    {
                        go_page = Some(m.page + 1);
                    }
                }
                let mut info = if out.columns.is_empty() {
                    format!("{} {}", out.affected.unwrap_or(0), self.t("affected"))
                } else {
                    format!("{} {}", fmt_thousands(out.rows.len()), self.t("rows"))
                };
                info.push_str(&format!("  ·  {} {} ms", self.t("done_in"), out.elapsed_ms));
                if out.truncated {
                    info.push_str(&format!("  ·  {}", self.t("truncated")));
                }
                ui.label(RichText::new(info).color(p.muted));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if !out.columns.is_empty() {
                        if ui.button(self.t("export_json")).clicked() {
                            open_export = Some(true);
                        }
                        if ui.button(self.t("export_csv")).clicked() {
                            open_export = Some(false);
                        }
                    }
                });
            }
        });
        if let Some(pg) = go_page
            && let Some(m) = self.preview.clone()
        {
            self.load_preview(&ctx, &m.schema, &m.table, pg);
        }
        if let Some(json) = open_export {
            let ext = if json { "json" } else { "csv" };
            let dir = dirs::document_dir().or_else(dirs::home_dir).unwrap_or_default();
            let name = format!("lacznik-{}.{ext}", chrono::Local::now().format("%Y%m%d-%H%M%S"));
            self.export = Some(ExportDialog { json, path: dir.join(name).display().to_string(), message: None });
        }

        if let Some(e) = &self.error {
            let x = e.explain(self.lang());
            egui::Frame::group(ui.style()).fill(p.danger.gamma_multiply(0.15)).stroke(egui::Stroke::new(1.0, p.danger)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(x.title).strong().color(p.danger).size(15.0));
                ui.label(x.hint);
                ui.collapsing(self.t("technical_details"), |ui| {
                    ui.label(RichText::new(&e.detail).monospace().small());
                });
            });
        }

        let Some(out) = &self.results else {
            if self.error.is_none() {
                ui.add_space(30.0);
                ui.vertical_centered(|ui| {
                    let msg = if self.conn.is_some() { self.t("empty_results") } else { self.t("not_connected") };
                    ui.label(RichText::new(msg).color(p.muted).size(15.0));
                });
            }
            return;
        };
        if out.columns.is_empty() {
            return;
        }

        let ncols = out.columns.len();
        let row_h = 22.0;
        let mut copy: Option<String> = None;
        let mut selected = self.selected;
        let table = TableBuilder::new(ui)
            .id_salt(("grid", self.result_gen))
            .striped(true)
            .resizable(true)
            .vscroll(true)
            .auto_shrink([false, false])
            .sense(egui::Sense::click())
            .column(Column::exact(58.0))
            .columns(Column::initial(150.0).at_least(50.0).clip(true), ncols);
        table
            .header(26.0, |mut h| {
                h.col(|ui| {
                    ui.label(RichText::new("#").color(p.muted));
                });
                for c in &out.columns {
                    h.col(|ui| {
                        ui.label(RichText::new(c).strong().color(p.accent));
                    });
                }
            })
            .body(|body| {
                body.rows(row_h, out.rows.len(), |mut row| {
                    let ri = row.index();
                    row.col(|ui| {
                        ui.label(RichText::new((ri + 1).to_string()).color(p.muted).small());
                    });
                    for ci in 0..ncols {
                        let cell = &out.rows[ri][ci];
                        let is_sel = selected == Some((ri, ci));
                        let (_, resp) = row.col(|ui| {
                            let txt = cell.display();
                            let rt = match cell {
                                Cell::Null => RichText::new("NULL").italics().color(p.muted),
                                Cell::Bool(_) => RichText::new(txt.as_ref()).color(p.number),
                                c if c.is_numeric() => RichText::new(txt.as_ref()).color(p.number),
                                _ => RichText::new(txt.as_ref()),
                            };
                            let rt = if is_sel { rt.background_color(p.accent.gamma_multiply(0.35)) } else { rt };
                            let layout =
                                if cell.is_numeric() { Layout::right_to_left(Align::Center) } else { Layout::left_to_right(Align::Center) };
                            ui.with_layout(layout, |ui| {
                                ui.add(egui::Label::new(rt).truncate().selectable(false));
                            });
                        });
                        if resp.clicked() {
                            selected = Some((ri, ci));
                        }
                        resp.context_menu(|ui| {
                            if ui.button(self.t("copy_cell")).clicked() {
                                copy = Some(cell.export_text().into_owned());
                                ui.close();
                            }
                            if ui.button(self.t("copy_row")).clicked() {
                                copy = Some(export::row_to_tsv(&out.rows[ri]));
                                ui.close();
                            }
                            if ui.button(self.t("copy_column")).clicked() {
                                copy = Some(out.rows.iter().map(|r| r[ci].export_text().into_owned()).collect::<Vec<_>>().join("\n"));
                                ui.close();
                            }
                        });
                    }
                });
            });
        self.selected = selected;

        // Ctrl+C copies the selected cell.
        let wants_copy = ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Copy)));
        if wants_copy
            && copy.is_none()
            && !ctx.egui_wants_keyboard_input()
            && let Some((r, c)) = self.selected
        {
            copy = out.rows.get(r).and_then(|row| row.get(c)).map(|c| c.export_text().into_owned());
        }
        if let Some(text) = copy {
            ctx.copy_text(text);
            self.toast(self.t("copied").to_string());
        }
    }

    fn history_panel(&mut self, ui: &mut egui::Ui) {
        if !self.show_history {
            return;
        }
        let p = self.pal();
        let mut load: Option<String> = None;
        let mut clear = false;
        egui::Panel::right("history").default_size(300.0).resizable(true).show(ui, |ui| {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(self.t("history")).strong().size(15.0));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.small_button(self.t("clear_history")).clicked() {
                        clear = true;
                    }
                });
            });
            ui.separator();
            egui::ScrollArea::vertical().show(ui, |ui| {
                for e in self.history.iter().rev() {
                    let first = e.sql.lines().next().unwrap_or("").chars().take(80).collect::<String>();
                    let r = ui.add(
                        egui::Button::new(RichText::new(first).monospace().small())
                            .frame(false)
                            .wrap()
                            .min_size(egui::vec2(ui.available_width(), 0.0)),
                    );
                    ui.label(
                        RichText::new(format!(
                            "{} · {} · {} ms{}",
                            e.when,
                            e.profile,
                            e.millis,
                            e.rows.map(|n| format!(" · {n}")).unwrap_or_default()
                        ))
                        .small()
                        .color(if e.ok { p.muted } else { p.danger }),
                    );
                    ui.separator();
                    if r.clicked() {
                        load = Some(e.sql.clone());
                    }
                }
            });
        });
        if let Some(s) = load {
            self.sql = s;
        }
        if clear {
            let _ = history::clear(&self.paths.history_file());
            self.history.clear();
        }
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
        let p = self.pal();
        let lang = self.lang();

        // Profile editor.
        if self.form.is_some() {
            let mut action: Option<&'static str> = None;
            let mut open = true;
            egui::Window::new(self.t("new_connection"))
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    let f = self.form.as_mut().unwrap();
                    egui::Grid::new("form").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                        ui.label(tr(lang, "name"));
                        ui.add(egui::TextEdit::singleline(&mut f.profile.name).desired_width(280.0));
                        ui.end_row();
                        ui.label(tr(lang, "engine"));
                        let old = f.profile.kind;
                        egui::ComboBox::from_id_salt("kind").selected_text(f.profile.kind.label()).show_ui(ui, |ui| {
                            for k in DbKind::ALL {
                                ui.selectable_value(&mut f.profile.kind, k, k.label());
                            }
                        });
                        if old != f.profile.kind {
                            f.port = f.profile.kind.default_port().to_string();
                        }
                        ui.end_row();
                        if !f.profile.kind.is_file_based() {
                            ui.label(tr(lang, "host"));
                            ui.add(egui::TextEdit::singleline(&mut f.profile.host).desired_width(280.0));
                            ui.end_row();
                            ui.label(tr(lang, "port"));
                            ui.add(egui::TextEdit::singleline(&mut f.port).desired_width(80.0));
                            ui.end_row();
                        }
                        ui.label(tr(lang, "db_or_file"));
                        ui.add(egui::TextEdit::singleline(&mut f.profile.database).desired_width(280.0));
                        ui.end_row();
                        if !f.profile.kind.is_file_based() {
                            ui.label(tr(lang, "user"));
                            ui.add(egui::TextEdit::singleline(&mut f.profile.user).desired_width(280.0));
                            ui.end_row();
                            ui.label(tr(lang, "password"));
                            let hint = if f.is_new { "" } else { tr(lang, "password_kept") };
                            ui.add(egui::TextEdit::singleline(&mut f.password).password(true).hint_text(hint).desired_width(280.0));
                            ui.end_row();
                            ui.label(tr(lang, "tls"));
                            egui::ComboBox::from_id_salt("tls").selected_text(f.profile.tls.label()).show_ui(ui, |ui| {
                                for m in TlsMode::ALL {
                                    ui.selectable_value(&mut f.profile.tls, m, m.label());
                                }
                            });
                            ui.end_row();
                            if matches!(f.profile.tls, TlsMode::VerifyCa | TlsMode::VerifyFull) {
                                ui.label(tr(lang, "ca_cert"));
                                let mut s = f.profile.ca_cert.clone().unwrap_or_default();
                                ui.add(egui::TextEdit::singleline(&mut s).desired_width(280.0));
                                f.profile.ca_cert = if s.is_empty() { None } else { Some(s) };
                                ui.end_row();
                            }
                            ui.label(tr(lang, "timeout"));
                            ui.add(egui::TextEdit::singleline(&mut f.timeout).desired_width(60.0));
                            ui.end_row();
                        }
                        ui.label(tr(lang, "read_only"));
                        ui.checkbox(&mut f.profile.read_only, "");
                        ui.end_row();
                    });
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(format!(
                            "{} {}",
                            tr(lang, "secrets_in"),
                            if self.store.vault.is_some() { tr(lang, "backend_vault") } else { tr(lang, "backend_keyring") }
                        ))
                        .small()
                        .color(p.muted),
                    );
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        let running = matches!(f.test, TestState::Running);
                        if ui
                            .add_enabled(
                                !running,
                                egui::Button::new(if running { tr(lang, "testing") } else { tr(lang, "test_connection") }),
                            )
                            .clicked()
                        {
                            action = Some("test");
                        }
                        if ui
                            .add_enabled(
                                !f.profile.name.trim().is_empty(),
                                egui::Button::new(RichText::new(tr(lang, "save")).strong().color(Color32::BLACK)).fill(p.accent),
                            )
                            .clicked()
                        {
                            action = Some("save");
                        }
                    });
                    match &f.test {
                        TestState::Idle => {}
                        TestState::Running => {
                            ui.spinner();
                        }
                        TestState::Done(r) => {
                            ui.add_space(6.0);
                            for s in &r.steps {
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(if s.ok { "OK" } else { "FAIL" }).color(if s.ok { p.ok } else { p.danger }));
                                    ui.label(tr(lang, s.key));
                                    ui.label(RichText::new(format!("{} ms", s.ms)).small().color(p.muted));
                                });
                            }
                            match &r.error {
                                None => {
                                    ui.label(
                                        RichText::new(format!("{}  {}", tr(lang, "test_ok"), r.version.clone().unwrap_or_default()))
                                            .color(p.ok)
                                            .strong(),
                                    );
                                }
                                Some(e) => {
                                    let x = e.explain(lang);
                                    ui.add_space(4.0);
                                    ui.label(RichText::new(x.title).strong().color(p.danger));
                                    ui.add(egui::Label::new(x.hint).wrap());
                                    ui.collapsing(tr(lang, "technical_details"), |ui| {
                                        ui.label(RichText::new(&e.detail).monospace().small());
                                    });
                                }
                            }
                        }
                    }
                });
            match action {
                Some("test") => self.test_form(ctx),
                Some("save") => self.save_form(),
                _ => {}
            }
            if !open {
                self.form = None;
            }
        }

        // Delete confirmation.
        if let Some(id) = self.confirm_delete.clone() {
            egui::Window::new(self.t("delete")).collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]).show(
                ctx,
                |ui| {
                    ui.label(self.t("confirm_delete"));
                    ui.horizontal(|ui| {
                        if ui.button(RichText::new(self.t("yes")).color(p.danger)).clicked() {
                            let _ = self.store.inner.delete(&id);
                            self.cfg.remove(&id);
                            self.save_cfg();
                            if self.conn.as_ref().is_some_and(|c| c.profile.id == id) {
                                self.conn = None;
                            }
                            self.confirm_delete = None;
                        }
                        if ui.button(self.t("no")).clicked() {
                            self.confirm_delete = None;
                        }
                    });
                },
            );
        }

        // Vault unlock.
        if let Some((mut pw, err, pending)) = self.unlock.take() {
            let mut keep = true;
            let mut submitted = false;
            egui::Window::new(self.t("unlock_title"))
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.label(self.t("unlock_hint"));
                    let r = ui.add(egui::TextEdit::singleline(&mut pw).password(true));
                    r.request_focus();
                    if let Some(e) = &err {
                        ui.label(RichText::new(e).color(p.danger));
                    }
                    ui.horizontal(|ui| {
                        if ui.button(self.t("unlock")).clicked() || (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))) {
                            submitted = true;
                        }
                        if ui.button(self.t("cancel")).clicked() {
                            keep = false;
                        }
                    });
                });
            if submitted {
                match self.store.vault.as_ref().map(|v| v.unlock(&pw)) {
                    Some(Ok(())) | None => self.resume(ctx, pending),
                    Some(Err(e)) => self.unlock = Some((String::new(), Some(e.to_string()), pending)),
                }
            } else if keep {
                self.unlock = Some((pw, err, pending));
            }
        }

        // Export.
        if let Some(mut d) = self.export.take() {
            let mut keep = true;
            let mut do_save = false;
            egui::Window::new(if d.json { self.t("export_json") } else { self.t("export_csv") })
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.add(egui::TextEdit::singleline(&mut d.path).desired_width(460.0));
                    if let Some(m) = &d.message {
                        ui.label(m);
                    }
                    ui.horizontal(|ui| {
                        if ui.button(self.t("save")).clicked() {
                            do_save = true;
                        }
                        if ui.button(self.t("close")).clicked() {
                            keep = false;
                        }
                    });
                });
            if do_save && let Some(out) = &self.results {
                let res = (|| -> anyhow::Result<()> {
                    let f = std::io::BufWriter::new(std::fs::File::create(&d.path)?);
                    if d.json { export::write_json(out, f) } else { export::write_csv(out, f) }
                })();
                d.message = Some(match res {
                    Ok(()) => format!("{} {}", self.t("saved_to"), d.path),
                    Err(e) => e.to_string(),
                });
            }
            if keep {
                self.export = Some(d);
            }
        }

        // Toast.
        if let Some((s, at)) = &self.toast {
            if at.elapsed().as_secs() < 3 {
                egui::Area::new(egui::Id::NULL.with("toast")).anchor(egui::Align2::RIGHT_BOTTOM, [-16.0, -16.0]).show(ctx, |ui| {
                    egui::Frame::popup(ui.style()).show(ui, |ui| ui.label(s));
                });
                ctx.request_repaint_after(std::time::Duration::from_millis(500));
            } else {
                self.toast = None;
            }
        }
    }
}

fn fmt_thousands(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push('\u{202f}');
        }
        out.push(c);
    }
    out
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.poll(&ctx);
        shots::drive(self, &ctx);
        self.top_bar(ui);
        self.side_panel(ui);
        self.history_panel(ui);
        egui::CentralPanel::default().show(ui, |ui| {
            egui::Panel::top("editor_panel").resizable(true).default_size(230.0).min_size(90.0).show(ui, |ui| {
                self.editor(ui);
            });
            self.results_view(ui);
        });
        self.dialogs(&ctx);
        if self.running.is_some() || self.connecting {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }
}

/// Entry point used by the `lacznik-gui` binary.
pub fn run(paths: Paths, shots: Option<shots::Shots>) -> eframe::Result {
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1360.0, 860.0])
            .with_min_inner_size([900.0, 560.0])
            .with_title("Łącznik"),
        ..Default::default()
    };
    eframe::run_native("Łącznik", opts, Box::new(move |cc| Ok(Box::new(App::new(cc, paths, shots)))))
}

pub use shots::Shots;
