//! 窗口外壳：首页、标题栏、打开和保存、AI 面板、套用模板。
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::SystemTime;

use cpui::{App, Color, CursorIcon, FileDialog, Frame, IconName, Painter, Rect, Shortcut, Ui, Window};
use rust_wps::ai::{Ai, Ask, Assist};
use rust_wps::range::rect_name;
use rust_wps::store::{Doc, Store, is_word};
use serde_json::Value;

use crate::doc::{self, Page};
use crate::look::*;
use crate::sheet::{self, Sheet};
use crate::thumbs::{self, Thumbs};

enum View { Home, Sheet(Box<Sheet>), Word(Box<Page>) }
struct Open { store: Arc<Store>, name: String }
/// 一个打开的文件。不在前面时，界面和对话收在 parked 里，切回来时原样恢复
struct Tab { store: Arc<Store>, name: String, parked: Option<(View, Vec<(Who, String)>, Option<Vec<&'static str>>)> }
impl Tab { fn is(&self, store: &Arc<Store>, name: &str) -> bool { Arc::ptr_eq(&self.store, store) && self.name == name } }
/// 首页的一行。path 有值的是别处的文件
struct Item { name: String, path: Option<PathBuf>, modified: u64, size: u64, dirty: bool }
#[derive(PartialEq, Clone, Copy)]
enum Kind { All, Word, Sheet }
#[derive(PartialEq, Clone, Copy)]
enum Who { Me, Step, Ai, Error }
struct Running { rx: Receiver<Value>, task: tokio::task::JoinHandle<()> }

pub struct Wps {
    home: Arc<Store>,
    stores: HashMap<PathBuf, Arc<Store>>,
    view: View,
    open: Option<Open>,
    tabs: Vec<Tab>,
    tz: String,
    files: Vec<Item>,
    kind: Kind,
    search: String,
    recent: Vec<PathBuf>,
    listed: bool,
    thumbs: Thumbs,
    /// 首页那句话要写成表格
    as_sheet: bool,
    // AI
    ai: Arc<Ai>,
    runtime: Option<tokio::runtime::Runtime>,
    running: Option<Running>,
    panel: bool,
    chat: Vec<(Who, String)>,
    prompt: String,
    focus_ai: bool,
    // 对话框
    rename: Option<(Arc<Store>, String, String)>,
    /// 要关掉、但还没保存的标签
    shut: Option<(Arc<Store>, String)>,
    trash: Option<String>,
    report: Option<(Vec<String>, Vec<String>)>,
    closing: Option<Vec<(Arc<Store>, String)>>,
    warned: Option<Vec<&'static str>>,
    quit: bool,
    start: Vec<PathBuf>,
}

impl Wps {
    pub fn new(dir: PathBuf, start: Vec<PathBuf>) -> Result<Self, String> {
        let home = Arc::new(Store::new(dir)?);
        let recent = std::fs::read(home.dir.join(".recent.json")).ok().and_then(|b| serde_json::from_slice::<Vec<PathBuf>>(&b).ok()).unwrap_or_default();
        let model = std::env::var("RUST_WPS_MODEL").ok().filter(|m| !m.trim().is_empty()).unwrap_or("claude-opus-5-6".into());
        Ok(Wps {
            stores: HashMap::from([(home.dir.canonicalize().unwrap_or(home.dir.clone()), home.clone())]), home,
            view: View::Home, open: None, tabs: vec![], tz: iana_time_zone::get_timezone().unwrap_or("Asia/Shanghai".into()), files: vec![], kind: Kind::All, search: String::new(), recent, listed: false, thumbs: Thumbs::default(), as_sheet: false,
            ai: Arc::new(Ai { model }), runtime: None, running: None, panel: true, chat: vec![], prompt: String::new(), focus_ai: false,
            rename: None, shut: None, trash: None, report: None, closing: None, warned: None, quit: false, start,
        })
    }

    // ======== 打开和保存 ========
    fn show(&mut self, store: Arc<Store>, name: String) -> Result<(), String> {
        if self.open.as_ref().is_some_and(|o| Arc::ptr_eq(&o.store, &store) && o.name == name) { return Ok(()); }
        if !self.tabs.iter().any(|t| t.is(&store, &name)) {
            let (view, warnings) = if is_word(&name) {
                let d = store.word(&name)?;
                let w = d.warnings.clone();
                (View::Word(Box::new(Page::new(d)?)), w)
            } else {
                let d = store.get(&name, &self.tz)?;
                let w = d.warnings.clone();
                (View::Sheet(Box::new(Sheet::new(d))), w)
            };
            self.tabs.push(Tab { store: store.clone(), name: name.clone(), parked: Some((view, vec![], (!warnings.is_empty()).then_some(warnings))) });
        }
        self.park()?;
        if let Some((view, chat, warned)) = self.tabs.iter_mut().find(|t| t.is(&store, &name)).and_then(|t| t.parked.take()) {
            (self.view, self.chat, self.warned) = (view, chat, warned);
            match &mut self.view { View::Word(p) => p.grab_focus = true, View::Sheet(s) => s.grab_focus = true, View::Home => {} }
        }
        self.open = Some(Open { store, name });
        Ok(())
    }
    /// 把前面的文件收进它的标签，回到首页
    fn park(&mut self) -> Result<(), String> {
        self.leave()?;
        let view = std::mem::replace(&mut self.view, View::Home);
        let (chat, warned) = (std::mem::take(&mut self.chat), self.warned.take());
        if let Some(o) = self.open.take() && let Some(t) = self.tabs.iter_mut().find(|t| t.is(&o.store, &o.name)) { t.parked = Some((view, chat, warned)); }
        self.listed = false;
        Ok(())
    }
    /// 关标签。有没保存的修改时先问
    fn close_tab(&mut self, store: Arc<Store>, name: String, sure: bool) -> Result<(), String> {
        let front = self.open.as_ref().is_some_and(|o| Arc::ptr_eq(&o.store, &store) && o.name == name);
        if front { self.leave()?; }
        if !sure && store.list()?.iter().any(|f| f["name"] == name.as_str() && f["dirty"] == true) { self.shut = Some((store, name)); return Ok(()); }
        if front { self.park()?; }
        let i = self.tabs.iter().position(|t| t.is(&store, &name));
        if let Some(i) = i { self.tabs.remove(i); }
        store.forget(&name);
        self.listed = false;
        // 前面的关掉后，换到旁边那个
        if front && let Some(t) = i.and_then(|i| self.tabs.get(i.min(self.tabs.len().saturating_sub(1)))) { let (s, n) = (t.store.clone(), t.name.clone()); return self.show(s, n); }
        Ok(())
    }
    /// 打开电脑上任意位置的文件，保存时写回原处
    pub fn open_path(&mut self, path: &Path) -> Result<(), String> {
        let path = path.canonicalize().map_err(|e| format!("打不开 {}：{e}", path.display()))?;
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let low = name.to_lowercase();
        if low.ends_with(".csv") {
            // CSV 存不下格式，转成表格放进“我的文件”
            let bytes = std::fs::read(&path).map_err(|e| format!("读取失败：{e}"))?;
            let new = self.home.import(&name, &bytes, &self.tz)?;
            return self.show(self.home.clone(), new);
        }
        if !low.ends_with(".docx") && !low.ends_with(".xlsx") { return Err("只能打开 .docx、.xlsx 和 .csv 文件".into()); }
        let dir = path.parent().unwrap_or(Path::new(".")).to_path_buf();
        let store = match self.stores.get(&dir) { Some(s) => s.clone(), None => Arc::new(Store::new(dir.clone())?) };
        self.stores.insert(dir, store.clone());
        self.show(store.clone(), name)?;
        if !Arc::ptr_eq(&store, &self.home) {
            self.recent.retain(|p| *p != path);
            self.recent.insert(0, path);
            self.recent.truncate(12);
            self.keep_recent();
        }
        Ok(())
    }
    fn keep_recent(&self) {
        // 只是方便下次打开，写不了也不影响使用
        if let Ok(b) = serde_json::to_vec(&self.recent) { let _ = std::fs::write(self.home.dir.join(".recent.json"), b); }
    }
    /// 离开当前文件：没写完的先收好
    fn leave(&mut self) -> Result<(), String> {
        self.stop();
        match &mut self.view {
            View::Sheet(s) => s.commit(),
            View::Word(p) => p.flush()?,
            View::Home => {}
        }
        Ok(())
    }
    pub fn go_home(&mut self) -> Result<(), String> {
        self.park()
    }
    pub fn save(&mut self) -> Result<(), String> {
        let Some(o) = &self.open else { return Ok(()) };
        match &mut self.view {
            View::Sheet(s) => { s.commit(); o.store.save(&o.name, &s.doc) }
            View::Word(p) => { p.flush()?; o.store.save(&o.name, &p.doc) }
            View::Home => Ok(()),
        }
    }
    fn dirty(&self) -> bool {
        match &self.view { View::Home => false, View::Sheet(s) => s.doc.book().dirty(), View::Word(p) => p.dirty() }
    }
    fn unsaved(&self) -> Vec<(Arc<Store>, String)> {
        self.stores.values().flat_map(|s| s.list().unwrap_or_default().into_iter().filter(|f| f["dirty"].as_bool() == Some(true)).map(|f| (s.clone(), f["name"].as_str().unwrap_or("").to_string()))).collect()
    }
    fn save_all(&self, list: &[(Arc<Store>, String)]) -> Result<(), String> {
        for (s, n) in list { if is_word(n) { s.save(n, &*s.word(n)?)?; } else { s.save(n, &*s.get(n, &self.tz)?)?; } }
        Ok(())
    }
    pub fn template(&mut self, path: &Path, fs: &cpui::FontSystem) -> Result<(), String> {
        let bytes = std::fs::read(path).map_err(|e| format!("读取模板失败：{e}"))?;
        let View::Word(p) = &mut self.view else { return Err("先打开要改格式的文档".into()) };
        p.flush()?;
        let Some(o) = &self.open else { return Ok(()) };
        let store = o.store.clone();
        let (new, r) = store.apply_template(&o.name, &bytes)?;
        self.show(store, new)?;
        if let View::Word(p) = &mut self.view && p.has_toc() { p.toc(fs, false)?; }
        self.report = Some((r.done, r.todo));
        Ok(())
    }

    // ======== AI ========
    fn send(&mut self, ui: &Ui<'_>) {
        let text = self.prompt.trim().to_string();
        if text.is_empty() || self.running.is_some() { return; }
        match &mut self.view {
            View::Sheet(s) => {
                s.commit();
                let ask = Ask { prompt: text.clone(), sheet: s.name(), selection: rect_name(s.sel), selected_text: String::new() };
                let d = s.doc.clone();
                self.launch(ui, d, ask);
            }
            View::Word(p) => {
                if let Err(e) = p.flush() { self.chat.push((Who::Error, e)); return; }
                let (selection, selected_text) = p.selection();
                let ask = Ask { prompt: text.clone(), sheet: String::new(), selection, selected_text };
                let d = p.doc.clone();
                self.launch(ui, d, ask);
            }
            View::Home => return,
        }
        self.chat.push((Who::Me, text));
        self.panel = true;
        self.prompt.clear();
    }
    fn launch<T: Assist + Send + Sync + 'static>(&mut self, ui: &Ui<'_>, d: Arc<Doc<T>>, ask: Ask) where Doc<T>: Send + Sync {
        // 用到 AI 时才起后台线程
        if self.runtime.is_none() {
            match tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build() {
                Ok(r) => self.runtime = Some(r),
                Err(e) => { self.chat.push((Who::Error, format!("启动失败：{e}"))); return; }
            }
        }
        let Some(rt) = &self.runtime else { return };
        let (tx, mut from) = tokio::sync::mpsc::channel::<Value>(64);
        let (out, rx) = channel();
        let (ai, waker) = (self.ai.clone(), ui.waker());
        rt.spawn(async move { ai.run(d, ask, tx).await });
        let task = rt.spawn(async move {
            while let Some(v) = from.recv().await {
                if out.send(v).is_err() { break; }
                waker.wake();
            }
        });
        self.running = Some(Running { rx, task });
    }
    /// 停止：转发任务一结束，引擎那边就会收到通知并合上撤销分组
    fn stop(&mut self) {
        if let Some(r) = self.running.take() {
            r.task.abort();
            self.chat.push((Who::Step, "已停止，之前的修改可以撤销".into()));
        }
    }
    fn listen(&mut self) {
        let Some(r) = &self.running else { return };
        let mut done = false;
        for v in r.rx.try_iter().collect::<Vec<_>>() {
            let text = v["text"].as_str().unwrap_or("").to_string();
            match v["type"].as_str() {
                Some("step") => if !text.is_empty() { self.chat.push((Who::Step, text)); },
                Some("error") => { done = true; self.chat.push((Who::Error, text)); }
                _ => { done = true; self.chat.push((Who::Ai, text)); }
            }
            if let View::Word(p) = &mut self.view {
                // 一次提问里的多步修改合成一步撤销
                let merge = self.chat.iter().rev().take_while(|c| c.0 != Who::Me).filter(|c| c.0 == Who::Step).count() > 1;
                if let Err(e) = p.pull(merge) { p.err = Some(e); }
            }
        }
        if done { self.running = None; }
    }

    // ======== 首页 ========
    fn list(&mut self) -> Result<(), String> {
        self.files = self.home.list()?.iter().map(|f| Item {
            name: f["name"].as_str().unwrap_or("").into(), path: None,
            modified: f["modified"].as_u64().unwrap_or(0), size: f["size"].as_u64().unwrap_or(0), dirty: f["dirty"] == true,
        }).collect();
        for p in &self.recent {
            let Ok(m) = p.metadata() else { continue };
            let modified = m.modified().ok().and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as u64);
            let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let dirty = self.tabs.iter().any(|t| t.name == name && t.store.dir.join(&name) == *p && match &t.parked { Some((View::Word(w), ..)) => w.dirty(), Some((View::Sheet(s), ..)) => s.doc.book().dirty(), _ => false });
            self.files.push(Item { name, path: Some(p.clone()), modified, size: m.len(), dirty });
        }
        self.files.sort_by_key(|f| std::cmp::Reverse(f.modified));
        self.listed = true;
        Ok(())
    }
    fn pick_file(ui: &mut Ui<'_>) { ui.show_file_dialog("open", FileDialog::open_file().title("打开文件").filter("文档和表格", &["docx", "xlsx", "csv"])); }
    /// 首页：一张深蓝书桌，上面摆着白纸和你的文件
    fn home(&mut self, ui: &mut Ui<'_>) -> Result<(), String> {
        if !self.listed { self.list()?; }
        let want = self.files.iter().map(|f| (self.path_of(f), f.modified, f.size)).collect();
        self.thumbs.want(want, ui);
        let mut act: Option<Result<(), String>> = None;
        ui.scroll().fill().children(|ui| {
            ui.column().w_fill().max_w(1080).px(44).pt(34).pb(48).self_center().children(|ui| {
                ui.text("今天要做点什么？").font(crate::fonts::kind(crate::fonts::SONG)).font_bold().text_size(34.0).text_color(WHITE);
                ui.row().w_fill().pt(22).gap(26).items_end().children(|ui| {
                    card(ui.column().w_fill().min_w(0).h(168).p(16).gap(10), 16).children(|ui| {
                        let hint = if self.as_sheet { "说说要一张什么表，例如：三月班费收支表，带合计和结余" } else { "说说要写什么，例如：一份社团招新通知，附报名方式" };
                        let t = ui.textarea(&mut self.prompt).unframed().multiline(3).max_rows(3).w_fill().placeholder(hint).aria_label("想做什么").response();
                        if std::mem::take(&mut self.focus_ai) { ui.focus(&t); }
                        let go = t.focused() && ui.shortcut_pressed(Shortcut::command(cpui::Key::Enter));
                        ui.spacer();
                        ui.row().w_fill().gap(8).items_center().children(|ui| {
                            ui.segmented(&mut self.as_sheet).aria_label("写成什么").children(|g| { g.item(false, "写文档"); g.item(true, "做表格"); });
                            ui.spacer();
                            let empty = self.prompt.trim().is_empty();
                            if ui.button("让 AI 起稿").primary().icon(IconName::Sparkle).disabled(empty).clicked() || go && !empty {
                                // 先建好文件再让 AI 写，写到一半也能看见、能停
                                let r = self.new_file(if self.as_sheet { "sheet" } else { "word" });
                                if r.is_ok() { self.send(ui); }
                                act = Some(r);
                            }
                        });
                    });
                    for (k, t) in [(0, "空白文档"), (1, "空白表格"), (2, "套用模板")] { ui.key(k, |ui| ui.column().items_center().gap(10).children(|ui| {
                        let r = ui.canvas(104, 138).aria_label(t).paint(|p| sample(p, k));
                        if r.hovered() { ui.set_cursor(CursorIcon::Pointer); }
                        if r.clicked() { match k {
                            0 => act = Some(self.new_file("word")),
                            1 => act = Some(self.new_file("sheet")),
                            _ => ui.show_file_dialog("paper", FileDialog::open_file().title("第一步：选择你的论文").filter("Word 文档", &["docx"])),
                        } }
                        ui.text(t).font_medium().text_color(WHITE);
                    })); }
                });
                ui.row().w_fill().pt(42).pb(20).gap(6).items_center().children(|ui| {
                    for (k, t) in [(Kind::All, "全部"), (Kind::Word, "文档"), (Kind::Sheet, "表格")] { ui.key(t, |ui| {
                        let on = self.kind == k;
                        let (_, r) = ui.row().h(30).px(14).items_center().rounded_full().when(on, |r| r.bg(WHITE)).when(!on, |r| r.hover(|s| s.bg(WHITE.alpha(0.14)))).children_with_response(|ui| { ui.text(t).font_medium().text_color(if on { BLUE } else { WHITE }); });
                        if r.hovered() { ui.set_cursor(CursorIcon::Pointer); }
                        if r.clicked() { self.kind = k; }
                    }); }
                    ui.spacer();
                    ui.with_theme(cpui::Theme { foreground: WHITE, muted_foreground: WHITE.alpha(0.72), ..theme() }, |ui| {
                        ui.row().w(230).h(32).px(12).gap(6).items_center().rounded_full().bg(WHITE.alpha(0.14)).children(|ui| {
                            ui.icon(IconName::Search).size(15).text_color(WHITE.alpha(0.8));
                            ui.text_input(&mut self.search).unframed().small().w_fill().placeholder("找文件").aria_label("搜索文件名");
                        });
                    });
                    let (_, r) = ui.row().h(32).px(14).gap(7).items_center().rounded_full().bg(WHITE.alpha(0.14)).hover(|s| s.bg(WHITE.alpha(0.24))).children_with_response(|ui| {
                        ui.icon(IconName::FolderOpen).size(15).text_color(WHITE);
                        ui.text("打开文件").font_medium().text_color(WHITE);
                    });
                    if r.hovered() { ui.set_cursor(CursorIcon::Pointer); }
                    if r.clicked() { Self::pick_file(ui); }
                });
                let q = self.search.trim().to_lowercase();
                let files = std::mem::take(&mut self.files);
                let list: Vec<&Item> = files.iter().filter(|f| match self.kind { Kind::All => true, k => is_word(&f.name) == (k == Kind::Word) } && f.name.to_lowercase().contains(&q)).collect();
                if list.is_empty() {
                    ui.column().w_fill().gap(6).py(40).children(|ui| {
                        ui.text(if q.is_empty() { "桌上还是空的" } else { "没有找到" }).font_medium().text_color(WHITE);
                        ui.text(if q.is_empty() { "拿一张白纸开始，或者把 docx、xlsx 拖进来" } else { "换个词试试" }).text_color(WHITE.alpha(0.72));
                    });
                }
                ui.row().w_fill().flex_wrap().gap(32).items_end().children(|ui| for f in list { ui.key((&f.name, &f.path), |ui| {
                    let (w, h) = if is_word(&f.name) { thumbs::WORD } else { thumbs::SHEET };
                    let path = self.path_of(f);
                    let (_, r) = ui.column().w(w).gap(11).children_with_response(|ui| {
                        ui.row().size(w, h).rounded(4).bg(WHITE).shadow(14, 5, Color::hex(0x0a1748).alpha(0.38)).children(|ui| match self.thumbs.get(&path, f.modified) {
                            Some(b) => { ui.image(b).size(w, h); }
                            None => { ui.row().size(w, h).items_center().justify_center().children(|ui| { ui.icon(icon(&f.name)).size(30).text_color(LINE_2); }); }
                        });
                        ui.column().w_fill().gap(2).children(|ui| {
                            ui.row().max_w(w).gap(6).items_center().children(|ui| {
                                if f.dirty { ui.row().size(7, 7).rounded_full().bg(Color::hex(0xffc53d)).children(|_| {}); }
                                ui.text(stem(&f.name)).font_medium().text_color(WHITE).truncate().tooltip(path.display());
                            });
                            let when = ago(f.modified);
                            ui.text(if f.dirty { "未保存" } else { &when }).text_sm().text_color(WHITE.alpha(0.72));
                        });
                    });
                    if r.hovered() { ui.set_cursor(CursorIcon::Pointer); }
                    let mut open = r.clicked();
                    ui.context_menu(&r).children(|ui| {
                        if ui.menu_item("打开").clicked() { open = true; }
                        if let Some(p) = &f.path {
                            if ui.menu_item("从首页移除").clicked() { self.recent.retain(|x| x != p); self.keep_recent(); self.listed = false; }
                        } else {
                            if ui.menu_item("重命名…").clicked() { self.rename = Some((self.home.clone(), f.name.clone(), stem(&f.name).into())); }
                            ui.menu_separator();
                            if ui.menu_item("移到回收站").danger().clicked() { self.trash = Some(f.name.clone()); }
                        }
                    });
                    if open { act = Some(match &f.path { Some(p) => self.open_path(p), None => self.show(self.home.clone(), f.name.clone()) }); }
                }); });
                if self.files.is_empty() { self.files = files; }
            });
        });
        act.unwrap_or(Ok(()))
    }
    fn path_of(&self, f: &Item) -> PathBuf { f.path.clone().unwrap_or_else(|| self.home.dir.join(&f.name)) }

    // ======== 标题栏：首页、打开的文件、保存 ========
    fn title_bar(&mut self, ui: &mut Ui<'_>) -> Result<(), String> {
        let mut act = Ok(());
        let dirty = self.dirty();
        let bar = ui.title_bar_insets();
        ui.row().w_fill().h(bar.height.max(48.0)).pl(bar.left + 8.0).pr(bar.right + 8.0).gap(4).items_center().drag_window().children(|ui| {
            let home = self.open.is_none();
            // 深色桌面上用白字，浅色桌面上用深字
            let (ink, veil) = if home { (WHITE, WHITE.alpha(0.14)) } else { (TEXT, WHITE.alpha(0.5)) };
            let accent = if matches!(self.view, View::Sheet(_)) { GREEN } else { BLUE };
            if home { ui.row().px(8).children(|ui| { ui.text("Rust WPS").font_bold().text_color(WHITE); }); }
            else if ui.button("首页").small().icon(IconName::ArrowLeft).variant(cpui::ButtonVariant::Ghost).clicked() { act = self.go_home(); }
            let tabs: Vec<(Arc<Store>, String, bool, bool)> = self.tabs.iter().map(|t| match &t.parked {
                None => (t.store.clone(), t.name.clone(), true, dirty),
                Some((v, ..)) => (t.store.clone(), t.name.clone(), false, match v { View::Word(p) => p.dirty(), View::Sheet(s) => s.doc.book().dirty(), View::Home => false }),
            }).collect();
            // 放不下时只显示当前标签附近的几个，其余收进“更多”
            let fit = (((ui.window_size().0 - bar.left - bar.right - 300.0) / 130.0) as usize).max(1);
            let now = tabs.iter().position(|t| t.2).unwrap_or(0);
            let from = (now + 1).saturating_sub(fit).min(tabs.len().saturating_sub(fit));
            ui.row().min_w(0).gap(2).items_center().children(|ui| for (store, name, on, dirty) in tabs.iter().skip(from).take(fit) { ui.key((name, store.dir.as_path()), |ui| {
                let mut shut = false;
                let (_, r) = ui.row().min_w(56).max_w(210).h(30).pl(10).pr(4).gap(7).items_center().rounded(9).bg(if *on { WHITE } else { veil }).when(!*on, |r| r.hover(|s| s.bg(WHITE.alpha(if home { 0.26 } else { 0.8 })))).children_with_response(|ui| {
                    ui.icon(icon(name)).size(15).text_color(if *on { accent } else { ink });
                    ui.text(stem(name)).truncate().font_medium().text_color(if *on { TEXT } else { ink });
                    if *dirty { ui.row().size(6, 6).rounded_full().bg(if home { Color::hex(0xffc53d) } else { accent }).children(|_| {}); }
                    shut = ui.with_theme(cpui::Theme { control_height_sm: 22.0, foreground: if *on { TEXT } else { ink }, secondary: if home { WHITE.alpha(0.2) } else { BG }, muted: if home { WHITE.alpha(0.2) } else { BG }, ..theme() }, |ui| ui.button("").icon(IconName::Close).icon_only().small().ghost().aria_label(format_args!("关闭 {}", stem(name))).tooltip("关闭（Ctrl+W）").clicked());
                });
                if shut { act = self.close_tab(store.clone(), name.clone(), false); }
                else if r.clicked() && !on { act = self.show(store.clone(), name.clone()); }
                ui.context_menu(&r).children(|ui| {
                    if ui.menu_item("重命名…").clicked() { self.rename = Some((store.clone(), name.clone(), stem(name).into())); }
                    if ui.menu_item("关闭").clicked() { act = self.close_tab(store.clone(), name.clone(), false); }
                });
            }); });
            if tabs.len() > fit {
                let more = ui.button(format_args!("共 {} 个", tabs.len())).small().variant(if home { cpui::ButtonVariant::Secondary } else { cpui::ButtonVariant::Ghost }).tooltip("所有打开的文件").response();
                ui.dropdown_menu(&more).children(|ui| for (store, name, on, dirty) in &tabs { ui.key((name, store.dir.as_path()), |ui| {
                    if ui.menu_item(format_args!("{}{}{}", if *on { "✓ " } else { "　" }, stem(name), if *dirty { "（未保存）" } else { "" })).clicked() && !on { act = self.show(store.clone(), name.clone()); }
                }); });
            }
            if home { return; }
            let new = tool(ui, IconName::Plus, "新建或打开", false).response();
            ui.dropdown_menu(&new).children(|ui| {
                if ui.menu_item("新建文档").clicked() { act = self.new_file("word"); }
                if ui.menu_item("新建表格").clicked() { act = self.new_file("sheet"); }
                ui.menu_separator();
                if ui.menu_item("打开文件…").clicked() { Self::pick_file(ui); }
            });
            ui.spacer();
            if ui.button(if dirty { "保存" } else { "已保存" }).small().icon(if dirty { IconName::Save } else { IconName::Check }).variant(if dirty { cpui::ButtonVariant::Primary } else { cpui::ButtonVariant::Ghost }).disabled(!dirty).aria_label("保存").tooltip("Ctrl+S").clicked() { act = self.save(); }
        });
        act
    }
    fn panel(&mut self, ui: &mut Ui<'_>) {
        card(ui.column().w(292).h_fill(), 14).children(|ui| {
            ui.row().w_fill().h(46).pl(16).pr(8).gap(2).items_center().children(|ui| {
                ui.text("AI 改了什么").font_semibold();
                ui.spacer();
                if self.running.is_none() && tool(ui, IconName::RotateCcw, "清空对话", false).clicked() {
                    self.chat.clear();
                    match &self.view { View::Word(p) => if let Ok(mut c) = p.doc.chat.try_lock() { c.clear(); }, View::Sheet(s) => if let Ok(mut c) = s.doc.chat.try_lock() { c.clear(); }, View::Home => {} }
                }
                if tool(ui, IconName::Close, "收起对话", false).clicked() { self.panel = false; }
            });
            ui.scroll().fill().px(16).gap(10).stick_to_end().children(|ui| {
                for (i, (who, t)) in self.chat.iter().enumerate() {
                    ui.key(i, |ui| match who {
                        Who::Me => { ui.row().w_fill().justify_end().children(|ui| { ui.row().max_w(230).px(12).py(8).rounded(12).bg(BG).children(|ui| { ui.text(t).selectable(); }); }); }
                        Who::Step => { ui.row().w_fill().gap(8).items_start().children(|ui| { ui.icon(IconName::Check).size(14).mt(3).text_color(MUTED); ui.text(t).text_sm().muted().w_fill(); }); }
                        Who::Ai => { ui.text(t).selectable().w_fill(); }
                        Who::Error => { ui.row().w_fill().px(12).py(8).rounded(10).bg(Color::hex(0xfef2f2)).children(|ui| { ui.text(t).selectable().text_color(Color::hex(0xb91c1c)).w_fill(); }); }
                    });
                }
                if self.running.is_some() { ui.row().gap(8).items_center().children(|ui| { ui.spinner(); ui.text("正在改…").text_sm().muted(); }); }
            });
            ui.row().h(12).children(|_| {});
        });
    }
    /// 桌子下沿：左边是页数或统计，中间跟 AI 说话，右边缩放
    fn bottom(&mut self, ui: &mut Ui<'_>) {
        let (note, scope) = match &self.view {
            View::Sheet(s) => (s.stats().to_string(), format!("选中 {}", rect_name(s.sel))),
            View::Word(p) if p.ed.empty() => (p.status(), "全文".into()),
            View::Word(p) => (p.status(), format!("选中 {} 个字", p.ed.text().chars().count())),
            View::Home => Default::default(),
        };
        let word = matches!(self.view, View::Word(_));
        let side = if ui.window_size().0 < 1000.0 { 150 } else { 210 };
        ui.row().w_fill().px(12).pb(12).pt(10).gap(12).items_center().children(|ui| {
            ui.row().w(side).pl(6).children(|ui| { ui.text(note).text_sm().text_color(TEXT.alpha(0.72)).tabular_nums(true).truncate(); });
            ui.row().w_fill().min_w(0).justify_center().children(|ui| card(ui.row().w_fill().max_w(640).h(48).pl(8).pr(8).gap(6).items_center(), 24).children(|ui| {
                let more = ui.button("").icon(IconName::Sparkle).icon_only().small().ghost().aria_label("常用说法").tooltip("常用说法").response();
                ui.dropdown_menu(&more).children(|ui| {
                    let list: &[&str] = if word { &["按公文格式排版：标题居中，正文仿宋三号，首行缩进", "检查错别字和病句，直接改好", "把选中的内容改得正式一些", "给全文补上合适的标题层级"] } else { &["表头加粗加底色，数字用千分位，列宽适应内容", "加一行合计和平均值", "把低于平均值的数字标红", "检查有没有重复或明显不对的数据"] };
                    for s in list { if ui.menu_item(s).clicked() { self.prompt = s.to_string(); self.focus_ai = true; } }
                    if !self.panel && !self.chat.is_empty() { ui.menu_separator(); if ui.menu_item("看看之前的对话").clicked() { self.panel = true; } }
                });
                let t = ui.text_input(&mut self.prompt).unframed().w_fill().placeholder("告诉 AI 想改成什么样").aria_label("告诉 AI").response();
                if std::mem::take(&mut self.focus_ai) { ui.focus(&t); }
                ui.text(scope).text_sm().muted();
                if self.running.is_some() {
                    if ui.button("停止").small().outline().icon(IconName::Stop).clicked() { self.stop(); }
                } else {
                    let empty = self.prompt.trim().is_empty();
                    let clicked = ui.button("").icon(IconName::ArrowUp).icon_only().small().primary().aria_label("发送").tooltip("发送（回车）").disabled(empty).clicked();
                    if clicked || t.submitted() && !empty { self.send(ui); }
                }
            }));
            ui.row().w(side).gap(1).justify_end().items_center().children(|ui| if let View::Word(p) = &mut self.view { p.zoomer(ui); } else { ui.text("Ctrl+K 找 AI").text_sm().text_color(TEXT.alpha(0.6)); });
        });
    }
    fn editor(&mut self, ui: &mut Ui<'_>) -> Result<(), String> {
        let mut act = Ok(());
        if let Some(w) = self.warned.clone() {
            ui.row().w_fill().px(14).py(7).gap(10).items_center().bg(Color::hex(0xfffbeb)).children(|ui| {
                ui.text(format_args!("这个文件里的{}暂时不能编辑，保存时会原样保留或提示。", w.join("、"))).text_sm().w_fill();
                if ui.button("知道了").small().ghost().clicked() { self.warned = None; }
            });
        }
        ui.row().w_fill().px(12).pb(12).children(|ui| card(ui.row().w_fill().px(8).py(6).gap(2).items_center().flex_wrap(), 14).children(|ui| match &mut self.view {
            View::Sheet(s) => s.toolbar(ui),
            View::Word(p) => p.toolbar(ui),
            View::Home => {}
        }));
        let side = self.panel && (!self.chat.is_empty() || self.running.is_some());
        ui.row().fill().min_h(0).pr(if side { 12 } else { 0 }).gap(12).children(|ui| {
            match &mut self.view {
                View::Sheet(s) => { ui.row().fill().min_w(0).pl(12).pr(if side { 0 } else { 12 }).children(|ui| { card(ui.column().fill().min_w(0).p(6), 14).children(|ui| s.ui(ui)); }); }
                View::Word(p) => { ui.column().fill().min_w(0).children(|ui| p.ui(ui)); }
                View::Home => {}
            }
            if side { self.panel(ui); }
        });
        self.bottom(ui);
        let ask = match &mut self.view { View::Sheet(s) => std::mem::take(&mut s.want_ai), View::Word(p) => std::mem::take(&mut p.want_ai), View::Home => false };
        if ask || ui.shortcut_pressed(Shortcut::command('k')) { self.focus_ai = true; ui.request_repaint(); }
        let err = match &mut self.view { View::Sheet(s) => s.err.take(), View::Word(p) => p.err.take(), View::Home => None };
        if let View::Word(p) = &mut self.view && std::mem::take(&mut p.want_template) {
            ui.show_file_dialog("template", FileDialog::open_file().title("选择模板").filter("Word 文档", &["docx", "dotx"]));
        }
        if ui.shortcut_pressed(Shortcut::command('s')) { act = self.save(); }
        act.and(err.map_or(Ok(()), Err))
    }

    fn dialogs(&mut self, ui: &mut Ui<'_>) -> Result<(), String> {
        let mut act = Ok(());
        if self.rename.is_some() && !ui.is_dialog_open("rename") { ui.open_dialog("rename"); }
        ui.dialog("rename").title("重命名").children(|ui| {
            let Some((_, _, t)) = &mut self.rename else { return };
            let go = ui.text_input(t).w_fill().autofocus().aria_label("新名字").submitted();
            ui.row().w_fill().gap(8).pt(12).justify_end().children(|ui| {
                if ui.button("取消").ghost().clicked() { self.rename = None; ui.close_dialog("rename"); }
                if (ui.button("重命名").primary().clicked() || go) && let Some((store, old, t)) = self.rename.take() {
                    act = store.rename(&old, &format!("{}{}", t.trim(), &old[stem(&old).len()..])).map(|new| self.renamed(&store, &old, new));
                    self.listed = false;
                    ui.close_dialog("rename");
                }
            });
        });
        if ui.dialog_dismissed("rename") { self.rename = None; }

        if self.trash.is_some() && !ui.is_dialog_open("trash") { ui.open_dialog("trash"); }
        ui.dialog("trash").title("移到回收站").children(|ui| {
            ui.text(format_args!("“{}”会移到文件夹里的回收站，可以自己找回来。", self.trash.as_deref().unwrap_or(""))).w_fill();
            ui.row().w_fill().gap(8).pt(12).justify_end().children(|ui| {
                if ui.button("取消").ghost().clicked() { self.trash = None; ui.close_dialog("trash"); }
                if ui.button("移到回收站").danger().clicked() && let Some(n) = self.trash.take() { act = self.home.trash(&n); let home = self.home.clone(); if act.is_ok() { self.tabs.retain(|t| !t.is(&home, &n)); } self.listed = false; ui.close_dialog("trash"); }
            });
        });
        if ui.dialog_dismissed("trash") { self.trash = None; }

        if self.report.is_some() && !ui.is_dialog_open("report") { ui.open_dialog("report"); }
        ui.dialog("report").title("已套用模板").children(|ui| {
            let Some((done, todo)) = &self.report else { return };
            ui.text("另存成了新文件，原来的文档没有动。").muted();
            ui.column().w_fill().gap(6).pt(10).children(|ui| for d in done { ui.row().w_fill().gap(8).items_start().children(|ui| { ui.icon(IconName::Check).size(15).text_color(BLUE); ui.text(d).w_fill(); }); });
            if !todo.is_empty() {
                ui.row().pt(12).children(|ui| { ui.text("还要你看一下").font_semibold(); });
                ui.column().w_fill().gap(6).pt(6).children(|ui| for d in todo { ui.row().w_fill().gap(8).items_start().children(|ui| { ui.row().size(6, 6).mt(7).mx(4).rounded_full().bg(Color::hex(0xd97706)).children(|_| {}); ui.text(d).w_fill(); }); });
            }
            ui.row().w_fill().pt(14).justify_end().children(|ui| if ui.button("知道了").primary().clicked() { self.report = None; ui.close_dialog("report"); });
        });
        if ui.dialog_dismissed("report") { self.report = None; }

        if self.shut.is_some() && !ui.is_dialog_open("shut") { ui.open_dialog("shut"); }
        ui.dialog("shut").title("要保存修改吗？").children(|ui| {
            let Some((store, name)) = self.shut.clone() else { return };
            ui.text(format_args!("“{}”有修改还没保存。不保存的话，这些修改会丢掉。", stem(&name))).w_fill();
            ui.row().w_fill().gap(8).pt(14).justify_end().children(|ui| {
                let (no, back, yes) = (ui.button("不保存").ghost().clicked(), ui.button("取消").outline().clicked(), ui.button("保存").primary().clicked());
                if !(no || back || yes) { return; }
                self.shut = None;
                ui.close_dialog("shut");
                if yes { act = self.save_all(&[(store.clone(), name.clone())]); }
                if !back && act.is_ok() { act = self.close_tab(store, name, true); }
            });
        });
        if ui.dialog_dismissed("shut") { self.shut = None; }

        if self.closing.is_some() && !ui.is_dialog_open("close") { ui.open_dialog("close"); }
        ui.dialog("close").title("还有修改没保存").children(|ui| {
            let Some(list) = self.closing.clone() else { return };
            ui.column().w_fill().gap(4).children(|ui| for (_, n) in &list { ui.text(n).w_fill(); });
            ui.row().w_fill().gap(8).pt(14).justify_end().children(|ui| {
                if ui.button("不保存").ghost().clicked() { self.quit = true; }
                if ui.button("取消").outline().clicked() { self.closing = None; ui.close_dialog("close"); }
                if ui.button("全部保存").primary().clicked() { match self.save_all(&list) { Ok(()) => self.quit = true, Err(e) => { act = Err(e); self.closing = None; ui.close_dialog("close"); } } }
            });
        });
        if ui.dialog_dismissed("close") { self.closing = None; }
        if self.quit { ui.quit(); }
        act
    }
    /// 改名后，标签和最近列表里的名字跟着改
    fn renamed(&mut self, store: &Arc<Store>, old: &str, new: String) {
        for t in &mut self.tabs { if t.is(store, old) { t.name = new.clone(); } }
        if let Some(o) = &mut self.open && Arc::ptr_eq(&o.store, store) && o.name == old { o.name = new.clone(); }
        let was = store.dir.join(old);
        for p in &mut self.recent { if *p == was { *p = store.dir.join(&new); } }
        self.keep_recent();
    }
    pub fn new_file(&mut self, kind: &str) -> Result<(), String> {
        let n = self.home.create(kind)?;
        self.show(self.home.clone(), n)
    }
    #[cfg(test)]
    pub fn tab_names(&self) -> Vec<&str> { self.tabs.iter().map(|t| t.name.as_str()).collect() }
    #[cfg(test)]
    pub fn switch(&mut self, i: usize) -> Result<(), String> { let (s, n) = (self.tabs[i].store.clone(), self.tabs[i].name.clone()); self.show(s, n) }
    #[cfg(test)]
    pub fn busy(&self) -> bool { self.running.is_some() }
    #[cfg(test)]
    pub fn said(&self) -> Vec<&str> { self.chat.iter().map(|c| c.1.as_str()).collect() }
    #[cfg(test)]
    pub fn dir(&self) -> PathBuf { self.home.dir.clone() }
    #[cfg(test)]
    pub fn page(&mut self) -> &mut Page { match &mut self.view { View::Word(p) => p, _ => panic!("没有打开文档") } }
    #[cfg(test)]
    pub fn grid(&mut self) -> &mut Sheet { match &mut self.view { View::Sheet(s) => s, _ => panic!("没有打开表格") } }
}

/// 程序出错退出时，把没保存的内容另存一份。正常退出前都问过用户，不用管
impl Drop for Wps {
    fn drop(&mut self) {
        if !std::thread::panicking() { return; }
        if let View::Word(p) = &mut self.view { let _ = p.flush(); }
        for s in self.stores.values() { s.rescue(); }
    }
}

impl App for Wps {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        self.listen();
        let fs = ui.font_system().clone();
        let mut res: Vec<Result<(), String>> = vec![];
        for p in std::mem::take(&mut self.start).into_iter().take(1) { res.push(self.open_path(&p)); }
        let pick = |ui: &Ui<'_>, k: &str| ui.file_dialog_result(k).and_then(|p| p.first().cloned());
        if let Some(p) = pick(ui, "open") { res.push(self.open_path(&p)); }
        if let Some(p) = pick(ui, "paper") { res.push(self.open_path(&p)); if let View::Word(w) = &mut self.view { w.want_template = true; } }
        if let Some(p) = pick(ui, "template") { res.push(self.template(&p, &fs)); }
        if let Some(p) = ui.dropped_files().first().cloned() {
            let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
            res.push(match (&mut self.view, ext.as_str()) {
                (View::Word(w), "png" | "jpg" | "jpeg") => std::fs::read(&p).map_err(|e| e.to_string()).and_then(|b| w.insert_image(&b)),
                _ => self.open_path(&p),
            });
        }
        if ui.shortcut_pressed(Shortcut::command('o')) { Self::pick_file(ui); }
        if ui.shortcut_pressed(Shortcut::command('w')) && let Some(o) = &self.open { let (s, n) = (o.store.clone(), o.name.clone()); res.push(self.close_tab(s, n, false)); }
        let (desk, accent) = match &self.view { View::Home => (DESK_HOME, BLUE), View::Word(_) => (DESK_WORD, BLUE), View::Sheet(_) => (DESK_SHEET, GREEN) };
        // 换强调色时留着原来的动画设置
        let now = ui.theme().clone();
        if now.accent != accent { ui.set_theme(cpui::Theme { motion: now.motion, motion_effects: now.motion_effects, ..tinted(accent) }); }
        ui.column().fill().bg(desk).children(|ui| { res.push(self.title_bar(ui)); res.push(if matches!(self.view, View::Home) { self.home(ui) } else { self.editor(ui) }); });
        res.push(self.dialogs(ui));
        for e in res.into_iter().filter_map(Result::err) { ui.toast(e).danger(); }
        ui.set_title(match &self.open { Some(o) => format!("{} - Rust WPS", stem(&o.name)), None => "Rust WPS".into() });
    }
    fn paint(&mut self, tag: u32, f: &mut Frame<'_>, r: Rect) {
        match &self.view { View::Sheet(s) if tag == sheet::TAG => s.paint(f, r), View::Word(p) if tag == doc::TAG => p.paint(f, r), _ => {} }
    }
    fn close_requested(&mut self, _: Window) -> bool {
        if self.leave().is_err() { return true; }
        let list = self.unsaved();
        if self.quit || list.is_empty() { return true; }
        self.closing = Some(list);
        false
    }
}

/// 首页的三张纸样：一张信纸、一张方格纸、一份正在换格式的稿子
fn sample(p: &mut Painter<'_>, k: i32) {
    let up = if p.response().hovered() { 0.0 } else { 4.0 };
    let paper = |p: &mut Painter<'_>, x: f32, y: f32, w: f32, h: f32, c: Color| {
        for (d, a) in [(5.0, 0.07), (3.0, 0.09), (1.0, 0.12)] { p.rounded(Rect::new(x - d, y - d + 3.0, w + d * 2.0, h + d * 2.0), 4.0 + d, Color::hex(0x0a1748).alpha(a)); }
        p.rounded(Rect::new(x, y, w, h), 4.0, c);
    };
    let bar = |p: &mut Painter<'_>, x: f32, y: f32, w: f32, h: f32, c: Color| p.rounded(Rect::new(x, y, w, h), 1.5, c);
    match k {
        0 => {
            paper(p, 6.0, up + 4.0, 92.0, 122.0, WHITE);
            bar(p, 20.0, up + 24.0, 2.0, 18.0, BLUE);
            for i in 0..5 { p.rect(Rect::new(20.0, up + 56.0 + i as f32 * 13.0, 64.0, 1.0), Color::hex(0xd5def6)); }
        }
        1 => {
            paper(p, 6.0, up + 4.0, 92.0, 122.0, WHITE);
            p.rounded(Rect::new(6.0, up + 4.0, 92.0, 17.0), cpui::Corners { top_left: 4.0, top_right: 4.0, bottom_left: 0.0, bottom_right: 0.0 }, Color::hex(0xbfe5d0));
            for i in 1..7 { p.rect(Rect::new(6.0, up + 4.0 + i as f32 * 17.0, 92.0, 1.0), Color::hex(0xd3e9dd)); }
            for i in 1..3 { p.rect(Rect::new(6.0 + i as f32 * 30.6, up + 4.0, 1.0, 122.0), Color::hex(0xd3e9dd)); }
            let (x, y) = (36.6, up + 38.0);
            for r in [Rect::new(x, y, 32.0, 2.0), Rect::new(x, y + 17.0, 32.0, 2.0), Rect::new(x, y, 2.0, 18.0), Rect::new(x + 30.6, y, 2.0, 19.0)] { p.rect(r, GREEN); }
        }
        _ => {
            paper(p, 2.0, up + 14.0, 76.0, 102.0, Color::hex(0xdfe6fa));
            for (i, w) in [40.0, 52.0, 34.0, 50.0].into_iter().enumerate() { bar(p, 10.0, up + 28.0 + i as f32 * 12.0, w, 3.0, Color::hex(0xb3c1ea)); }
            paper(p, 24.0, up + 4.0, 78.0, 106.0, WHITE);
            bar(p, 44.0, up + 18.0, 38.0, 5.0, TEXT);
            for (i, (x, w)) in [(42.0, 50.0), (34.0, 58.0), (34.0, 40.0), (42.0, 50.0), (34.0, 58.0), (34.0, 30.0)].into_iter().enumerate() { bar(p, x, up + 34.0 + i as f32 * 11.0, w, 3.0, Color::hex(0xc4cde6)); }
            p.rounded(Rect::new(74.0, up + 90.0, 29.0, 29.0), 14.5, Color::hex(0xffc53d));
            p.icon(IconName::Brush, Rect::new(80.0, up + 96.0, 17.0, 17.0), TEXT);
        }
    }
}

fn icon(name: &str) -> IconName { if is_word(name) { IconName::FileText } else { IconName::Table } }
fn stem(n: &str) -> &str { n.rsplit_once('.').map_or(n, |s| s.0) }
fn ago(ms: u64) -> String {
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    match now.saturating_sub(ms / 1000) / 60 {
        0 => "刚刚".into(),
        m @ 1..60 => format!("{m} 分钟前"),
        m @ 60..1440 => format!("{} 小时前", m / 60),
        m @ 1440..43200 => format!("{} 天前", m / 1440),
        m => format!("{} 个月前", m / 43200),
    }
}
