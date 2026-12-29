//! 窗口外壳：首页、标题栏、打开和保存、AI 面板、套用模板。
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::SystemTime;

use cpui::{App, Color, CursorIcon, FileDialog, Frame, IconName, Rect, Shortcut, Ui, Window};
use rust_wps::ai::{Ai, Ask, Assist};
use rust_wps::range::rect_name;
use rust_wps::store::{Doc, Store, is_word};
use serde_json::Value;

use crate::doc::{self, Page};
use crate::fonts;
use crate::look::*;
use crate::sheet::{self, Sheet};

enum View { Home, Sheet(Box<Sheet>), Word(Box<Page>) }
struct Open { store: Arc<Store>, name: String }
#[derive(PartialEq, Clone, Copy)]
enum Who { Me, Step, Ai, Error }
struct Running { rx: Receiver<Value>, task: tokio::task::JoinHandle<()> }

pub struct Wps {
    home: Arc<Store>,
    stores: HashMap<PathBuf, Arc<Store>>,
    view: View,
    open: Option<Open>,
    tz: String,
    files: Vec<Value>,
    recent: Vec<PathBuf>,
    listed: bool,
    // AI
    ai: Arc<Ai>,
    runtime: Option<tokio::runtime::Runtime>,
    running: Option<Running>,
    panel: bool,
    chat: Vec<(Who, String)>,
    prompt: String,
    // 对话框
    rename: Option<(String, String)>,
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
            view: View::Home, open: None, tz: iana_time_zone::get_timezone().unwrap_or("Asia/Shanghai".into()), files: vec![], recent, listed: false,
            ai: Arc::new(Ai { model }), runtime: None, running: None, panel: true, chat: vec![], prompt: String::new(),
            rename: None, trash: None, report: None, closing: None, warned: None, quit: false, start,
        })
    }

    // ======== 打开和保存 ========
    fn show(&mut self, store: Arc<Store>, name: String) -> Result<(), String> {
        self.leave()?;
        let warnings;
        self.view = if is_word(&name) {
            let d = store.word(&name)?;
            warnings = d.warnings.clone();
            View::Word(Box::new(Page::new(d)?))
        } else {
            let d = store.get(&name, &self.tz)?;
            warnings = d.warnings.clone();
            View::Sheet(Box::new(Sheet::new(d)))
        };
        self.warned = (!warnings.is_empty()).then_some(warnings);
        self.open = Some(Open { store, name });
        self.chat.clear();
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
        self.leave()?;
        (self.view, self.open, self.listed) = (View::Home, None, false);
        Ok(())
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
    fn home(&mut self, ui: &mut Ui<'_>) -> Result<(), String> {
        if !std::mem::replace(&mut self.listed, true) { self.files = self.home.list()?; }
        let mut act: Option<Result<(), String>> = None;
        ui.with_theme(on_ink(), |ui| {
            let bar = ui.title_bar_insets();
            ui.column().w_fill().bg(INK).drag_window().items_center().pt(bar.height.max(18.0) + 8.0).pb(74).children(|ui| {
                ui.row().w_fill().max_w(1000).px(40).children(|ui| for (i, c) in "我的文件".chars().enumerate() {
                    // 稿纸格子
                    ui.key(i, |ui| ui.row().size(54, 54).when(i > 0, |r| r.ml(-1)).center().border(1, Color::hex(0x3f5674)).children(|ui| {
                        ui.text(c).font(fonts::kind(fonts::SONG)).text_size(32).text_color(Color::hex(0xf3f6fb));
                    }));
                });
            });
        });
        ui.column().w_fill().h(66).bg(BG).items_center().children(|ui| {
            // 一半压在深色横幅上
            ui.column().w_fill().max_w(1000).px(40).mt(-44).children(|ui| {
                ui.row().w_fill().gap(16).children(|ui| {
                    for (icon, color, t, sub, k) in [(IconName::FileText, BLUE, "新建文档", "写论文、报告、通知", 0), (IconName::Table, GREEN, "新建表格", "算数、统计、列清单", 1), (IconName::FolderOpen, INK_2, "打开本地文件", "也可以直接拖进窗口", 2)] {
                        let (_, r) = ui.key(k, |ui| ui.row().w_fill().h(88).px(20).gap(14).items_center().rounded(10).bg(WHITE).shadow(16, 4, INK.alpha(0.12)).hover(move |s| s.shadow(24, 6, INK.alpha(0.2))).children_with_response(|ui| {
                            ui.row().size(42, 42).center().rounded(9).bg(color).children(|ui| { ui.icon(icon).size(21).text_color(WHITE); });
                            ui.column().gap(3).children(|ui| {
                                ui.text(t).font_semibold().text_size(15.5);
                                ui.text(sub).text_sm().muted();
                            });
                        }));
                        if r.hovered() { ui.set_cursor(CursorIcon::Pointer); }
                        if r.clicked() {
                            if k == 2 { ui.show_file_dialog("open", FileDialog::open_file().title("打开文件").filter("文档和表格", &["docx", "xlsx", "csv"])); }
                            else { act = Some(self.new_file(if k == 0 { "word" } else { "sheet" })); }
                        }
                    }
                });
            });
        });
        ui.scroll().fill().bg(BG).children(|ui| {
            ui.column().w_fill().max_w(1000).px(40).pb(40).self_center().children(|ui| {
                let recent = self.recent.clone();
                let recent: Vec<&PathBuf> = recent.iter().filter(|p| p.exists()).collect();
                if self.files.is_empty() && recent.is_empty() {
                    ui.column().w_fill().items_center().gap(6).py(40).children(|ui| {
                        ui.text("还没有文件").font_semibold();
                        ui.text("新建一个，或者把 docx、xlsx 拖到窗口里").muted();
                    });
                }
                if !recent.is_empty() {
                    ui.text("最近打开").text_sm().muted().font_medium();
                    ui.column().w_fill().pt(4).pb(18).children(|ui| for p in recent {
                        let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                        let dir = p.parent().map(|d| d.display().to_string()).unwrap_or_default();
                        ui.key(p, |ui| if row(ui, &name, &dir, "").0 { act = Some(self.open_path(p)); });
                    });
                }
                if !self.files.is_empty() { ui.text("保存在这里的").text_sm().muted().font_medium(); }
                let files = std::mem::take(&mut self.files);
                ui.column().w_fill().pt(4).children(|ui| for f in &files {
                    let name = f["name"].as_str().unwrap_or("").to_string();
                    let dirty = f["dirty"].as_bool() == Some(true);
                    let when = ago(f["modified"].as_u64().unwrap_or(0));
                    ui.key(&name, |ui| {
                        let (open, r) = row(ui, &name, &if dirty { format!("{when} · 有修改没保存") } else { when }, &size(f["size"].as_u64().unwrap_or(0)));
                        if open { act = Some(self.show(self.home.clone(), name.clone())); }
                        ui.context_menu(&r).children(|ui| {
                            if ui.menu_item("打开").clicked() { act = Some(self.show(self.home.clone(), name.clone())); }
                            if ui.menu_item("重命名").clicked() { self.rename = Some((name.clone(), stem(&name).into())); }
                            ui.menu_separator();
                            if ui.menu_item("移到回收站").danger().clicked() { self.trash = Some(name.clone()); }
                        });
                    });
                });
                if self.files.is_empty() { self.files = files; }
            });
        });
        act.unwrap_or(Ok(()))
    }

    // ======== 编辑窗口 ========
    fn title_bar(&mut self, ui: &mut Ui<'_>) -> Result<(), String> {
        let Some(name) = self.open.as_ref().map(|o| o.name.clone()) else { return Ok(()) };
        let mut act = Ok(());
        let dirty = self.dirty();
        ui.with_theme(on_ink(), |ui| {
            let bar = ui.title_bar_insets();
            ui.row().w_fill().h(bar.height.max(44.0)).pl(bar.left + 10.0).pr(bar.right + 10.0).gap(8).items_center().bg(INK).drag_window().children(|ui| {
                if tool(ui, IconName::ArrowLeft, "返回我的文件", false).clicked() { act = self.go_home(); }
                let word = is_word(&name);
                ui.icon(if word { IconName::FileText } else { IconName::Table }).size(17).text_color(if word { Color::hex(0x8fb0ee) } else { Color::hex(0x6fcf9f) });
                ui.text(stem(&name)).font_semibold().truncate();
                ui.text(if dirty { "未保存" } else { "已保存" }).text_sm().muted();
                ui.spacer();
                if ui.button("保存").small().icon(IconName::Save).ghost().disabled(!dirty).tooltip("Ctrl+S").clicked() { act = self.save(); }
                let r = ui.button("AI").small().icon(IconName::Sparkle).variant(if self.panel { cpui::ButtonVariant::Secondary } else { cpui::ButtonVariant::Ghost }).tooltip("让 AI 来改").clicked();
                if r { self.panel = !self.panel; }
            });
        });
        act
    }
    fn panel(&mut self, ui: &mut Ui<'_>) {
        let word = matches!(self.view, View::Word(_));
        ui.row().w(1).h_fill().bg(LINE).children(|_| {});
        ui.column().w(312).h_fill().bg(WHITE).children(|ui| {
            ui.row().w_fill().h(44).px(16).gap(8).items_center().children(|ui| {
                ui.row().size(7, 7).rounded_full().bg(RED_DOT).children(|_| {});
                ui.text("让 AI 来改").font_semibold();
                ui.spacer();
                if !self.chat.is_empty() && self.running.is_none() && tool(ui, IconName::RotateCcw, "清空对话", false).clicked() {
                    self.chat.clear();
                    match &self.view { View::Word(p) => if let Ok(mut c) = p.doc.chat.try_lock() { c.clear(); }, View::Sheet(s) => if let Ok(mut c) = s.doc.chat.try_lock() { c.clear(); }, View::Home => {} }
                }
            });
            ui.scroll().fill().px(16).gap(10).stick_to_end().children(|ui| {
                if self.chat.is_empty() {
                    ui.text(if word { "说清楚想要什么样子，AI 直接改这篇文档。改完可以撤销。" } else { "说清楚想要什么样子，AI 直接改这张表。改完可以撤销。" }).muted().w_fill();
                    let list: &[&str] = if word { &["按公文格式排版：标题居中，正文仿宋三号，首行缩进", "检查错别字和病句，直接改好", "把选中的内容改得正式一些", "给全文补上合适的标题层级"] } else { &["表头加粗加底色，数字用千分位，列宽适应内容", "加一行合计和平均值", "把低于平均值的数字标红", "检查有没有重复或明显不对的数据"] };
                    for s in list {
                        ui.key(s, |ui| {
                            let (_, r) = ui.row().w_fill().px(12).py(9).rounded(8).border(1, LINE).hover(|s| s.bg(BG)).children_with_response(|ui| { ui.text(s).w_fill(); });
                            if r.hovered() { ui.set_cursor(CursorIcon::Pointer); }
                            if r.clicked() { self.prompt = s.to_string(); }
                        });
                    }
                }
                for (i, (who, t)) in self.chat.iter().enumerate() {
                    ui.key(i, |ui| match who {
                        Who::Me => { ui.row().w_fill().justify_end().children(|ui| { ui.row().max_w(250).px(12).py(8).rounded(10).bg(TINT).children(|ui| { ui.text(t).selectable(); }); }); }
                        Who::Step => { ui.row().w_fill().gap(8).items_start().children(|ui| { ui.row().size(5, 5).mt(7).rounded_full().bg(RED_DOT).children(|_| {}); ui.text(t).text_sm().muted().w_fill(); }); }
                        Who::Ai => { ui.text(t).selectable().w_fill(); }
                        Who::Error => { ui.row().w_fill().px(12).py(8).rounded(8).bg(Color::hex(0xfbeeea)).children(|ui| { ui.text(t).selectable().text_color(Color::hex(0xa93320)).w_fill(); }); }
                    });
                }
                if self.running.is_some() { ui.row().gap(8).items_center().children(|ui| { ui.spinner(); ui.text("正在改…").text_sm().muted(); }); }
            });
            ui.column().w_fill().p(12).gap(6).children(|ui| {
                let scope = match &self.view {
                    View::Sheet(s) => format!("{} · 选中 {}", s.name(), rect_name(s.sel)),
                    View::Word(p) if p.ed.empty() => "全文".into(),
                    View::Word(p) => format!("选中 {} 个字", p.ed.text().chars().count()),
                    View::Home => String::new(),
                };
                ui.text(scope).text_sm().muted().truncate();
                let t = ui.textarea(&mut self.prompt).multiline(3).max_rows(8).w_fill().placeholder("想改成什么样？").aria_label("告诉 AI").response();
                let go = t.focused() && ui.shortcut_pressed(Shortcut::command(cpui::Key::Enter));
                ui.row().w_fill().items_center().children(|ui| {
                    ui.text("Ctrl+Enter 发送").text_sm().muted();
                    ui.spacer();
                    if self.running.is_some() {
                        if ui.button("停止").small().outline().icon(IconName::Stop).clicked() { self.stop(); }
                    } else {
                        let empty = self.prompt.trim().is_empty();
                        let clicked = ui.with_theme(theme().with_accent(RED), |ui| ui.button("发送").small().primary().icon(IconName::Send).disabled(empty).clicked());
                        if clicked || go { self.send(ui); }
                    }
                });
            });
        });
    }
    fn editor(&mut self, ui: &mut Ui<'_>) -> Result<(), String> {
        let mut act = self.title_bar(ui);
        if let Some(w) = self.warned.clone() {
            ui.row().w_fill().px(14).py(7).gap(10).items_center().bg(Color::hex(0xfff6e0)).children(|ui| {
                ui.text(format_args!("这个文件里的{}暂时不能编辑，保存时会原样保留或提示。", w.join("、"))).text_sm().w_fill();
                if ui.button("知道了").small().ghost().clicked() { self.warned = None; }
            });
        }
        ui.row().w_fill().px(8).py(5).gap(2).items_center().flex_wrap().bg(WHITE).children(|ui| match &mut self.view {
            View::Sheet(s) => s.toolbar(ui),
            View::Word(p) => p.toolbar(ui),
            View::Home => {}
        });
        ui.separator();
        ui.row().fill().children(|ui| {
            ui.column().fill().min_w(0).children(|ui| match &mut self.view {
                View::Sheet(s) => s.ui(ui),
                View::Word(p) => {
                    p.ui(ui);
                    ui.separator();
                    ui.row().w_fill().h(28).px(14).gap(16).items_center().bg(WHITE).children(|ui| {
                        ui.text(format_args!("第 {} 页，共 {} 页", p.page_now(), p.lay.pages.len())).text_sm().muted();
                        ui.text(format_args!("{} 字", p.words.1)).text_sm().muted();
                    });
                }
                View::Home => {}
            });
            if self.panel { self.panel(ui); }
        });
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
            let Some((_, t)) = &mut self.rename else { return };
            let go = ui.text_input(t).w_fill().autofocus().aria_label("新名字").submitted();
            ui.row().w_fill().gap(8).pt(12).justify_end().children(|ui| {
                if ui.button("取消").ghost().clicked() { self.rename = None; ui.close_dialog("rename"); }
                if (ui.button("重命名").primary().clicked() || go) && let Some((old, t)) = self.rename.take() {
                    act = self.home.rename(&old, &format!("{}{}", t.trim(), &old[stem(&old).len()..])).map(|_| ());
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
                if ui.button("移到回收站").danger().clicked() && let Some(n) = self.trash.take() { act = self.home.trash(&n); self.listed = false; ui.close_dialog("trash"); }
            });
        });
        if ui.dialog_dismissed("trash") { self.trash = None; }

        if self.report.is_some() && !ui.is_dialog_open("report") { ui.open_dialog("report"); }
        ui.dialog("report").title("已套用模板").children(|ui| {
            let Some((done, todo)) = &self.report else { return };
            ui.text("另存成了新文件，原来的文档没有动。").muted();
            ui.column().w_fill().gap(6).pt(10).children(|ui| for d in done { ui.row().w_fill().gap(8).items_start().children(|ui| { ui.icon(IconName::Check).size(15).text_color(GREEN); ui.text(d).w_fill(); }); });
            if !todo.is_empty() {
                ui.row().pt(12).children(|ui| { ui.text("还要你看一下").font_semibold(); });
                ui.column().w_fill().gap(6).pt(6).children(|ui| for d in todo { ui.row().w_fill().gap(8).items_start().children(|ui| { ui.row().size(6, 6).mt(7).mx(4).rounded_full().bg(Color::hex(0xd99a1c)).children(|_| {}); ui.text(d).w_fill(); }); });
            }
            ui.row().w_fill().pt(14).justify_end().children(|ui| if ui.button("知道了").primary().clicked() { self.report = None; ui.close_dialog("report"); });
        });
        if ui.dialog_dismissed("report") { self.report = None; }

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
    pub fn new_file(&mut self, kind: &str) -> Result<(), String> {
        let n = self.home.create(kind)?;
        self.show(self.home.clone(), n)
    }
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
        if let Some(p) = pick(ui, "template") { res.push(self.template(&p, &fs)); }
        if let Some(p) = ui.dropped_files().first().cloned() {
            let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
            res.push(match (&mut self.view, ext.as_str()) {
                (View::Word(w), "png" | "jpg" | "jpeg") => std::fs::read(&p).map_err(|e| e.to_string()).and_then(|b| w.insert_image(&b)),
                _ => self.open_path(&p),
            });
        }
        if ui.shortcut_pressed(Shortcut::command('o')) { ui.show_file_dialog("open", FileDialog::open_file().title("打开文件").filter("文档和表格", &["docx", "xlsx", "csv"])); }
        ui.column().fill().bg(WHITE).children(|ui| res.push(if matches!(self.view, View::Home) { self.home(ui) } else { self.editor(ui) }));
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

/// 文件列表的一行：图标、名字、说明、大小
fn row(ui: &mut Ui<'_>, name: &str, note: &str, size: &str) -> (bool, cpui::Response) {
    let word = is_word(name);
    let (_, r) = ui.row().w_fill().h(46).px(12).gap(12).items_center().rounded(8).hover(|s| s.bg(WHITE)).children_with_response(|ui| {
        ui.icon(if word { IconName::FileText } else { IconName::Table }).size(19).text_color(if word { BLUE } else { GREEN });
        ui.text(stem(name)).truncate().w_fill();
        ui.text(note).text_sm().muted().truncate();
        if !size.is_empty() { ui.row().w(64).justify_end().children(|ui| { ui.text(size).text_sm().muted().tabular_nums(true); }); }
    });
    if r.hovered() { ui.set_cursor(CursorIcon::Pointer); }
    (r.clicked(), r)
}
fn stem(n: &str) -> &str { n.rsplit_once('.').map_or(n, |s| s.0) }
fn size(n: u64) -> String { if n < 1024 * 1024 { format!("{} KB", n.div_ceil(1024)) } else { format!("{:.1} MB", n as f64 / 1048576.0) } }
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
