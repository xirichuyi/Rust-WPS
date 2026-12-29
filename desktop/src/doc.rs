//! 文档界面：纸张、光标和选区、工具栏、查找。
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use cpui::{Bitmap, Color, CursorIcon, Font, FontWeight, Frame, IconName, Key, Rect, Response, Shortcut, Sizing, Ui};
use rust_wps::store::Doc;
use rust_wps::word::Word;
use rust_wps::word::model::{Node, Para};
use serde_json::{Value, json};

use crate::edit::{Editor, Pos};
use crate::fonts::{self, SONG};
use crate::layout::{Engine, Glyphs, Item, Layout, Line, PX, color, units};
use crate::kit::{self, Glyph};
use crate::look::*;

pub const TAG: u32 = 2;
const BLINK: Duration = Duration::from_millis(530);
/// 图片缩放好的像素：宽、高、RGBA
type Pixels = Rc<(u32, u32, Vec<u8>)>;

#[derive(Clone, Copy, PartialEq)]
enum Drag { Text, Words(usize, usize), Bar(f32, f32) }

pub struct Page {
    pub doc: Arc<Doc<Word>>,
    pub ed: Editor,
    pub engine: Engine,
    pub lay: Layout,
    laid: u64,
    scroll: (f32, f32),
    size: (f32, f32),
    origin: (f32, f32),
    drag: Option<Drag>,
    /// 上下移动时保持的横坐标
    goal: Option<f32>,
    preedit: String,
    clip: Option<(String, Vec<Node>)>,
    bitmaps: RefCell<HashMap<String, Option<Bitmap>>>,
    scaled: RefCell<HashMap<(String, u32, u32), Pixels>>,
    find: Option<Find>,
    pub grab_focus: bool,
    focused: bool,
    blink: Instant,
    /// 上一次点击：时间、位置、连击几下
    click: (Instant, (f32, f32), u32),
    pub err: Option<String>,
    rev: u64,
    pub words: (u64, usize),
    pub want_template: bool,
    pub want_ai: bool,
    zoom: f32,
    link: Option<String>,
    /// 工具栏的面板开着
    panel: bool,
    /// 选区是用鼠标选的，显示浮动工具条
    bubble: bool,
    /// 鼠标离浮动条最近到过多远
    near: f32,
}
#[derive(Default)]
struct Find { q: String, to: String, hits: Vec<(Pos, Pos)>, at: usize, rev: u64, focus: bool }

impl Page {
    pub fn new(doc: Arc<Doc<Word>>) -> Result<Self, String> {
        let ed = Editor::new(&doc.book())?;
        Ok(Page {
            doc, ed, engine: Engine::default(), lay: Layout::default(), laid: 0, scroll: (0.0, 0.0), size: (800.0, 600.0), origin: (0.0, 0.0),
            drag: None, goal: None, preedit: String::new(), clip: None, bitmaps: RefCell::default(), scaled: RefCell::default(), find: None,
            grab_focus: true, focused: true, blink: Instant::now(), click: (Instant::now(), (-9.0, -9.0), 0), err: None, rev: 0, words: (0, 0), want_template: false, want_ai: false, zoom: 1.0, link: None, panel: false, bubble: false, near: f32::MAX,
        })
    }
    pub fn relayout(&mut self, fs: &cpui::FontSystem) {
        if self.laid == self.ed.rev { return; }
        if std::mem::take(&mut self.ed.restyled) { self.engine.reset(); }
        self.lay = self.engine.layout(fs, &self.ed.attrs, &self.ed.blocks);
        self.laid = self.ed.rev;
        self.rev += 1;
    }
    /// 把改动交给引擎。AI 正在改时不行
    pub fn flush(&mut self) -> Result<(), String> {
        let doc = self.doc.clone();
        let mut w = doc.editable()?;
        self.ed.flush(&mut w)
    }
    pub fn pull(&mut self, merge: bool) -> Result<(), String> {
        let doc = self.doc.clone();
        self.ed.pull(&doc.book(), merge)?;
        Ok(())
    }
    pub fn dirty(&self) -> bool { self.doc.book().dirty() || self.ed.pending() }
    pub fn has_toc(&self) -> bool { self.ed.blocks.iter().any(|b| b.kind == "toc") }
    /// 更新或插入目录。目录变长会推后正文，所以页码要再对一遍
    pub fn toc(&mut self, fs: &cpui::FontSystem, insert: bool) -> Result<(), String> {
        let at = insert.then(|| self.ed.head.path[0]);
        for i in 0..2 {
            self.relayout(fs);
            self.flush()?;
            let pages: Vec<String> = self.lay.block_page.iter().map(|p| self.lay.pages[*p].label.trim_matches(['-', ' ']).to_string()).collect();
            self.doc.editable()?.update_toc(&pages, at.filter(|_| i == 0))?;
            self.pull(i == 1)?;
        }
        self.relayout(fs);
        Ok(())
    }
    /// 给 AI 的选区：第几块到第几块，从 1 开始
    pub fn selection(&self) -> (String, String) {
        let (a, b) = self.ed.range();
        if self.ed.empty() { return (format!("cursor in {}", a.path[0] + 1), String::new()); }
        let (i, j) = (a.path[0] + 1, b.path[0] + 1);
        (if i == j { i.to_string() } else { format!("{i}-{j}") }, self.ed.text().chars().take(2000).collect())
    }
    pub fn page_now(&self) -> usize {
        let y = (self.scroll.1 + self.size.1 / 2.0) / self.zoom;
        (0..self.lay.pages.len()).rev().find(|i| self.lay.page_top(*i) <= y).unwrap_or(0) + 1
    }

    // ======== 工具栏 ========
    pub fn toolbar(&mut self, ui: &mut Ui<'_>) {
        let (p, r) = self.ed.current();
        let before = self.ed.rev;
        let stored = self.ed.stored.clone();
        if tool(ui, IconName::Undo, "撤销", false).disabled(!self.ed.can_undo()).clicked() { self.ed.undo(); }
        if tool(ui, IconName::Redo, "重做", false).disabled(!self.ed.can_redo()).clicked() { self.ed.redo(); }
        gap(ui);
        let attrs = self.ed.attrs.clone();
        let cur = self.ed.at(&self.ed.range().0).and_then(|n| n.str("style").map(str::to_string));
        let mut style = cur.or_else(|| attrs.styles.iter().find(|s| s.default && s.kind == "paragraph").map(|s| s.id.clone())).unwrap_or_default();
        let list: Vec<(String, String)> = attrs.styles.iter().filter(|s| s.kind == "paragraph" && (!s.hidden || s.id == style)).map(|s| (s.id.clone(), style_name(&s.name))).collect();
        if let Some(id) = kit::styles(ui, &attrs, &style, &list) { style = id; self.ed.set_style(&style); }
        if let Some((font, cjk)) = kit::families(ui, r.ea.as_deref().unwrap_or("宋体")) { self.ed.set_font(font, cjk); }
        let mut size = (r.size.unwrap_or(10.5) * 10.0) as i64;
        let mut sizes: Vec<(i64, String)> = SIZES.iter().map(|(n, v)| ((v * 10.0) as i64, n.to_string())).collect();
        if !sizes.iter().any(|s| s.0 == size) { sizes.insert(0, (size, format!("{}", size as f64 / 10.0))); }
        if ui.select(&mut size, &sizes).small().w(84).aria_label("字号").changed() { self.ed.set_value("size", json!(size as f64 / 10.0)); }
        for (icon, tip, k, on) in [(IconName::Bold, "加粗", "b", r.b), (IconName::Italic, "倾斜", "i", r.i), (IconName::Underline, "下划线", "u", r.u), (IconName::Strikethrough, "删除线", "s", r.s)] {
            if tool(ui, icon, tip, on == Some(true)).clicked() { self.ed.toggle(k); }
        }
        if let Some(c) = kit::colors(ui, IconName::Font, color(r.color.as_deref()), "文字颜色") { self.ed.set_value("color", if c.is_empty() { Value::Null } else { json!(c.to_lowercase()) }); }
        if let Some(c) = kit::colors(ui, IconName::Highlight, Some(color(r.hl.as_deref()).unwrap_or(LINE_2)), "突出显示") { self.ed.set_value("hl", if c.is_empty() { Value::Null } else { json!(c.to_lowercase()) }); }
        gap(ui);
        for (icon, tip, k) in [(IconName::AlignLeft, "左对齐", "left"), (IconName::AlignCenter, "居中", "center"), (IconName::AlignRight, "右对齐", "right"), (IconName::AlignJustify, "两端对齐", "justify")] {
            if tool(ui, icon, tip, p.align.as_deref().unwrap_or("left") == k).clicked() { self.ed.set_para(|_, st| json!({"align": (st.align.as_deref().unwrap_or("left") != k).then_some(k)})); }
        }
        for (icon, tip, k) in [(IconName::List, "项目符号", "bullet"), (IconName::ListOrdered, "编号", "decimal")] {
            if tool(ui, icon, tip, self.ed.in_list(k)).clicked() { self.ed.toggle_list(k); }
        }
        let mut open = false;
        let (t, _) = kit::pad(ui, Glyph::Spacing, "段落：行距、缩进、段前段后", false, true);
        open |= ui.popover(&t).w(292).children(|ui| self.para_panel(ui, &p)).is_some();
        gap(ui);
        let t = ui.button("插入").small().ghost().icon(IconName::Plus).tooltip("表格、图片、分页、目录").response();
        ui.popover(&t).w(244).children(|ui| {
            if let Some((r, c)) = kit::table_size(ui) { self.ed.insert_table(r, c); ui.close_popover(); }
            ui.menu_separator();
            if ui.menu_item("图片…").icon(IconName::Image).clicked() { ui.show_file_dialog("image", cpui::FileDialog::open_file().title("插入图片").filter("图片", &["png", "jpg", "jpeg"])); }
            if ui.menu_item("分页符").icon(IconName::Divider).clicked() { self.ed.page_break(); }
            if ui.menu_item(if self.has_toc() { "更新目录" } else { "目录" }).icon(IconName::TableOfContents).clicked() {
                let fs = ui.font_system().clone();
                let new = !self.has_toc();
                if let Err(e) = self.toc(&fs, new) { self.err = Some(e); }
            }
        });
        let t = ui.button("页面").small().ghost().icon(IconName::File).tooltip("纸张、方向、页边距").response();
        open |= ui.popover(&t).w(292).children(|ui| self.page_panel(ui)).is_some();
        if self.ed.table().is_some() {
            let t = ui.button("表格").small().variant(cpui::ButtonVariant::Secondary).icon(IconName::Table).tooltip("增删行列、边框").response();
            open |= ui.popover(&t).w(292).children(|ui| self.table_panel(ui)).is_some();
        }
        if ui.button("套用模板").small().outline().icon(IconName::Brush).tooltip("上传学校或单位的模板，把这篇文档改成它的格式").clicked() { self.want_template = true; }
        if tool(ui, IconName::Search, "查找和替换", self.find.is_some()).clicked() { self.toggle_find(); }
        // 面板开着时可以接着调，关上以后光标才回到正文
        if self.ed.rev != before || self.ed.stored != stored || self.panel && !open { self.grab_focus = !open; }
        self.panel = open;
    }
    fn para_panel(&mut self, ui: &mut Ui<'_>, p: &Para) {
        ui.column().w_fill().gap(10).children(|ui| {
            kit::caption(ui, "行距");
            ui.row().gap(6).children(|ui| for v in [1.0, 1.25, 1.5, 2.0] {
                let on = p.line_pt.is_none() && p.line.unwrap_or(1.0) == v;
                ui.key((v * 100.0) as i32, |ui| if kit::tile(ui, &format!("{v} 倍"), (60.0, 46.0), on, |g, r| kit::leading(g, r, v as f32)) { self.ed.set_para(|_, _| json!({"line": v, "linePt": null})); });
            });
            let on = p.first_ch.unwrap_or(0.0) > 0.0;
            let mut first = on;
            if ui.switch(&mut first, "首行缩进 2 个字").changed() { self.ed.set_para(|_, st| json!({"firstCh": if on { st.first_ch.map(|_| 0) } else { Some(2) }, "first": null})); }
            ui.row().w_fill().gap(8).items_center().children(|ui| {
                ui.text("整段缩进").w_fill();
                if tool(ui, IconName::Outdent, "减少缩进", false).clicked() { self.ed.indent(-1); }
                if tool(ui, IconName::Indent, "增加缩进", false).clicked() { self.ed.indent(1); }
            });
            for (name, key, now) in [("段前", "before", p.before), ("段后", "after", p.after)] {
                let mut v = now.unwrap_or(0.0);
                ui.row().w_fill().gap(8).items_center().children(|ui| {
                    ui.text(name).w_fill();
                    if ui.number_input(&mut v, 0.0..=200.0).step(3.0).decimals(1).small().w(118).aria_label(name).changed() { self.ed.set_para(|_, _| json!({key: v})); }
                    ui.text("磅").muted();
                });
            }
            if ui.button("清除格式").small().outline().icon(IconName::Eraser).w_fill().clicked() { self.ed.clear_format(); }
        });
    }
    fn page_panel(&mut self, ui: &mut Ui<'_>) {
        let g = self.ed.attrs.page.clone();
        let near = |a: f64, b: f64| (a - b).abs() < 2.0;
        let (wide, short, long) = (g.w > g.h, g.w.min(g.h), g.w.max(g.h));
        // 宽、高、上下边距、左右边距
        let mut set: Option<(f64, f64, Option<(f64, f64)>)> = None;
        ui.column().w_fill().gap(10).children(|ui| {
            kit::caption(ui, "页边距");
            ui.row().gap(8).children(|ui| for (t, v, h) in [("普通", 72.0, 90.0), ("窄", 36.0, 36.0), ("公文", 104.9, 79.4)] {
                let on = near(g.top, v) && near(g.left, h);
                if ui.key(t, |ui| kit::tile(ui, t, (81.0, 68.0), on, |p, r| kit::paper(p, r, (38.0, 54.0), (v as f32 / 842.0, h as f32 / 595.0)))) { set = Some((g.w, g.h, Some((v, h)))); }
            });
            kit::caption(ui, "方向");
            ui.row().gap(8).children(|ui| for (t, w) in [("纵向", false), ("横向", true)] {
                if ui.key(t, |ui| kit::tile(ui, t, (81.0, 60.0), wide == w, |p, r| kit::paper(p, r, if w { (46.0, 33.0) } else { (33.0, 46.0) }, (0.12, 0.14)))) && wide != w { set = Some((g.h, g.w, None)); }
            });
            kit::caption(ui, "纸张");
            ui.row().gap(6).children(|ui| for (t, w, h) in [("A4", 595.3, 841.9), ("A3", 841.9, 1190.6), ("16 开", 521.6, 737.0), ("信纸", 612.0, 792.0)] {
                let on = near(short, w) && near(long, h);
                let b = ui.button(t).small();
                if (if on { b.primary() } else { b.outline() }).clicked() && !on { set = Some(if wide { (h, w, None) } else { (w, h, None) }); }
            });
        });
        if let Some((w, h, m)) = set && let Err(e) = self.ed.set_page(|p| {
            (p.w, p.h) = (w, h);
            if let Some((v, h)) = m { (p.top, p.bottom, p.left, p.right) = (v, v, h, h); }
        }) { self.err = Some(e); }
    }
    fn table_panel(&mut self, ui: &mut Ui<'_>) {
        let mut op = None;
        ui.column().w_fill().gap(8).children(|ui| {
            kit::caption(ui, "加行加列");
            for row in [[("上方加行", "row-above", IconName::ArrowUp), ("下方加行", "row-below", IconName::ArrowDown)], [("左侧加列", "col-left", IconName::ArrowLeft), ("右侧加列", "col-right", IconName::ArrowRight)]] {
                ui.key(row[0].1, |ui| ui.row().gap(8).children(|ui| for (t, k, i) in row { if ui.button(t).small().outline().icon(i).w(126).clicked() { op = Some(k); } }));
            }
            kit::caption(ui, "边框");
            ui.row().gap(8).children(|ui| for (t, k, l) in [("所有框线", "all", [true; 6]), ("三线表", "three", [true, true, false, false, true, false]), ("无框线", "none", [false; 6])] {
                if ui.key(k, |ui| kit::tile(ui, t, (81.0, 48.0), false, |p, r| kit::border(p, r, l))) { op = Some(k); }
            });
            ui.separator();
            ui.row().gap(6).children(|ui| for (t, k) in [("居中", "center"), ("删行", "del-row"), ("删列", "del-col"), ("删表格", "del-table")] {
                let b = ui.button(t).small();
                if (if k == "center" { b.outline() } else { b.ghost() }).clicked() { op = Some(k); }
            });
        });
        if let Some(k) = op && let Err(e) = self.ed.table_op(k) { self.err = Some(e); }
    }
    /// 选中文字后浮在上方的小工具条
    fn bubble(&mut self, ui: &mut Ui<'_>, area: &Response) {
        if self.ed.empty() || self.drag.is_some() || !self.bubble { return; }
        let (a, b) = self.ed.range();
        let Some(i) = self.lay.leaf(&a.path) else { return };
        let (x, y, h) = self.lay.caret(i, a.off);
        let end = self.lay.leaf(&b.path).map_or(x, |j| { let c = self.lay.caret(j, b.off); if (c.1 - y).abs() < 2.0 { c.0 } else { x + 200.0 } });
        let z = self.zoom;
        let (left, top, h) = (self.left() + (x + end) / 2.0 * z - 150.0, y * z - self.scroll.1, h * z);
        // 起点滚出去了就不显示；上面放不下就放到下面
        if top < -4.0 || top > self.size.1 { return; }
        let top = if top > 54.0 { top - 50.0 } else { top + h + 12.0 };
        let left = left.clamp(8.0, (self.size.0 - 316.0).max(8.0));
        let r = self.ed.current().1;
        let b = area.rect();
        // 它会盖住旁边的字，所以鼠标走开就收起来
        if let Some((px, py)) = ui.pointer() {
            let (dx, dy) = ((b.x + left - px).max(px - b.x - left - 316.0).max(0.0), (b.y + top - py).max(py - b.y - top - 38.0).max(0.0));
            let far = dx.hypot(dy);
            self.near = self.near.min(far);
            if far > self.near + 60.0 { self.bubble = false; return; }
        }
        let mut done = false;
        card(ui.overlay_for(area, cpui::Place::At(b.x + left, b.y + top)), 12).children(|ui| ui.row().px(5).py(4).gap(1).items_center().children(|ui| {
            if ui.button("让 AI 改").small().ghost().icon(IconName::Sparkle).tooltip("说一句话，只改选中的这段").clicked() { self.want_ai = true; done = true; }
            gap(ui);
            for (icon, tip, k, on) in [(IconName::Bold, "加粗", "b", r.b), (IconName::Italic, "倾斜", "i", r.i), (IconName::Underline, "下划线", "u", r.u)] {
                if tool(ui, icon, tip, on == Some(true)).clicked() { self.ed.toggle(k); self.grab_focus = true; }
            }
            for (t, tip, d) in [("A−", "字小一点", -1.0), ("A+", "字大一点", 1.0)] {
                if word(ui, t, tip, false).clicked() { let s = r.size.unwrap_or(10.5); self.ed.set_value("size", json!((s + d * if s >= 20.0 { 2.0 } else { 1.0 }).clamp(5.0, 200.0))); self.grab_focus = true; }
            }
            if tool(ui, IconName::Highlight, "标黄", r.hl.is_some()).clicked() { self.ed.set_value("hl", if r.hl.is_some() { Value::Null } else { json!("#ffff00") }); self.grab_focus = true; }
            if tool(ui, IconName::Eraser, "清除格式", false).clicked() { self.ed.clear_format(); self.grab_focus = true; }
        }));
        if done { self.bubble = false; }
    }
    fn toggle_find(&mut self) {
        self.find = match self.find.take() {
            None => Some(Find { q: if self.ed.empty() { String::new() } else { self.ed.text().lines().next().unwrap_or("").into() }, focus: true, ..Default::default() }),
            Some(_) => { self.grab_focus = true; None }
        };
        self.rev += 1;
    }
    fn find_bar(&mut self, ui: &mut Ui<'_>) {
        let Some(mut f) = self.find.take() else { return };
        let mut keep = true;
        let mut go = None;
        ui.row().w_fill().min_w(0).px(12).py(7).gap(6).items_center().flex_wrap().bg(WHITE).children(|ui| {
            let q = ui.text_input(&mut f.q).small().w(150).placeholder("查找").aria_label("查找").response();
            if std::mem::take(&mut f.focus) { ui.focus(&q); }
            if q.changed() || f.rev != self.ed.rev { f.hits = self.ed.find(&f.q); f.rev = self.ed.rev; f.at = f.hits.iter().position(|h| h.0 >= self.ed.range().0).unwrap_or(0); if q.changed() && !f.hits.is_empty() { go = Some(f.at); } self.rev += 1; }
            let n = f.hits.len();
            ui.text(if f.q.is_empty() { String::new() } else if n == 0 { "没有找到".into() } else { format!("{}/{n}", f.at + 1) }).text_sm().muted().w(60);
            if (tool(ui, IconName::ArrowUp, "上一个", false).clicked()) && n > 0 { go = Some((f.at + n - 1) % n); }
            if (tool(ui, IconName::ArrowDown, "下一个", false).clicked() || q.submitted()) && n > 0 { go = Some((f.at + 1) % n); }
            gap(ui);
            ui.text_input(&mut f.to).small().w(150).placeholder("替换为").aria_label("替换为");
            if ui.button("替换").small().outline().disabled(n == 0).clicked() && let Some((a, b)) = f.hits.get(f.at).cloned() { self.ed.set(a); self.ed.select(b, true); self.ed.insert(&f.to); f.rev = 0; }
            if ui.button("全部替换").small().outline().disabled(n == 0).clicked() { let n = self.ed.replace_all(&f.q, &f.to); ui.toast(format_args!("替换了 {n} 处")); f.rev = 0; }
            ui.spacer();
            if tool(ui, IconName::Close, "关闭查找", false).clicked() || (q.focused() && ui.key_pressed(Key::Escape)) { keep = false; }
        });
        ui.separator();
        if let Some((i, (a, b))) = go.and_then(|i| Some((i, f.hits.get(i).cloned()?))) {
            f.at = i;
            self.ed.set(a);
            self.ed.select(b, true);
            self.show_caret(true);
        }
        if keep { self.find = Some(f); } else { self.grab_focus = true; }
    }

    #[cfg(test)]
    pub fn caret_at(&self) -> (f32, f32) { let (x, y, h) = self.caret().unwrap(); (self.origin.0 + x, self.origin.1 + y + h / 2.0) }
    pub fn set_zoom(&mut self, z: f32) {
        let z = (z.clamp(0.5, 3.0) * 100.0).round() / 100.0;
        self.scroll.1 *= z / self.zoom;
        self.zoom = z;
        let max = self.max_scroll();
        self.scroll = (max.0 / 2.0, self.scroll.1.clamp(0.0, max.1));
        self.show_caret_x();
        self.rev += 1;
    }
    /// 底部状态栏：页数、字数、缩放
    pub fn status(&self) -> String { format!("第 {} / {} 页　{} 字", self.page_now(), self.lay.pages.len(), self.words.1) }
    pub fn zoomer(&mut self, ui: &mut Ui<'_>) {
        if tool(ui, IconName::Minus, "缩小", false).clicked() { self.set_zoom(self.zoom - 0.1); }
        let b = word(ui, &format!("{:.0}%", self.zoom * 100.0), "缩放：按住 Ctrl 滚动滚轮也可以", false).response();
        ui.dropdown_menu(&b).children(|ui| {
            for z in [0.5, 0.75, 1.0, 1.25, 1.5, 2.0] { if ui.menu_item(format_args!("{:.0}%", z * 100.0)).clicked() { self.set_zoom(z); } }
            ui.menu_separator();
            if ui.menu_item("适合宽度").clicked() { self.set_zoom((self.size.0 - 60.0) / self.lay.w.max(1.0)); }
        });
        if tool(ui, IconName::Plus, "放大", false).clicked() { self.set_zoom(self.zoom + 0.1); }
    }
    /// 首页缩略图：只画第一页。返回纸的宽
    pub fn pose(&mut self, fs: &cpui::FontSystem) -> f32 { self.focused = false; self.relayout(fs); self.lay.w }
    pub fn mini(&self, f: &mut Frame<'_>) { self.paint(f, Rect::new(-self.left(), -self.lay.page_top(0), self.lay.w + 200.0, self.lay.ph)); }

    // ======== 正文 ========
    pub fn ui(&mut self, ui: &mut Ui<'_>) {
        let fs = ui.font_system().clone();
        if let Some(p) = ui.file_dialog_result("image").and_then(|p| p.first().cloned()) {
            let r = std::fs::read(&p).map_err(|e| format!("读取图片失败：{e}")).and_then(|b| self.insert_image(&b));
            if let Err(e) = r { self.err = Some(e); }
        }
        if ui.shortcut_pressed(Shortcut::command('f')) { self.toggle_find(); }
        self.find_bar(ui);
        self.relayout(&fs);
        let blink = (self.blink.elapsed().as_millis() / BLINK.as_millis()) as u64;
        let mut area = ui.custom_area(TAG, Sizing::FILL, Sizing::FILL).ime().track_pointer().aria_label("正文")
            .keys(&[Key::Tab, Key::Escape, Key::PageUp, Key::PageDown]).revision(self.rev * 2 + blink % 2).response();
        if std::mem::take(&mut self.grab_focus) { ui.focus(&area); }
        let r = area.rect();
        self.origin = (r.x, r.y);
        if r.w > 1.0 && self.size != (r.w, r.h) { self.size = (r.w, r.h); self.rev += 1; ui.request_repaint(); }
        if self.focused != area.focused() { self.focused = area.focused(); self.rev += 1; }
        if area.focused() && self.ed.empty() { ui.request_repaint_after(BLINK); }
        let before = (self.ed.anchor.clone(), self.ed.head.clone(), self.ed.rev);
        self.mouse(ui, &area);
        if before.0 != self.ed.anchor || before.1 != self.ed.head { (self.bubble, self.near) = (true, f32::MAX); }
        let picked = (self.ed.anchor.clone(), self.ed.head.clone());
        self.keys(ui, &area);
        if picked != (self.ed.anchor.clone(), self.ed.head.clone()) { self.bubble = false; }
        self.relayout(&fs);
        if before != (self.ed.anchor.clone(), self.ed.head.clone(), self.ed.rev) {
            self.rev += 1;
            self.blink = Instant::now();
            if self.drag.is_none() { self.show_caret(false); }
        }
        if area.focused() && let Some((x, y, h)) = self.caret() { ui.set_ime_caret(&area, Rect::new(x, y, 2.0, h)); }
        ui.context_menu(&area).children(|ui| {
            let empty = self.ed.empty();
            if ui.menu_item("让 AI 改这里…").icon(IconName::Sparkle).clicked() { self.want_ai = true; }
            ui.menu_separator();
            if ui.menu_item("剪切").icon(IconName::Scissors).disabled(empty).clicked() { self.copy(ui, true); }
            if ui.menu_item("复制").icon(IconName::Copy).disabled(empty).clicked() { self.copy(ui, false); }
            if ui.menu_item("粘贴").icon(IconName::Clipboard).clicked() && let Some(t) = ui.clipboard_text() { self.paste(&t); }
            if ui.menu_item("只粘贴文字").clicked() && let Some(t) = ui.clipboard_text() { self.ed.paste_text(&t); }
            if self.ed.table().is_some() {
                ui.menu_separator();
                for (t, k) in [("在下方插入行", "row-below"), ("在右侧插入列", "col-right"), ("删除行", "del-row"), ("删除列", "del-col")] { if ui.menu_item(t).clicked() && let Err(e) = self.ed.table_op(k) { self.err = Some(e); } }
            }
        });
        self.bubble(ui, &area);
        if let Some(u) = self.link.take() { open_url(&u); }
        area.mark_changed();
        if self.words.0 != self.ed.rev { self.words = (self.ed.rev, self.ed.words()); }
    }
    /// 剪贴板或拖进来的图片
    pub fn insert_image(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.flush()?;
        let src = self.doc.editable()?.add_image(bytes)?;
        let (w, h) = decode(bytes).map_or((200, 150), |b| b.size());
        let g = &self.ed.attrs.page;
        let (w, h) = (w as f64 * 0.75, h as f64 * 0.75);
        let k = ((g.w - g.left - g.right - g.gutter) / w).min((g.h - g.top - g.bottom) * 0.8 / h).min(1.0);
        self.ed.insert_atom(Node::new("image", json!({"src": src, "w": (w * k).round(), "h": (h * k).round()}), vec![]));
        Ok(())
    }
    fn copy(&mut self, ui: &mut Ui<'_>, cut: bool) {
        if self.ed.empty() { return; }
        let (t, n) = self.ed.copy();
        ui.copy_text(&t);
        self.clip = Some((t, n));
        if cut { self.ed.cut(); }
    }
    fn paste(&mut self, t: &str) {
        match &self.clip { Some((c, n)) if c == t => self.ed.paste_nodes(&n.clone()), _ => self.ed.paste_text(t) }
    }

    fn left(&self) -> f32 { ((self.size.0 - 12.0 - self.lay.w * self.zoom) / 2.0).max(16.0) - self.scroll.0 }
    /// 光标在控件里的位置
    fn caret(&self) -> Option<(f32, f32, f32)> {
        let (x, y, h) = self.lay.caret(self.lay.leaf(&self.ed.head.path)?, self.ed.head.off);
        let z = self.zoom;
        Some((x * z + self.left(), y * z - self.scroll.1, h * z))
    }
    fn max_scroll(&self) -> (f32, f32) { ((self.lay.w * self.zoom + 32.0 - self.size.0 + 12.0).max(0.0), (self.lay.height() * self.zoom - self.size.1).max(0.0)) }
    /// 页面比窗口宽时，横向也要能看到光标
    fn show_caret_x(&mut self) {
        let (Some((x, ..)), w, max) = (self.caret(), self.size.0, self.max_scroll().0) else { return };
        let to = if x < 24.0 { x - 60.0 } else if x > w - 40.0 { x - w + 80.0 } else { return };
        self.scroll.0 = (self.scroll.0 + to).clamp(0.0, max);
    }
    pub fn show_caret(&mut self, center: bool) {
        self.show_caret_x();
        let Some((_, y, h)) = self.caret() else { return };
        let (top, bottom) = (30.0, self.size.1 - 40.0);
        if center && (y < top || y + h > bottom) { self.scroll.1 += y - self.size.1 / 3.0; }
        else if y < top { self.scroll.1 += y - top; }
        else if y + h > bottom { self.scroll.1 += y + h - bottom; }
        self.scroll.1 = self.scroll.1.clamp(0.0, self.max_scroll().1);
        self.rev += 1;
    }
    fn hit(&self, x: f32, y: f32) -> Option<Pos> {
        let (l, off) = self.lay.hit((x - self.left()) / self.zoom, (y + self.scroll.1) / self.zoom)?;
        Some(Pos { path: self.lay.leaves[l].path.clone(), off })
    }

    fn mouse(&mut self, ui: &mut Ui<'_>, area: &Response) {
        let r = area.rect();
        let Some((px, py)) = ui.pointer() else { return };
        let (x, y) = (px - r.x, py - r.y);
        let i = ui.input();
        let (shift, down, cmd, sx, sy) = (i.shift, i.down, i.command, i.scroll_x, i.scroll);
        let max = self.max_scroll();
        if area.hovered() && cmd && sy != 0.0 { self.set_zoom(self.zoom * if sy > 0.0 { 1.1 } else { 1.0 / 1.1 }); }
        else if area.hovered() && (sx != 0.0 || sy != 0.0) {
            self.scroll = ((self.scroll.0 - sx).clamp(0.0, max.0), (self.scroll.1 - sy).clamp(0.0, max.1));
            self.rev += 1;
        }
        let bar = x > r.w - 14.0;
        if area.hovered() || self.drag.is_some() { ui.set_cursor(if bar || matches!(self.drag, Some(Drag::Bar(..))) { CursorIcon::Default } else { CursorIcon::Text }); }
        if ui.input().pressed && area.hovered() {
            let near = self.click.0.elapsed() < Duration::from_millis(450) && (self.click.1.0 - x).abs() < 4.0 && (self.click.1.1 - y).abs() < 4.0;
            self.click = (Instant::now(), (x, y), if near { self.click.2 + 1 } else { 1 });
            self.goal = None;
            if bar {
                let (t, len) = self.thumb();
                if !(t..t + len).contains(&y) { self.scroll.1 = (y / r.h * max.1).clamp(0.0, max.1); }
                self.drag = Some(Drag::Bar(y, self.scroll.1));
                self.rev += 1;
            } else if let Some(p) = self.hit(x, y) {
                let us = self.ed.at(&p).map(units).unwrap_or_default();
                if cmd && let Some(u) = us.get(p.off.min(us.len().saturating_sub(1))) && let Some(m) = u.marks.iter().find(|m| m.kind == "link") {
                    self.link = m.attrs.get("href").and_then(Value::as_str).filter(|h| h.starts_with("http")).map(str::to_string);
                }
                match self.click.2 {
                    2 => { let (a, b) = word_at(&us, p.off); self.ed.set(Pos { off: a, ..p.clone() }); self.ed.select(Pos { off: b, ..p }, true); self.drag = Some(Drag::Words(a, b)); }
                    n if n >= 3 => { self.ed.set(Pos { off: 0, ..p.clone() }); self.ed.select(Pos { off: us.len(), ..p }, true); self.drag = Some(Drag::Words(0, us.len())); }
                    _ => { self.ed.select(p, shift); self.drag = Some(Drag::Text); }
                }
            }
        } else if let Some(d) = self.drag.filter(|_| down) {
            ui.grab(area);
            match d {
                Drag::Bar(y0, s0) => { let (_, len) = self.thumb(); self.scroll.1 = (s0 + (y - y0) * max.1 / (r.h - len).max(1.0)).clamp(0.0, max.1); self.rev += 1; }
                Drag::Text => {
                    // 拖到边缘外时跟着滚动
                    let d = if y < 0.0 { y } else if y > r.h { y - r.h } else { 0.0 };
                    if d != 0.0 { self.scroll.1 = (self.scroll.1 + d.clamp(-40.0, 40.0)).clamp(0.0, max.1); self.rev += 1; ui.request_repaint_after(Duration::from_millis(16)); }
                    if let Some(p) = self.hit(x, y) && p != self.ed.head { self.ed.select(p, true); }
                }
                Drag::Words(..) => {}
            }
        } else { self.drag = None; }
        if ui.input().secondary && area.hovered() && let Some(p) = self.hit(x, y) {
            let (a, b) = self.ed.range();
            if p < a || p > b || a == b { self.ed.set(p); }
        }
    }

    fn keys(&mut self, ui: &mut Ui<'_>, area: &Response) {
        let Some(ime) = ui.ime_on(area) else { if !self.preedit.is_empty() { self.preedit.clear(); self.rev += 1; } return };
        let (text, pre, pasted) = (ime.text().to_string(), ime.preedit().to_string(), ime.pasted());
        if pre != self.preedit {
            if self.preedit.is_empty() && !self.ed.empty() { self.ed.cut(); }
            self.preedit = pre;
            self.rev += 1;
            self.blink = Instant::now();
        }
        if !text.is_empty() {
            self.goal = None;
            if pasted { self.paste(&text); } else { self.ed.insert(&text); }
        }
        let (shift, cmd) = (ui.input().shift, ui.input().command);
        macro_rules! hit { ($k:expr) => { ui.key_pressed_on(area, $k) } }
        if hit!(Key::Undo) { self.ed.undo(); }
        if hit!(Key::Redo) { self.ed.redo(); }
        if hit!(Key::Backspace) { self.goal = None; self.ed.delete(true); }
        if hit!(Key::Delete) { self.goal = None; self.ed.delete(false); }
        if hit!(Key::Enter) { self.goal = None; if shift { self.ed.line_break(); } else if cmd { self.ed.page_break(); } else { self.ed.enter(); } }
        let tab = hit!(Key::Tab);
        // 不取走的话，焦点会跳到下一个控件
        if tab { ui.take_key(Key::Tab); }
        if tab && !self.ed.next_cell(shift) {
            let at = self.ed.head.off == 0;
            if at || self.ed.current().0.num.is_some_and(|n| n != 0) { self.ed.indent(if shift { -1 } else { 1 }); } else if !shift { self.ed.insert("\t"); }
        }
        if hit!(Key::SelectAll) {
            let l = self.ed.leaves();
            if let (Some(a), Some(b)) = (l.first(), l.last()) { let off = self.ed.len(b); self.ed.set(Pos { path: a.clone(), off: 0 }); self.ed.select(Pos { path: b.clone(), off }, true); }
        }
        for (k, d) in [(Key::Left, -1), (Key::Right, 1), (Key::WordLeft, -2), (Key::WordRight, 2)] { if hit!(k) { self.goal = None; self.sideways(d, shift); } }
        let page = self.size.1 - 80.0;
        for (k, d) in [(Key::Up, 0.0), (Key::Down, 1.0), (Key::PageUp, -page), (Key::PageDown, page)] { if hit!(k) { self.vertical(d, shift); } }
        for (k, end) in [(Key::Home, false), (Key::End, true)] { if hit!(k) { self.goal = None; self.edge(end, cmd, shift); } }
        for (c, k) in [('b', "b"), ('i', "i"), ('u', "u")] { if ui.shortcut_pressed(Shortcut::command(c)) { self.ed.toggle(k); self.rev += 1; } }
        for (c, k) in [('l', "left"), ('e', "center"), ('r', "right"), ('j', "justify")] { if ui.shortcut_pressed(Shortcut::command(c)) { self.ed.set_para(|_, _| json!({"align": k})); } }
        let cut = ui.key_pressed_on(area, Key::Cut);
        if cut || ui.key_pressed_on(area, Key::Copy) { self.copy(ui, cut); }
        if ui.shortcut_pressed(Shortcut::command('v')) && ui.clipboard_text().is_none() && let Some(b) = ui.clipboard_image().map(|i| i.into_png()) && let Err(e) = self.insert_image(&b) { self.err = Some(e); }
    }
    fn sideways(&mut self, d: i32, extend: bool) {
        let (a, b) = self.ed.range();
        if !extend && a != b { return self.ed.set(if d < 0 { a } else { b }); }
        let mut p = self.ed.head.clone();
        let len = self.ed.len(&p.path);
        let leaves = self.ed.leaves();
        let i = leaves.binary_search(&p.path).unwrap_or(0);
        if d < 0 && p.off == 0 { if i > 0 { p = Pos { off: self.ed.len(&leaves[i - 1]), path: leaves[i - 1].clone() }; } }
        else if d > 0 && p.off >= len { if i + 1 < leaves.len() { p = Pos { path: leaves[i + 1].clone(), off: 0 }; } }
        else if d.abs() == 1 { p.off = (p.off as i32 + d) as usize; }
        else {
            let us = self.ed.at(&p).map(units).unwrap_or_default();
            p.off = if d < 0 { word_at(&us, p.off - 1).0 } else { word_at(&us, p.off).1 };
        }
        self.ed.select(p, extend);
    }
    /// d：0 上一行，1 下一行，其他是滚动的距离
    fn vertical(&mut self, d: f32, extend: bool) {
        let Some(li) = self.lay.leaf(&self.ed.head.path) else { return };
        let (x, y, h) = self.lay.caret(li, self.ed.head.off);
        let gx = *self.goal.get_or_insert(x);
        let to = if d == 0.0 || d == 1.0 {
            // 找最近的上一行或下一行：先看竖直距离，再看横向
            let mut best: Option<(f32, f32, usize, usize)> = None;
            for (i, l) in self.lay.leaves.iter().enumerate() {
                for (k, line) in l.pb.lines.iter().enumerate() {
                    let dy = if d == 0.0 { y - (l.ys[k] + line.h) } else { l.ys[k] - (y + h) };
                    if dy < -2.0 { continue; }
                    let (a, b) = (l.x + line.xs[0], l.x + line.xs[line.xs.len() - 1]);
                    let dx = (a - gx).max(gx - b).max(0.0);
                    let better = best.is_none_or(|b| dy < b.0 - 4.0 || dy < b.0 + 4.0 && dx < b.1);
                    if better { best = Some((dy, dx, i, k)); }
                }
            }
            best.map(|(_, _, i, k)| { let l = &self.lay.leaves[i]; Pos { path: l.path.clone(), off: crate::layout::at_x(&l.pb.lines[k], gx - l.x) } })
        } else {
            self.scroll.1 = (self.scroll.1 + d).clamp(0.0, self.max_scroll().1);
            self.lay.hit(gx, y + h / 2.0 + d / self.zoom).map(|(l, off)| Pos { path: self.lay.leaves[l].path.clone(), off })
        };
        if let Some(p) = to { self.ed.select(p, extend); }
    }
    fn edge(&mut self, end: bool, all: bool, extend: bool) {
        let p = if all {
            let l = self.ed.leaves();
            let Some(p) = (if end { l.last() } else { l.first() }) else { return };
            Pos { off: if end { self.ed.len(p) } else { 0 }, path: p.clone() }
        } else {
            let Some(li) = self.lay.leaf(&self.ed.head.path) else { return };
            let pb = &self.lay.leaves[li].pb;
            let i = crate::layout::line_of(pb, self.ed.head.off);
            let l = &pb.lines[i];
            // 折行处行尾和下一行行首是同一个位置，停在最后一个字前面
            let off = if !end { l.start } else if i + 1 < pb.lines.len() { l.end - 1 } else { l.end };
            Pos { off, path: self.ed.head.path.clone() }
        };
        self.ed.select(p, extend);
    }
    fn thumb(&self) -> (f32, f32) {
        let (h, max) = (self.size.1, self.max_scroll().1);
        let len = (h * h / (h + max)).max(36.0);
        (self.scroll.1 / max.max(1.0) * (h - len), len)
    }

    // ======== 绘制 ========
    pub fn paint(&self, f: &mut Frame<'_>, area: Rect) {
        f.within(area, |f| {
            f.rect(area, DESK_WORD);
            let (ox, oy) = (area.x + self.left(), area.y - self.scroll.1);
            let z = self.zoom;
            let (a, b) = self.ed.range();
            let hits: &[(Pos, Pos)] = self.find.as_ref().map_or(&[], |f| &f.hits);
            for (i, p) in self.lay.pages.iter().enumerate() {
                let top = oy + self.lay.page_top(i) * z;
                if top > area.y + area.h || top + self.lay.ph * z < area.y { continue; }
                let paper = Rect::new(ox, top, self.lay.w * z, self.lay.ph * z);
                for (d, a) in [(5.0, 0.03), (3.0, 0.04), (1.0, 0.07)] { f.rounded(Rect::new(paper.x - d, paper.y - d + 2.0, paper.w + d * 2.0, paper.h + d * 2.0), 3.0 + d, Color::hex(0x13235e).alpha(a)); }
                f.rounded(paper, 2.0, WHITE);
                self.header(f, paper, &p.head, true);
                self.header(f, paper, &p.foot, false);
                for it in &p.items { self.item(f, it, (ox, oy), area, (&a, &b), hits); }
            }
            if self.focused && self.ed.empty() && let Some((x, y, h)) = self.caret() {
                let size = self.lay.leaf(&self.ed.head.path).map_or(14.0, |l| { let p = &self.lay.leaves[l].pb; p.lines[crate::layout::line_of(p, self.ed.head.off)].size }) * z;
                let (x, y, h) = (area.x + x, area.y + y + (h - size * 1.25) / 2.0, size * 1.25);
                if self.words.1 == 0 && self.preedit.is_empty() && self.ed.blocks.len() == 1 && self.ed.blocks[0].kind == "para" && self.ed.blocks[0].content.is_empty() {
                    f.text(Font::new(fonts::kind(SONG), size), (x + 4.0, y + h * 0.5 + size * 0.36), "在这里写，或在下面告诉 AI 你想写什么", Color::hex(0xa1a1aa), area);
                }
                if !self.preedit.is_empty() {
                    let font = Font::new(fonts::kind(SONG), size);
                    let w = f.measure(font, &self.preedit);
                    f.rect(Rect::new(x, y - 1.0, w + 2.0, h + 3.0), WHITE);
                    f.text(font, (x + 1.0, y + h * 0.5 + size * 0.36), &self.preedit, TEXT, area);
                    f.rect(Rect::new(x, y + h, w + 2.0, 1.5), BLUE);
                    f.rect(Rect::new(x + w + 2.0, y, 1.5, h), TEXT);
                } else if self.blink.elapsed().as_millis() / BLINK.as_millis() % 2 == 0 { f.rect(Rect::new(x - 0.5, y, 1.5, h), TEXT); }
            }
            let (t, len) = self.thumb();
            if self.max_scroll().1 > 0.0 { f.rounded(Rect::new(area.x + area.w - 9.0, area.y + t + 2.0, 6.0, len - 4.0), 3.0, TEXT.alpha(if matches!(self.drag, Some(Drag::Bar(..))) { 0.5 } else { 0.25 })); }
        });
    }
    fn header(&self, f: &mut Frame<'_>, p: Rect, t: &str, top: bool) {
        if t.is_empty() { return; }
        let (g, z) = (&self.ed.attrs.page, self.zoom);
        let (cjk, latin) = (Font::new(fonts::kind(SONG), 12.0 * z), Font::new(fonts::kind(fonts::index("Times New Roman", false)), 12.0 * z));
        let parts = split(t);
        let font = |c: bool| if c { cjk } else { latin };
        let w: f32 = parts.iter().map(|(c, s)| f.measure(font(*c), s)).sum();
        let mut x = p.x + (p.w - w) / 2.0;
        let y = if top { p.y + ((g.top as f32 * PX / 2.0 - 8.0).max(10.0) + 13.0) * z } else { p.y + p.h - ((g.bottom as f32 * PX / 2.0 - 8.0).max(10.0) + 5.0) * z };
        for (c, s) in parts { f.text(font(c), (x, y), s, Color::hex(0x333333), p); x += f.measure(font(c), s); }
    }
    fn item(&self, f: &mut Frame<'_>, it: &Item, (ox, oy): (f32, f32), area: Rect, (a, b): (&Pos, &Pos), hits: &[(Pos, Pos)]) {
        let z = self.zoom;
        let seen = |y: f32, h: f32| oy + y * z < area.y + area.h && oy + (y + h) * z > area.y;
        let at = |x: f32, y: f32, w: f32, h: f32| Rect::new(ox + x * z, oy + y * z, w * z, h * z);
        match it {
            Item::Line { leaf, line } => {
                let l = &self.lay.leaves[*leaf];
                let (n, x, y) = (&l.pb.lines[*line], ox + l.x * z, oy + l.ys[*line] * z);
                if !seen(l.ys[*line], n.h) { return; }
                let last = line + 1 == l.pb.lines.len();
                let mut mark = |a: &Pos, b: &Pos, c: Color| {
                    if l.path < a.path || l.path > b.path { return; }
                    let (from, to) = (if l.path == a.path { a.off } else { 0 }, if l.path == b.path { b.off } else { usize::MAX });
                    let (s, e) = (from.max(n.start), to.min(n.end));
                    let more = to == usize::MAX && last && from <= n.end;
                    if s > e || s == e && !more { return; }
                    let (xs, xe) = (n.xs[s - n.start], n.xs[e - n.start]);
                    f.rect(Rect::new(x + xs * z, y, (xe - xs + if more { 6.0 } else { 0.0 }) * z, n.h * z), c);
                };
                for (p, q) in hits { mark(p, q, Color::hex(0xffe08a)); }
                if a != b { mark(a, b, BLUE.alpha(0.22)); }
                self.line(f, n, x, y, area);
            }
            Item::Raw { pb, line, x, y } => if seen(*y, pb.lines[*line].h) { self.line(f, &pb.lines[*line], ox + x * z, oy + y * z, area); },
            Item::Fill { x, y, w, h, color } => f.rect(at(*x, *y, *w, *h), *color),
            Item::Edge { x, y, w, h, black } => f.rect(at(*x, *y, *w, *h), if *black { Color::hex(0) } else { Color::hex(0xe4e4e7) }),
            Item::Image { x, y, w, h, src } => if seen(*y, *h) { self.image(f, src, at(*x, *y, *w, *h), area); },
            Item::Toc { x, y, w, row } => {
                if !seen(*y, row.h) { return; }
                let (x, y, w, rh) = (ox + x * z, oy + y * z, w * z, row.h * z);
                let px = PX * z;
                let put = |f: &mut Frame<'_>, t: &str, size: f32, x: f32, bold: bool| -> f32 {
                    let mut dx = 0.0;
                    for (c, s) in split(t) {
                        let font = Font::new(fonts::kind(if c { SONG } else { fonts::index("Times New Roman", false) }), size);
                        let font = if bold { font.weight(FontWeight::BOLD) } else { font };
                        f.text(font, (x + dx, y + rh / 2.0 + size * 0.36), s, Color::hex(0), area);
                        dx += f.measure(font, s);
                    }
                    dx
                };
                match &row.page {
                    None => { let n = row.text.chars().count() as f32 * 16.0 * px; put(f, &row.text, 16.0 * px, x + (w - n) / 2.0, true); }
                    Some(p) => {
                        let tw = put(f, &row.text, 12.0 * px, x + row.x * z, false);
                        let pw = f.measure(Font::new(fonts::kind(fonts::index("Times New Roman", false)), 12.0 * px), p);
                        put(f, p, 12.0 * px, x + w - pw, false);
                        let mut d = x + row.x * z + tw + 6.0;
                        while d < x + w - pw - 6.0 { f.rect(Rect::new(d, y + rh / 2.0 + 4.0, 1.4, 1.4), Color::hex(0x555555)); d += 4.5; }
                    }
                }
            }
        }
    }
    fn line(&self, f: &mut Frame<'_>, l: &Line, x: f32, y: f32, clip: Rect) {
        let z = self.zoom;
        for s in &l.segs {
            let (x, y) = (x + s.x * z, y + l.base * z);
            match &s.g {
                Glyphs::Text { font, text, color, hl, u, s: strike, dy } => {
                    let mut font = *font;
                    font.size *= z;
                    font.letter_spacing *= z;
                    let w = s.w * z + 0.5;
                    if let Some(c) = hl { f.rect(Rect::new(x, y - font.size, w, font.size * 1.25), *c); }
                    if !text.is_empty() && text != " " { f.text(font, (x, y + dy * z), text, *color, clip); }
                    if *u { f.rect(Rect::new(x, y + font.size * 0.14, w, (font.size / 16.0).max(1.0)), *color); }
                    if *strike { f.rect(Rect::new(x, y - font.size * 0.3, w, 1.0), *color); }
                }
                Glyphs::Image { src, w, h } => self.image(f, src, Rect::new(x, y - h * z, w * z, h * z), clip),
            }
        }
    }
    fn image(&self, f: &mut Frame<'_>, src: &str, r: Rect, clip: Rect) {
        let mut all = self.bitmaps.borrow_mut();
        let b = all.entry(src.into()).or_insert_with(|| self.doc.book().image(src).and_then(|(_, b)| decode(&b)));
        let Some(b) = b else {
            f.rect(r, BG);
            f.text(Font::ui(12.0), (r.x + 8.0, r.y + r.h / 2.0 + 4.0), "图片格式不支持显示，保存时原样保留", MUTED, r.intersect(clip));
            return;
        };
        let (w, h) = (((r.w * f.scale()).round() as u32).max(1), ((r.h * f.scale()).round() as u32).max(1));
        let px = self.scaled.borrow_mut().entry((src.into(), w, h)).or_insert_with(|| Rc::new(shrink(b, w, h))).clone();
        f.pixels_scaled(r, px.0, px.1, &px.2, clip);
    }
    /// 某段文字开头在窗口里的位置
    #[cfg(test)]
    pub fn spot(&self, path: &[usize], off: usize) -> (f32, f32) {
        let (x, y, h) = self.lay.caret(self.lay.leaf(path).unwrap(), off);
        (self.origin.0 + x + self.left(), self.origin.1 + y - self.scroll.1 + h / 2.0)
    }
    #[cfg(test)]
    pub fn scroll_to(&mut self, page: usize) { self.scroll.1 = self.lay.page_top(page) - 10.0; self.rev += 1; }
}

const SIZES: [(&str, f64); 16] = [("初号", 42.0), ("小初", 36.0), ("一号", 26.0), ("小一", 24.0), ("二号", 22.0), ("小二", 18.0), ("三号", 16.0), ("小三", 15.0), ("四号", 14.0), ("小四", 12.0), ("五号", 10.5), ("小五", 9.0), ("六号", 7.5), ("11", 11.0), ("20", 20.0), ("28", 28.0)];

fn style_name(n: &str) -> String {
    let l = n.to_lowercase();
    match l.as_str() {
        "normal" => "正文".into(),
        "title" => "标题".into(),
        "subtitle" => "副标题".into(),
        _ => l.strip_prefix("heading ").map_or_else(|| n.to_string(), |k| format!("标题 {k}")),
    }
}
/// 把文字分成中文和西文两类连续的片段
fn split(t: &str) -> Vec<(bool, &str)> {
    let (mut out, mut from, mut was): (Vec<(bool, &str)>, usize, Option<bool>) = (vec![], 0, None);
    for (i, c) in t.char_indices() {
        let k = crate::layout::is_cjk(c);
        if was.is_some_and(|w| w != k) { out.push((!k, &t[from..i])); from = i; }
        was = Some(k);
    }
    if let Some(k) = was { out.push((k, &t[from..])); }
    out
}
fn word_at(us: &[crate::layout::Unit], off: usize) -> (usize, usize) {
    use crate::layout::Ut;
    let class = |i: usize| match us[i].t {
        Ut::Ch(c) if c.is_whitespace() => 0,
        Ut::Ch(c) if crate::layout::is_cjk(c) && c.is_alphanumeric() => 1,
        Ut::Ch(c) if c.is_alphanumeric() => 2,
        _ => 3 + i,
    };
    if us.is_empty() { return (0, 0); }
    let i = off.min(us.len() - 1);
    let k = class(i);
    let (mut a, mut b) = (i, i + 1);
    // 中文没有分词，双击选两边最多到标点为止的一小段
    let max = if k == 1 { 2 } else { usize::MAX };
    while b < us.len() && class(b) == k && b - a < max { b += 1; }
    if k != 1 { while a > 0 && class(a - 1) == k { a -= 1; } }
    (a, b)
}
/// 缩小图片：每个目标像素取它覆盖的所有源像素的平均。放大交给绘制时处理
fn shrink(b: &Bitmap, w: u32, h: u32) -> (u32, u32, Vec<u8>) {
    let (sw, sh) = b.size();
    let src = b.rgba();
    let (w, h) = (w.min(sw), h.min(sh));
    if (w, h) == (sw, sh) { return (sw, sh, src.to_vec()); }
    let mut out = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        let (y0, y1) = ((y as u64 * sh as u64 / h as u64) as u32, (((y + 1) as u64 * sh as u64).div_ceil(h as u64) as u32).min(sh));
        for x in 0..w {
            let (x0, x1) = ((x as u64 * sw as u64 / w as u64) as u32, (((x + 1) as u64 * sw as u64).div_ceil(w as u64) as u32).min(sw));
            let mut s = [0u32; 4];
            for yy in y0..y1 { for xx in x0..x1 { let i = ((yy * sw + xx) * 4) as usize; for k in 0..4 { s[k] += src[i + k] as u32; } } }
            let n = (y1 - y0) * (x1 - x0);
            out.extend(s.map(|v| (v / n) as u8));
        }
    }
    (w, h, out)
}

fn decode(b: &[u8]) -> Option<Bitmap> {
    if b.starts_with(b"\x89PNG") { Bitmap::from_png(b).ok() } else if b.starts_with(b"RIFF") { Bitmap::from_webp(b).ok() } else { Bitmap::from_jpeg(b).ok() }
}
/// 用系统浏览器打开网址；只会传入 http 开头的
fn open_url(u: &str) {
    let (cmd, args): (&str, &[&str]) = if cfg!(windows) { ("rundll32", &["url.dll,FileProtocolHandler"]) } else if cfg!(target_os = "macos") { ("open", &[]) } else { ("xdg-open", &[]) };
    if let Ok(mut c) = std::process::Command::new(cmd).args(args).arg(u).spawn() { std::thread::spawn(move || c.wait()); }
}
