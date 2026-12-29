//! 表格界面：网格、单元格编辑、公式栏、工具栏、工作表标签。
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use cpui::{Color, CursorIcon, Font, FontWeight, Frame, IconName, Key, Rect, Response, Shortcut, Sizing, Ui};
use rust_wps::ops::Op;
use rust_wps::range::{Rect as Cells, cell_name, col_name, parse_range, rect_name};
use rust_wps::store::Doc;
use rust_wps::workbook::Book;
use serde_json::{Value, json};

use crate::kit::{self, Glyph};
use crate::look::*;
use crate::textedit::TextEdit;

pub const TAG: u32 = 1;
const HEAD_W: f32 = 48.0;
const HEAD_H: f32 = 24.0;
const MAX_ROW: i32 = 1_048_576;
const MAX_COL: i32 = 16_384;
const BAR: f32 = 12.0;

/// 一个方向上的尺寸。只存非默认的行列，位置用前缀和加二分查找。
struct Axis { def: f32, max: i32, idx: Vec<i32>, px: Vec<f32>, sum: Vec<f64> }
impl Axis {
    fn new(def: f32, max: i32) -> Self { Axis { def, max, idx: vec![], px: vec![], sum: vec![0.0] } }
    fn set(&mut self, mut list: Vec<(i32, f32)>) {
        list.sort_by_key(|l| l.0);
        list.dedup_by_key(|l| l.0);
        self.idx = list.iter().map(|l| l.0).collect();
        self.px = list.iter().map(|l| l.1).collect();
        self.sum = vec![0.0];
        for p in &self.px { self.sum.push(self.sum[self.sum.len() - 1] + (*p - self.def) as f64); }
    }
    fn size(&self, i: i32) -> f32 { self.idx.binary_search(&i).map_or(self.def, |k| self.px[k]) }
    /// 第 i 个的起点；i 可以是 max + 1
    fn pos(&self, i: i32) -> f64 { (i - 1) as f64 * self.def as f64 + self.sum[self.idx.partition_point(|x| *x < i)] }
    fn at(&self, p: f64) -> i32 {
        let (mut a, mut b) = (1, self.max);
        while a < b { let m = (a + b + 1) / 2; if self.pos(m) <= p { a = m } else { b = m - 1 } }
        a
    }
}

#[derive(Default)]
struct Style {
    b: bool, i: bool, u: bool, s: bool, wrap: bool, px: f32,
    sz: i64, nf: String, ha: String, va: String,
    fc: Option<Color>, bg: Option<Color>,
    /// 上右下左
    lines: [Option<(String, Color)>; 4],
    /// 数据条：起点、终点、颜色、是否显示数字
    bar: Option<(f32, f32, Color, bool)>,
    icon: Option<(String, Color, bool)>,
}
fn hex(v: &Value) -> Option<Color> { crate::layout::color(v.as_str()) }
impl Style {
    fn new(v: &Value) -> Style {
        let on = |k: &str| v[k].as_i64() == Some(1) || v[k].as_bool() == Some(true);
        let t = |k: &str| v[k].as_str().unwrap_or("").to_string();
        let line = |k: &str| v[k].as_array().map(|l| (l[0].as_str().unwrap_or("thin").to_string(), hex(&l[1]).unwrap_or(Color::hex(0))));
        let sz = v["sz"].as_f64().unwrap_or(12.0);
        Style {
            b: on("b"), i: on("i"), u: on("u"), s: on("s"), wrap: on("w"), px: sz as f32 * 4.0 / 3.0, sz: sz as i64,
            nf: v["nf"].as_str().unwrap_or("general").into(), ha: t("ha"), va: t("va"), fc: hex(&v["fc"]), bg: hex(&v["bg"]),
            lines: [line("bt"), line("br"), line("bb"), line("bl")],
            bar: v["bar"].as_object().map(|b| {
                let (x, axis) = (b["v"].as_f64().unwrap_or(0.0) as f32, b["axis"].as_f64().unwrap_or(0.0) as f32);
                (x.min(axis), x.max(axis), hex(if x < axis { &b["neg"] } else { &b["pos"] }).unwrap_or(GREEN), b["show"].as_bool() != Some(false))
            }),
            icon: v["icon"].as_object().map(|i| (i["t"].as_str().unwrap_or("").into(), hex(&i["c"]).unwrap_or(TEXT), i["show"].as_bool() != Some(false))),
        }
    }
    fn font(&self) -> Font {
        let f = Font::ui(self.px);
        let f = if self.b { f.weight(FontWeight::SEMIBOLD) } else { f };
        if self.i { f.italic() } else { f }
    }
}
struct Cell { text: String, content: String, kind: char, st: Rc<Style> }

struct Edit {
    t: TextEdit,
    at: (i32, i32),
    sheet: String,
    origin: String,
    /// 直接打字开始的编辑，方向键结束编辑；双击开始的，方向键移动光标
    over: bool,
    /// 刚才点选填进去的引用
    point: Option<(std::ops::Range<usize>, (i32, i32))>,
}
#[derive(Clone, Copy, PartialEq)]
enum Drag { Cells, Cols(i32), Rows(i32), WidthOf(i32, f32, f32), HeightOf(i32, f32, f32), Fill, V(f32, f64), H(f32, f64), Text }
struct Clip { sheet: String, area: Cells, cut: bool, text: String }

pub struct Sheet {
    pub doc: Arc<Doc<Book>>,
    pub sheet: u32,
    names: Vec<(String, bool, Option<Color>)>,
    version: Option<(u64, u32)>,
    pub can: (bool, bool),
    cols: Axis,
    rows: Axis,
    merges: Vec<Cells>,
    frozen: (i32, i32),
    lines: bool,
    used: (i32, i32),
    cells: HashMap<(i32, i32), Cell>,
    loaded: Option<Cells>,
    pub sel: Cells,
    active: (i32, i32),
    head: (i32, i32),
    scroll: (f64, f64),
    size: (f32, f32),
    origin: (f32, f32),
    views: HashMap<u32, (Cells, (f64, f64))>,
    edit: Option<Edit>,
    preedit: String,
    formula: String,
    cell_ref: String,
    drag: Option<Drag>,
    fill_to: Option<Cells>,
    clip: Option<Clip>,
    stats: (Option<(Cells, u64)>, String),
    pub grab_focus: bool,
    rename: Option<(usize, String)>,
    /// 条件格式里和哪个数比
    limit: f64,
    pub err: Option<String>,
    pub want_ai: bool,
    rev: u64,
    focused: bool,
    /// 网格线的粗细。缩略图要加粗，不然缩小后会断
    hair: f32,
}

fn one(r: i32, c: i32) -> Cells { Cells { r1: r, c1: c, r2: r, c2: c } }
fn span(a: (i32, i32), b: (i32, i32)) -> Cells { Cells { r1: a.0.min(b.0), c1: a.1.min(b.1), r2: a.0.max(b.0), c2: a.1.max(b.1) } }
fn has(a: Cells, (r, c): (i32, i32)) -> bool { (a.r1..=a.r2).contains(&r) && (a.c1..=a.c2).contains(&c) }

impl Sheet {
    pub fn new(doc: Arc<Doc<Book>>) -> Self {
        Sheet {
            doc, sheet: 0, names: vec![], version: None, can: (false, false),
            cols: Axis::new(90.0, MAX_COL), rows: Axis::new(25.0, MAX_ROW),
            merges: vec![], frozen: (0, 0), lines: true, used: (1, 1), cells: HashMap::new(), loaded: None,
            sel: one(1, 1), active: (1, 1), head: (1, 1), scroll: (0.0, 0.0), size: (800.0, 500.0), origin: (0.0, 0.0), views: HashMap::new(),
            edit: None, preedit: String::new(), formula: String::new(), cell_ref: "A1".into(), drag: None, fill_to: None, clip: None,
            stats: (None, String::new()), grab_focus: true, rename: None, limit: 60.0, err: None, want_ai: false, rev: 0, focused: true, hair: 1.0,
        }
    }
    pub fn name(&self) -> String { self.names.get(self.sheet as usize).map(|n| n.0.clone()).unwrap_or_default() }

    /// 首页缩略图：从 A1 画起，不带行列标和选区
    pub fn pose(&mut self, w: f32, h: f32) -> Result<(), String> {
        self.hair = 2.6;
        (self.size, self.sel, self.focused) = ((w + HEAD_W + 40.0, h + HEAD_H + 40.0), one(MAX_ROW, MAX_COL), false);
        (self.active, self.head) = ((MAX_ROW, MAX_COL), (MAX_ROW, MAX_COL));
        self.refresh()
    }
    pub fn mini(&self, f: &mut Frame<'_>) { self.paint(f, Rect::new(-HEAD_W, -HEAD_H, self.size.0, self.size.1)); }

    // ======== 数据 ========
    fn refresh(&mut self) -> Result<(), String> {
        let doc = self.doc.clone();
        let book = doc.book();
        if self.version != Some((book.version, self.sheet)) {
            let m = match book.meta(self.sheet) {
                Ok(m) => m,
                Err(_) => { self.sheet = 0; book.meta(0)? }
            };
            let int = |v: &Value| v.as_i64().unwrap_or(0) as i32;
            let px = |v: &Value| v.as_f64().unwrap_or(0.0) as f32;
            let empty = vec![];
            let list = |k: &str| m[k].as_array().unwrap_or(&empty);
            self.names = list("sheets").iter().map(|s| (s["name"].as_str().unwrap_or("").to_string(), s["hidden"].as_bool() == Some(true), hex(&s["color"]))).collect();
            let mut cols = vec![];
            for c in list("cols") {
                let w = if c[3].as_bool() == Some(true) { 0.0 } else { px(&c[2]) };
                // 整张表统一列宽时范围会到最后一列
                for i in int(&c[0])..=int(&c[1]).min(MAX_COL) { cols.push((i, w)); }
            }
            self.cols.set(cols);
            self.rows.set(list("rows").iter().map(|r| (int(&r[0]), if r[2].as_bool() == Some(true) { 0.0 } else { px(&r[1]) })).collect());
            self.merges = list("merges").iter().map(|m| Cells { r1: int(&m[0]), c1: int(&m[1]), r2: int(&m[2]), c2: int(&m[3]) }).collect();
            self.frozen = (int(&m["frozen"][0]), int(&m["frozen"][1]));
            self.lines = m["grid"].as_bool() != Some(false);
            self.used = (int(&m["used"][0]), int(&m["used"][1]));
            self.can = (m["can_undo"].as_bool() == Some(true), m["can_redo"].as_bool() == Some(true));
            self.version = Some((book.version, self.sheet));
            self.loaded = None;
            self.rev += 1;
        }
        // 看得见的范围不在已载入的范围里时，连同四周一起载入
        let v = self.visible();
        if self.loaded.is_none_or(|l| v.r1 < l.r1 || v.c1 < l.c1 || v.r2 > l.r2 || v.c2 > l.c2) {
            let (h, w) = (v.r2 - v.r1 + 1, v.c2 - v.c1 + 1);
            let pad = if h * w * 9 < 30_000 { (h, w) } else { (0, 0) };
            let area = Cells { r1: (v.r1 - pad.0).max(1), c1: (v.c1 - pad.1).max(1), r2: (v.r2 + pad.0).min(MAX_ROW), c2: (v.c2 + pad.1).min(MAX_COL) };
            let mut areas = vec![area];
            let (fr, fc) = self.frozen;
            if fr > 0 { areas.push(Cells { r1: 1, r2: fr, ..area }); }
            if fc > 0 { areas.push(Cells { c1: 1, c2: fc, ..area }); }
            if fr > 0 && fc > 0 { areas.push(Cells { r1: 1, c1: 1, r2: fr, c2: fc }); }
            let d = book.view(self.sheet, &areas)?;
            let styles: Vec<Rc<Style>> = d["styles"].as_array().into_iter().flatten().map(|s| Rc::new(Style::new(s))).collect();
            self.cells = d["cells"].as_array().into_iter().flatten().filter_map(|c| {
                let text = c[4].as_str()?.to_string();
                let content = c.get(5).and_then(Value::as_str).map_or_else(|| text.clone(), str::to_string);
                Some(((c[0].as_i64()? as i32, c[1].as_i64()? as i32), Cell { text, content, kind: c[3].as_str()?.chars().next()?, st: styles.get(c[2].as_u64()? as usize)?.clone() }))
            }).collect();
            self.loaded = Some(area);
            self.rev += 1;
        }
        Ok(())
    }
    /// 滚动区里看得见的单元格
    fn visible(&self) -> Cells {
        let (fr, fc) = self.frozen;
        let (fy, fx) = (self.rows.pos(fr + 1), self.cols.pos(fc + 1));
        Cells {
            r1: self.rows.at(self.scroll.1 + fy), c1: self.cols.at(self.scroll.0 + fx),
            r2: self.rows.at(self.scroll.1 + self.size.1 as f64).min(MAX_ROW), c2: self.cols.at(self.scroll.0 + self.size.0 as f64).min(MAX_COL),
        }
    }
    fn content(&self, at: (i32, i32)) -> String {
        match self.cells.get(&at) {
            Some(c) => c.content.clone(),
            None => {
                // 活动单元格可能已经滚出载入范围
                let area = one(at.0, at.1);
                self.doc.book().view(self.sheet, &[area]).ok().and_then(|v| { let c = v["cells"].get(0)?; c.get(5).or(c.get(4))?.as_str().map(str::to_string) }).unwrap_or_default()
            }
        }
    }
    pub fn run(&mut self, ops: Value) -> bool {
        let name = self.name();
        let res = (|| -> Result<(), String> {
            let ops = ops.as_array().cloned().unwrap_or_else(|| vec![ops.clone()]);
            let ops = ops.into_iter().map(|mut o| {
                if o["sheet"].is_null() { o["sheet"] = json!(name); }
                serde_json::from_value::<Op>(o).map_err(|e| e.to_string())
            }).collect::<Result<Vec<_>, _>>()?;
            self.doc.editable()?.apply_all(&ops)
        })();
        self.done(res)
    }
    fn done(&mut self, r: Result<(), String>) -> bool {
        let ok = r.is_ok();
        if let Err(e) = r.and_then(|_| self.refresh()) { self.err = Some(e); }
        ok
    }
    pub fn undo(&mut self, back: bool) {
        let doc = self.doc.clone();
        let r = doc.editable().and_then(|mut b| if back { b.undo() } else { b.redo() });
        self.done(r);
    }
    fn format(&mut self, mut props: Value) {
        props["op"] = json!("format");
        props["ranges"] = json!([rect_name(self.sel)]);
        self.run(props);
    }
    fn goto(&mut self, i: u32) {
        self.commit();
        self.views.insert(self.sheet, (self.sel, self.scroll));
        let (sel, scroll) = self.views.get(&i).copied().unwrap_or((one(1, 1), (0.0, 0.0)));
        (self.sheet, self.scroll, self.loaded) = (i, scroll, None);
        self.select_area(sel);
        self.grab_focus = true;
        self.done(Ok(()));
    }

    // ======== 选区 ========
    fn merge_at(&self, at: (i32, i32)) -> Option<Cells> { self.merges.iter().copied().find(|m| has(*m, at)) }
    fn widen(&self, mut a: Cells) -> Cells {
        loop {
            let b = self.merges.iter().filter(|m| m.intersects(a)).fold(a, |a, m| Cells { r1: a.r1.min(m.r1), c1: a.c1.min(m.c1), r2: a.r2.max(m.r2), c2: a.c2.max(m.c2) });
            if b == a { return a; }
            a = b;
        }
    }
    fn select(&mut self, at: (i32, i32), extend: bool) {
        let at = (at.0.clamp(1, MAX_ROW), at.1.clamp(1, MAX_COL));
        self.head = at;
        if !extend { self.active = self.merge_at(at).map_or(at, |m| (m.r1, m.c1)); }
        self.sel = self.widen(span(self.active, at));
        self.reveal(at);
        self.rev += 1;
    }
    pub fn select_area(&mut self, a: Cells) {
        (self.sel, self.active, self.head) = (a, (a.r1, a.c1), (a.r2.min(self.used.0.max(a.r1)), a.c2.min(self.used.1.max(a.c1))));
        self.rev += 1;
    }
    fn reveal(&mut self, (r, c): (i32, i32)) {
        let go = |ax: &Axis, i: i32, frozen: i32, s: &mut f64, view: f32| {
            if i <= frozen { return; }
            let f = ax.pos(frozen + 1);
            let (a, b) = (ax.pos(i), ax.pos(i + 1));
            if b - *s > view as f64 { *s = b - view as f64; }
            if a - *s < f { *s = a - f; }
            *s = s.max(0.0);
        };
        let (w, h) = (self.size.0 - HEAD_W - BAR, self.size.1 - HEAD_H - BAR);
        go(&self.rows, r, self.frozen.0, &mut self.scroll.1, h);
        go(&self.cols, c, self.frozen.1, &mut self.scroll.0, w);
    }
    fn step(&mut self, dr: i32, dc: i32, extend: bool, jump: bool) {
        let (mut r, mut c) = if extend { self.head } else { self.active };
        if jump {
            // 跳到数据边缘
            let (ur, uc) = self.used;
            if dr != 0 { r = if dr > 0 { r.max(ur) } else { 1 }; }
            if dc != 0 { c = if dc > 0 { c.max(uc) } else { 1 }; }
        } else {
            let m = self.merge_at((r, c)).filter(|_| !extend);
            (r, c) = (r + dr, c + dc);
            if let Some(m) = m { if dr > 0 { r = m.r2 + 1; } if dc > 0 { c = m.c2 + 1; } }
            while dr != 0 && r > 1 && r < MAX_ROW && self.rows.size(r) == 0.0 { r += dr.signum(); }
            while dc != 0 && c > 1 && c < MAX_COL && self.cols.size(c) == 0.0 { c += dc.signum(); }
        }
        self.select((r, c), extend);
    }
    /// 整行整列选区收缩到有数据的范围
    fn filled(&self, a: Cells) -> Cells {
        Cells { r2: if a.r2 == MAX_ROW { self.used.0.max(a.r1) } else { a.r2 }, c2: if a.c2 == MAX_COL { self.used.1.max(a.c1) } else { a.c2 }, ..a }
    }

    // ======== 编辑 ========
    fn start(&mut self, text: Option<&str>) {
        if self.edit.is_some() { return; }
        let origin = self.content(self.active);
        self.edit = Some(Edit { t: TextEdit::new(text.map_or_else(|| origin.clone(), str::to_string)), at: self.active, sheet: self.name(), origin, over: text.is_some(), point: None });
        self.reveal(self.active);
        self.rev += 1;
    }
    pub fn commit(&mut self) {
        let Some(e) = self.edit.take() else { return };
        self.rev += 1;
        if e.t.text != e.origin {
            self.run(json!({"op": "set_cells", "sheet": e.sheet, "start": cell_name(e.at.0, e.at.1), "values": [[e.t.text]]}));
        }
    }
    fn can_point(&self) -> bool {
        self.edit.as_ref().is_some_and(|e| {
            let before = e.t.text[..e.t.caret].trim_end();
            e.t.text.starts_with('=') && (e.point.is_some() || before.ends_with(['=', '+', '-', '*', '/', '^', '&', '(', ',', ':', ';', '<', '>', '，', '（']))
        })
    }
    /// 写公式时点单元格，直接填入引用
    fn point(&mut self, to: (i32, i32), moving: bool) {
        let Some(e) = &mut self.edit else { return };
        let (range, from) = match e.point.take() {
            Some((r, from)) if moving || e.t.caret == r.end => (r, if moving { from } else { to }),
            _ => (e.t.caret..e.t.caret, to),
        };
        let name = rect_name(span(from, to));
        e.t.text.replace_range(range.clone(), &name);
        e.t.go(range.start + name.len(), false);
        e.point = Some((range.start..range.start + name.len(), from));
        self.rev += 1;
    }

    fn copy(&mut self, cut: bool) -> Option<String> {
        let area = self.sel;
        match self.doc.book().tsv(self.sheet, self.filled(area)) {
            Ok(text) => {
                let text = text.trim_end_matches('\n').to_string();
                self.clip = Some(Clip { sheet: self.name(), area, cut, text: text.clone() });
                self.rev += 1;
                Some(if text.is_empty() { " ".into() } else { text })
            }
            Err(e) => { self.err = Some(e); None }
        }
    }
    fn paste(&mut self, text: &str) {
        let text = text.replace("\r\n", "\n").trim_end_matches('\n').to_string();
        let s = self.sel;
        if let Some(clip) = self.clip.take_if(|c| c.text == text || text == " ") {
            // 选区是来源的整数倍时重复填满
            let a = self.filled(clip.area);
            let (h, w) = (a.height(), a.width());
            let (sh, sw) = (if s.r2 == MAX_ROW { 1 } else { s.height() }, if s.c2 == MAX_COL { 1 } else { s.width() });
            let (mut nr, mut nc) = (if sh % h == 0 { sh / h } else { 1 }, if sw % w == 0 { sw / w } else { 1 });
            if clip.cut || nr as i64 * nc as i64 > 1000 { (nr, nc) = (1, 1); }
            let ops: Vec<Value> = (0..nr).flat_map(|i| (0..nc).map(move |j| (i, j))).map(|(i, j)| json!({"op": "copy", "sheet": clip.sheet, "range": rect_name(clip.area), "to_sheet": self.name(), "to": cell_name(s.r1 + i * h, s.c1 + j * w), "cut": clip.cut})).collect();
            if self.run(json!(ops)) { self.select_area(Cells { r1: s.r1, c1: s.c1, r2: s.r1 + nr * h - 1, c2: s.c1 + nc * w - 1 }); }
            if !clip.cut { self.clip = Some(clip); }
        } else if !text.is_empty() {
            let rows = parse_tsv(&text);
            let w = rows.iter().map(Vec::len).max().unwrap_or(1) as i32;
            let h = rows.len() as i32;
            if self.run(json!({"op": "set_cells", "start": cell_name(s.r1, s.c1), "values": rows})) {
                self.select_area(Cells { r1: s.r1, c1: s.c1, r2: s.r1 + h - 1, c2: s.c1 + w - 1 });
            }
        }
    }
    fn sort(&mut self, descending: bool) {
        let single = self.sel.r1 == self.sel.r2 && self.sel.c1 == self.sel.c2 || self.sel.r2 == MAX_ROW;
        let a = if single { Cells { r1: 1, c1: 1, r2: self.used.0, c2: self.used.1 } } else { self.sel };
        // 首行全是文字而下一行该列不是，就当作表头
        let kinds = |r: i32| (a.c1..=a.c2).filter_map(|c| self.cells.get(&(r, c))).filter(|c| !c.text.is_empty()).map(|c| c.kind).collect::<Vec<_>>();
        let (top, next) = (kinds(a.r1), kinds(a.r1 + 1));
        let head = !top.is_empty() && top.iter().all(|k| *k == 't') && (single || next.iter().any(|k| *k != 't'));
        self.run(json!({"op": "sort", "range": rect_name(a), "by": col_name(self.active.1), "descending": descending, "has_header": head}));
    }
    fn toggle_merge(&mut self) {
        let s = self.sel;
        let on = self.merges.iter().any(|m| m.intersects(s));
        if !on && s.r1 == s.r2 && s.c1 == s.c2 { self.err = Some("先选中要合并的多个单元格".into()); return; }
        self.run(json!({"op": if on { "unmerge" } else { "merge" }, "range": rect_name(s)}));
    }

    // ======== 界面 ========
    fn cur(&self) -> Rc<Style> {
        self.cells.get(&self.active).map(|c| c.st.clone()).unwrap_or_else(|| Rc::new(Style { sz: 12, px: 16.0, nf: "general".into(), ..Default::default() }))
    }
    pub fn toolbar(&mut self, ui: &mut Ui<'_>) {
        let st = self.cur();
        if tool(ui, IconName::Undo, "撤销", false).disabled(!self.can.0).clicked() { self.undo(true); }
        if tool(ui, IconName::Redo, "重做", false).disabled(!self.can.1).clicked() { self.undo(false); }
        gap(ui);
        let sizes: Vec<(i64, String)> = [8, 9, 10, 11, 12, 14, 16, 18, 20, 24, 28, 36, 48].into_iter().chain([st.sz]).collect::<std::collections::BTreeSet<_>>().into_iter().map(|n| (n, n.to_string())).collect();
        let mut sz = st.sz;
        if ui.select(&mut sz, &sizes).small().w(72).aria_label("字号").changed() { self.format(json!({"font_size": sz})); }
        for (icon, tip, key, on) in [(IconName::Bold, "加粗", "bold", st.b), (IconName::Italic, "倾斜", "italic", st.i), (IconName::Underline, "下划线", "underline", st.u)] {
            if tool(ui, icon, tip, on).clicked() { self.format(json!({key: !on})); }
        }
        if let Some(c) = kit::colors(ui, IconName::Font, st.fc, "文字颜色") { self.format(json!({"font_color": c})); }
        if let Some(c) = kit::colors(ui, IconName::Droplet, Some(st.bg.unwrap_or(LINE_2)), "填充颜色") { self.format(json!({"fill_color": c})); }
        gap(ui);
        for (icon, tip, key) in [(IconName::AlignLeft, "左对齐", "left"), (IconName::AlignCenter, "居中", "center"), (IconName::AlignRight, "右对齐", "right")] {
            let on = st.ha == key;
            if tool(ui, icon, tip, on).clicked() { self.format(json!({"align": if on { "general" } else { key }})); }
        }
        gap(ui);
        let merged = self.merges.iter().any(|m| m.intersects(self.sel));
        if kit::pad(ui, Glyph::Merge, "合并单元格：再按一次取消", merged, false).1 { self.toggle_merge(); }
        if kit::pad(ui, Glyph::Wrap, "自动换行", st.wrap, false).1 { self.format(json!({"wrap": !st.wrap})); }
        let (t, _) = kit::pad(ui, Glyph::Borders, "边框", false, true);
        let mut op = None;
        ui.popover(&t).w(312).children(|ui| {
            // 上 下 左 右 横内 竖内
            let all = [("所有框线", "all", [true; 6]), ("外侧框线", "outer", [true, true, true, true, false, false]), ("内部框线", "inner", [false, false, false, false, true, true]), ("无框线", "none", [false; 6]),
                ("上框线", "top", [true, false, false, false, false, false]), ("下框线", "bottom", [false, true, false, false, false, false]), ("左框线", "left", [false, false, true, false, false, false]), ("右框线", "right", [false, false, false, true, false, false])];
            ui.column().gap(8).children(|ui| for row in all.chunks(4) { ui.key(row[0].1, |ui| ui.row().gap(8).children(|ui| for (t, k, l) in row {
                if ui.key(k, |ui| kit::tile(ui, t, (64.0, 46.0), false, |p, r| kit::border(p, r, *l))) { op = Some(json!({"op": "border", "ranges": [rect_name(self.sel)], "kind": k})); }
            })); });
            if op.is_some() { ui.close_popover(); }
        });
        gap(ui);
        if let Some(k) = kit::number_format(ui, &st.nf) { self.format(json!({"number_format": k})); }
        let (t, _) = kit::pad(ui, Glyph::Rules, "条件格式：按数值自动上色", false, true);
        ui.popover(&t).w(312).children(|ui| {
            let range = rect_name(self.sel);
            let (red, green, yellow) = (json!({"fill_color": "#FFC7CE", "font_color": "#9C0006"}), json!({"fill_color": "#C6EFCE", "font_color": "#006100"}), json!({"fill_color": "#FFEB9C", "font_color": "#7F6000"}));
            let (r, g, y) = (Some(0xffc7ce), Some(0xc6efce), Some(0xffeb9c));
            let all = [
                ("数据条", json!({"kind": "data_bar", "color": "#63BE7B"}), [(0.4, Some(0x9ad8a8)), (0.9, Some(0x9ad8a8)), (0.6, Some(0x9ad8a8)), (0.25, Some(0x9ad8a8))]),
                ("红黄绿", json!({"kind": "color_scale", "colors": ["#F8696B", "#FFEB84", "#63BE7B"]}), [(1.0, Some(0x8fd0a0)), (1.0, Some(0xffeb84)), (1.0, Some(0xfbb48a)), (1.0, Some(0xf98f90))]),
                ("深浅色", json!({"kind": "color_scale", "colors": ["#FFFFFF", "#63BE7B"]}), [(1.0, Some(0x7cc992)), (1.0, Some(0xa9dcb8)), (1.0, Some(0xd3eedb)), (1.0, Some(0xf0f9f3))]),
                ("高于平均", json!({"kind": "above_average", "style": green}), [(1.0, g), (0.0, None), (1.0, g), (0.0, None)]),
                ("低于平均", json!({"kind": "below_average", "style": red}), [(0.0, None), (1.0, r), (0.0, None), (1.0, r)]),
                ("重复的值", json!({"kind": "duplicates", "style": yellow}), [(1.0, y), (0.0, None), (1.0, y), (0.0, None)]),
            ];
            ui.column().w_fill().gap(8).children(|ui| {
                for row in all.chunks(3) { ui.key(row[0].0, |ui| ui.row().gap(8).children(|ui| for (t, rule, look) in row {
                    if ui.key(t, |ui| kit::tile(ui, t, (88.0, 54.0), false, |p, r| kit::rule(p, r, *look))) { op = Some(json!({"op": "conditional_format", "range": range, "rule": rule})); }
                })); }
                ui.row().w_fill().gap(6).items_center().children(|ui| {
                    ui.number_input(&mut self.limit, -1e12..=1e12).no_steppers().small().w(92).aria_label("比较的数");
                    for (t, c) in [("以上标绿", "greater_or_equal"), ("以下标红", "less")] {
                        if ui.button(t).small().outline().clicked() { op = Some(json!({"op": "conditional_format", "range": range, "rule": {"kind": "compare", "compare": c, "value": self.limit.to_string(), "style": if c == "less" { &red } else { &green }}})); }
                    }
                });
                if ui.button("去掉选中区域的条件格式").small().ghost().icon(IconName::Eraser).clicked() { op = Some(json!({"op": "clear_conditional_formats", "range": range})); }
            });
            if op.is_some() { ui.close_popover(); }
        });
        if let Some((f, now)) = kit::sums(ui) { if now { self.total(f); } else { self.start(Some(&format!("={f}("))); self.grab_focus = true; } }
        if kit::pad(ui, Glyph::Asc, "升序：按光标所在的列", false, false).1 { self.sort(false); }
        if kit::pad(ui, Glyph::Desc, "降序：按光标所在的列", false, false).1 { self.sort(true); }
        let (r, c) = self.active;
        let t = tool(ui, IconName::Snowflake, "冻结：滚动时表头不动", self.frozen != (0, 0)).response();
        ui.popover(&t).w(312).children(|ui| {
            ui.row().gap(8).children(|ui| for (t, v) in [("不冻结", (0, 0)), ("首行", (1, 0)), ("首列", (0, 1)), ("到光标处", (r - 1, c - 1))] {
                let own = t == "到光标处";
                let on = self.frozen == v && !(own && (v.0 + v.1 < 2 || v == (0, 0)));
                if ui.key(t, |ui| kit::tile(ui, t, (64.0, 50.0), on, |p, b| if own { kit::frozen(p, b, 2, 2) } else { kit::frozen(p, b, v.0, v.1) })) { op = Some(json!({"op": "freeze", "rows": v.0, "columns": v.1})); }
            });
            if op.is_some() { ui.close_popover(); }
        });
        if let Some(o) = op { self.run(o); self.grab_focus = true; }
    }
    /// 自动计算。选了多个格子就算这些，结果写在下面（只选一行时写在右边）；只有一个格子就算它上面或左边连着的数
    fn total(&mut self, f: &str) {
        self.commit();
        let s = self.sel.clamp(self.used.0, self.used.1);
        // 引擎一次最多给四万格
        const FAR: i32 = 30_000;
        // 数据可能比屏幕上载入的长，直接问引擎哪些格子是数
        let single = self.sel.r1 == self.sel.r2 && self.sel.c1 == self.sel.c2;
        let (r, c) = self.active;
        let ask = if single { vec![Cells { r1: (r - FAR).max(1), c1: c, r2: r, c2: c }, Cells { r1: r, c1: (c - 1000).max(1), r2: r, c2: c }] } else { vec![Cells { r2: s.r2.min(s.r1 + FAR / (s.c2 - s.c1 + 1)), ..s }] };
        let seen: std::collections::HashSet<(i32, i32)> = match self.doc.book().view(self.sheet, &ask) {
            Ok(v) => v["cells"].as_array().into_iter().flatten().filter(|c| c[3] == "n" && c[4].as_str().is_some_and(|t| !t.is_empty())).filter_map(|c| Some((c[0].as_i64()? as i32, c[1].as_i64()? as i32))).collect(),
            Err(e) => { self.err = Some(e); return; }
        };
        let num = |r: i32, c: i32| seen.contains(&(r, c));
        let mut cells: Vec<((i32, i32), String)> = vec![];
        let put = |a: Cells| format!("={f}({})", rect_name(a));
        if single {
            let (up, left) = ((1..r).rev().take_while(|r| num(*r, c)).count() as i32, (1..c).rev().take_while(|c| num(r, *c)).count() as i32);
            if up >= FAR - 1 { self.err = Some("这一列太长，请先选中要算的数字".into()); return; }
            if up > 0 { cells.push(((r, c), put(Cells { r1: r - up, c1: c, r2: r - 1, c2: c }))); }
            else if left > 0 { cells.push(((r, c), put(Cells { r1: r, c1: c - left, r2: r, c2: c - 1 }))); }
        } else if s.r1 == s.r2 { cells.push(((s.r1, s.c2 + 1), put(s))); }
        else { for c in s.c1..=s.c2 { if (s.r1..=s.r2).any(|r| num(r, c)) { cells.push(((s.r2 + 1, c), put(Cells { r1: s.r1, c1: c, r2: s.r2, c2: c }))); } } }
        if cells.is_empty() { self.err = Some("先选中要算的数字".into()); return; }
        if let Some((at, _)) = cells.iter().find(|c| c.0 != self.active && !self.content(c.0).is_empty()) { self.err = Some(format!("{} 里已经有内容，先清空或者选别的地方", cell_name(at.0, at.1))); return; }
        let at = cells[0].0;
        let ops: Vec<Value> = cells.into_iter().map(|(p, v)| json!({"op": "set_cells", "start": cell_name(p.0, p.1), "values": [[v]]})).collect();
        if self.run(json!(ops)) { self.select(at, false); }
        self.grab_focus = true;
    }

    pub fn ui(&mut self, ui: &mut Ui<'_>) {
        if let Err(e) = self.refresh() { self.err = Some(e); }
        self.formula_bar(ui);
        let mut area = ui.custom_area(TAG, Sizing::FILL, Sizing::FILL).ime().track_pointer().aria_label("表格")
            .keys(&[Key::Tab, Key::Escape, Key::PageUp, Key::PageDown, Key::F2]).revision(self.rev).response();
        if std::mem::take(&mut self.grab_focus) { ui.focus(&area); }
        let r = area.rect();
        self.origin = (r.x, r.y);
        if r.w > 1.0 && self.size != (r.w, r.h) { self.size = (r.w, r.h); self.rev += 1; ui.request_repaint(); }
        if self.focused != area.focused() { self.focused = area.focused(); self.rev += 1; }
        self.mouse(ui, &area);
        self.keys(ui, &area);
        self.menu(ui, &area);
        if area.focused() {
            let b = self.box_of(self.edit.as_ref().map_or(self.active, |e| e.at));
            ui.set_ime_caret(&area, Rect::new(b.x, b.y, 2.0, b.h));
        }
        area.mark_changed();
        self.tabs(ui);
    }

    fn formula_bar(&mut self, ui: &mut Ui<'_>) {
        ui.row().w_fill().h(34).px(10).gap(8).items_center().bg(WHITE).children(|ui| {
            let name = rect_name(self.sel);
            let cell = ui.text_input(&mut self.cell_ref).unframed().small().w(92).aria_label("单元格位置").response();
            if cell.submitted() {
                match parse_range(self.cell_ref.trim()) {
                    Ok(a) => { self.commit(); self.select_area(a); self.reveal((a.r1, a.c1)); self.grab_focus = true; }
                    Err(_) => self.err = Some("请输入 B5 或 A1:C10 这样的位置".into()),
                }
            } else if !cell.focused() && self.cell_ref != name { self.cell_ref = name; }
            ui.vertical_separator();
            ui.text("fx").italic().muted().font(crate::fonts::kind(crate::fonts::SONG));
            let bar = ui.text_input(&mut self.formula).unframed().small().w_fill().aria_label("公式栏").response();
            if bar.changed() || bar.focused() && self.edit.is_none() && bar.pressed() {
                if self.edit.is_none() { self.start(None); }
                if bar.changed() && let Some(e) = &mut self.edit { e.t.text = self.formula.clone(); e.point = None; e.over = false; self.rev += 1; }
            }
            if bar.focused() && let (Some(s), Some(e)) = (ui.text_selection(&bar), &mut self.edit) {
                let at = s.caret.min(e.t.text.len());
                e.t.go(at, false);
            }
            if bar.submitted() { self.commit(); self.step(1, 0, false, false); self.grab_focus = true; }
            if !bar.focused() || !bar.changed() {
                let want = match &self.edit { Some(e) => e.t.text.clone(), None => self.content(self.active) };
                if self.formula != want { self.formula = want; }
            }
        });
        ui.separator();
    }

    fn keys(&mut self, ui: &mut Ui<'_>, area: &Response) {
        let Some(ime) = ui.ime_on(area) else { if !self.preedit.is_empty() { self.preedit.clear(); self.rev += 1; } return };
        let (text, pre, pasted) = (ime.text().to_string(), ime.preedit().to_string(), ime.pasted());
        if pre != self.preedit {
            if self.edit.is_none() && !pre.is_empty() { self.start(Some("")); }
            self.preedit = pre;
            self.rev += 1;
        }
        if !text.is_empty() {
            if pasted && self.edit.is_none() { self.paste(&text); }
            else {
                if self.edit.is_none() { self.start(Some("")); }
                if let Some(e) = &mut self.edit { e.t.insert(&text); e.point = None; }
                self.rev += 1;
            }
        }
        let (shift, cmd) = (ui.input().shift, ui.input().command);
        let tab = ui.key_pressed_on(area, Key::Tab);
        // 不取走的话，焦点会跳到下一个控件
        if tab { ui.take_key(Key::Tab); }
        let hit = |k: Key| ui.key_pressed_on(area, k);
        let page = (((self.size.1 - HEAD_H) / 25.0) as i32 - 3).max(1);
        let arrows = [(Key::Up, -1, 0, false), (Key::Down, 1, 0, false), (Key::Left, 0, -1, false), (Key::Right, 0, 1, false), (Key::WordLeft, 0, -1, true), (Key::WordRight, 0, 1, true)];
        if self.edit.is_some() {
            if ui.shortcut_pressed(Shortcut::new(Key::Enter).alt()) {
                if let Some(e) = &mut self.edit { e.t.insert("\n"); }
                self.rev += 1;
            } else if hit(Key::Escape) { self.edit = None; self.rev += 1; }
            else if hit(Key::Enter) { self.commit(); self.step(if shift { -1 } else { 1 }, 0, false, false); }
            else if tab { self.commit(); self.step(0, if shift { -1 } else { 1 }, false, false); }
            else {
                let over = self.edit.as_ref().is_some_and(|e| e.over && !e.t.text.starts_with('='));
                if over && let Some(a) = arrows.iter().find(|a| hit(a.0)) { self.commit(); self.step(a.1, a.2, false, a.3); return; }
                let mut copy = None;
                if let Some(e) = &mut self.edit {
                    let n = e.t.text.len();
                    let mut hits = 0;
                    let mut on = |k: Key| { let h = ui.key_pressed_on(area, k); hits += h as u32; h };
                    if on(Key::Backspace) { e.t.delete(true); }
                    if on(Key::Delete) { e.t.delete(false); }
                    if on(Key::Left) || on(Key::WordLeft) { e.t.step(false, shift); }
                    if on(Key::Right) || on(Key::WordRight) { e.t.step(true, shift); }
                    if on(Key::Home) || on(Key::Up) { e.t.go(0, shift); }
                    if on(Key::End) || on(Key::Down) { e.t.go(n, shift); }
                    if on(Key::SelectAll) { (e.t.anchor, e.t.caret) = (0, n); }
                    let cut = on(Key::Cut);
                    if (cut || on(Key::Copy)) && !e.t.range().is_empty() { copy = Some(e.t.text[e.t.range()].to_string()); if cut { e.t.insert(""); } }
                    if hits > 0 { e.point = None; self.rev += 1; }
                }
                if let Some(t) = copy { ui.copy_text(t); }
            }
            return;
        }
        for a in arrows { if hit(a.0) { self.step(a.1, a.2, shift, a.3 || cmd); } }
        if hit(Key::Enter) { self.step(if shift { -1 } else { 1 }, 0, false, false); }
        if tab { self.step(0, if shift { -1 } else { 1 }, false, false); }
        if hit(Key::PageDown) { self.step(page, 0, shift, false); }
        if hit(Key::PageUp) { self.step(-page, 0, shift, false); }
        if hit(Key::Home) { let r = if cmd { 1 } else { self.head.0 }; self.select((r, 1), shift); }
        if hit(Key::End) { let r = if cmd { self.used.0 } else { self.head.0 }; self.select((r, self.used.1), shift); }
        if hit(Key::SelectAll) { self.sel = Cells { r1: 1, c1: 1, r2: MAX_ROW, c2: MAX_COL }; self.rev += 1; }
        if hit(Key::F2) { self.start(None); }
        if hit(Key::Escape) { self.clip = None; self.rev += 1; }
        if hit(Key::Undo) { self.undo(true); }
        if hit(Key::Redo) { self.undo(false); }
        let st = self.cur();
        for (c, k, on) in [('b', "bold", st.b), ('i', "italic", st.i), ('u', "underline", st.u)] {
            if ui.shortcut_pressed(Shortcut::command(c)) { self.format(json!({k: !on})); }
        }
        if ui.key_pressed_on(area, Key::Backspace) || ui.key_pressed_on(area, Key::Delete) { self.run(json!({"op": "clear", "range": rect_name(self.sel)})); }
        let cut = ui.key_pressed_on(area, Key::Cut);
        if (cut || ui.key_pressed_on(area, Key::Copy)) && let Some(t) = self.copy(cut) { ui.copy_text(t); }
    }

    fn mouse(&mut self, ui: &mut Ui<'_>, area: &Response) {
        let r = area.rect();
        let Some((px, py)) = ui.pointer() else { return };
        let (x, y) = (px - r.x, py - r.y);
        let input = ui.input();
        let (shift, down, sx, sy) = (input.shift, input.down, input.scroll_x, input.scroll);
        if area.hovered() && (sx != 0.0 || sy != 0.0) {
            let (dx, dy) = if shift && sx == 0.0 { (sy, 0.0) } else { (sx, sy) };
            let (mx, my) = self.extent();
            self.scroll = ((self.scroll.0 - dx as f64).clamp(0.0, mx), (self.scroll.1 - dy as f64).clamp(0.0, my));
            self.rev += 1;
        }
        let cell = (self.row_at(y), self.col_at(x));
        // 表头边缘可以拖动改大小
        let near = |ax: &Axis, i: i32, a: f32, p: f32| {
            let end = a + ax.size(i);
            if (p - end).abs() <= 4.0 { Some(i) } else if (p - a).abs() <= 4.0 && i > 1 { Some(i - 1) } else { None }
        };
        let on_v = x >= r.w - BAR && y > HEAD_H;
        let on_h = y >= r.h - BAR && x > HEAD_W;
        let head_c = y < HEAD_H && x > HEAD_W;
        let head_r = x < HEAD_W && y > HEAD_H;
        let wide = head_c.then(|| near(&self.cols, cell.1, self.x_of(cell.1), x)).flatten();
        let tall = head_r.then(|| near(&self.rows, cell.0, self.y_of(cell.0), y)).flatten();
        let b = self.box_span(self.sel);
        let on_fill = self.edit.is_none() && self.sel.r2 < MAX_ROW && self.sel.c2 < MAX_COL && (x - b.x - b.w).abs() < 5.0 && (y - b.y - b.h).abs() < 5.0 && x > HEAD_W && y > HEAD_H;
        if area.hovered() || self.drag.is_some() {
            let cur = match self.drag {
                Some(Drag::WidthOf(..)) => CursorIcon::ResizeColumn,
                Some(Drag::HeightOf(..)) => CursorIcon::ResizeRow,
                _ if wide.is_some() => CursorIcon::ResizeColumn,
                _ if tall.is_some() => CursorIcon::ResizeRow,
                _ if on_v || on_h || head_c || head_r => CursorIcon::Default,
                _ if on_fill => CursorIcon::Crosshair,
                _ => CursorIcon::Cell,
            };
            ui.set_cursor(cur);
        }
        if ui.input().pressed && area.hovered() {
            let edit_box = self.edit.as_ref().map(|e| self.box_of(e.at)).is_some_and(|b| x >= b.x && x < b.x + b.w && y >= b.y && y < b.y + b.h);
            let (mx, my) = self.extent();
            self.drag = Some(if on_v { Drag::V(y, self.scroll.1) }
            else if on_h { Drag::H(x, self.scroll.0) }
            else if let Some(c) = wide { Drag::WidthOf(c, x, self.cols.size(c)) }
            else if let Some(r) = tall { Drag::HeightOf(r, y, self.rows.size(r)) }
            else if on_fill { Drag::Fill }
            else if edit_box { Drag::Text }
            else if head_c || head_r || x < HEAD_W {
                self.commit();
                if head_c { let a = if shift { self.active.1 } else { cell.1 }; self.active = (1, a); self.head = (1, cell.1); self.sel = Cells { r1: 1, c1: a.min(cell.1), r2: MAX_ROW, c2: a.max(cell.1) }; Drag::Cols(a) }
                else if head_r { let a = if shift { self.active.0 } else { cell.0 }; self.active = (a, 1); self.head = (cell.0, 1); self.sel = Cells { r1: a.min(cell.0), c1: 1, r2: a.max(cell.0), c2: MAX_COL }; Drag::Rows(a) }
                else { self.sel = Cells { r1: 1, c1: 1, r2: MAX_ROW, c2: MAX_COL }; self.active = (1, 1); Drag::Text }
            }
            else if self.can_point() { self.point(cell, false); Drag::Cells }
            else { self.commit(); self.select(cell, shift); Drag::Cells });
            // 点在滚动条空白处直接跳过去
            let (t, _) = self.thumb(true);
            if on_v && !(t.0..t.0 + t.1).contains(&y) { self.scroll.1 = ((y - HEAD_H) as f64 / (r.h - HEAD_H - BAR) as f64 * my).clamp(0.0, my); self.drag = Some(Drag::V(y, self.scroll.1)); }
            let (t, _) = self.thumb(false);
            if on_h && !(t.0..t.0 + t.1).contains(&x) { self.scroll.0 = ((x - HEAD_W) as f64 / (r.w - HEAD_W - BAR) as f64 * mx).clamp(0.0, mx); self.drag = Some(Drag::H(x, self.scroll.0)); }
            self.rev += 1;
        } else if let Some(d) = self.drag.filter(|_| down) {
            let before = (self.sel, self.scroll, self.fill_to);
            match d {
                Drag::Cells if self.can_point() => self.point(cell, true),
                Drag::Cells => if cell != self.head { self.select(cell, true); },
                Drag::Cols(a) => { self.head = (1, cell.1); self.sel = Cells { r1: 1, c1: a.min(cell.1), r2: MAX_ROW, c2: a.max(cell.1) }; }
                Drag::Rows(a) => { self.head = (cell.0, 1); self.sel = Cells { r1: a.min(cell.0), c1: 1, r2: a.max(cell.0), c2: MAX_COL }; }
                Drag::WidthOf(c, x0, w) => { self.resize(true, c, (w + x - x0).max(8.0)); self.rev += 1; }
                Drag::HeightOf(i, y0, h) => { self.resize(false, i, (h + y - y0).max(8.0)); self.rev += 1; }
                Drag::Fill => {
                    let s = self.sel;
                    let (dr, dc) = ((cell.0 - s.r2).max(s.r1 - cell.0).max(0), (cell.1 - s.c2).max(s.c1 - cell.1).max(0));
                    self.fill_to = if dr == 0 && dc == 0 { None } else if dr >= dc { Some(Cells { r1: s.r1.min(cell.0), r2: s.r2.max(cell.0), ..s }) } else { Some(Cells { c1: s.c1.min(cell.1), c2: s.c2.max(cell.1), ..s }) };
                }
                Drag::V(y0, s0) => { let (_, k) = self.thumb(true); self.scroll.1 = (s0 + (y - y0) as f64 * k).clamp(0.0, self.extent().1); }
                Drag::H(x0, s0) => { let (_, k) = self.thumb(false); self.scroll.0 = (s0 + (x - x0) as f64 * k).clamp(0.0, self.extent().0); }
                Drag::Text => {}
            }
            if before != (self.sel, self.scroll, self.fill_to) { self.rev += 1; }
            ui.grab(area);
        } else if let Some(d) = self.drag.take() {
            match d {
                Drag::WidthOf(c, x0, w) if (x - x0).abs() > 1.0 => {
                    // 选中多列时一起改
                    let cols = if self.sel.r2 == MAX_ROW && (self.sel.c1..=self.sel.c2).contains(&c) { format!("{}:{}", col_name(self.sel.c1), col_name(self.sel.c2)) } else { format!("{0}:{0}", col_name(c)) };
                    self.run(json!({"op": "column_width", "columns": cols, "width": (w + x - x0).max(8.0)}));
                }
                Drag::HeightOf(i, y0, h) if (y - y0).abs() > 1.0 => {
                    let rows = if self.sel.c2 == MAX_COL && (self.sel.r1..=self.sel.r2).contains(&i) { format!("{}:{}", self.sel.r1, self.sel.r2) } else { format!("{i}:{i}") };
                    self.run(json!({"op": "row_height", "rows": rows, "height": (h + y - y0).max(8.0)}));
                }
                Drag::Fill => if let Some(t) = self.fill_to.take() {
                    if self.run(json!({"op": "auto_fill", "source": rect_name(self.sel), "target": rect_name(t)})) { self.sel = t; }
                },
                _ => {}
            }
            self.rev += 1;
        }
        if area.double_clicked() {
            if let Some(c) = wide { self.run(json!({"op": "autofit_columns", "columns": format!("{0}:{0}", col_name(c))})); }
            // 拖选了一片不算双击
            else if x > HEAD_W && y > HEAD_H && !on_v && !on_h && self.sel == self.merge_at(self.active).unwrap_or(one(self.active.0, self.active.1)) { self.start(None); }
        }
        if area.secondary_clicked() || ui.input().secondary && area.hovered() {
            if x > HEAD_W && y > HEAD_H && !has(self.sel, cell) { self.commit(); self.select(cell, false); }
            else if head_c && !(self.sel.r2 == MAX_ROW && (self.sel.c1..=self.sel.c2).contains(&cell.1)) { self.active = (1, cell.1); self.sel = Cells { r1: 1, c1: cell.1, r2: MAX_ROW, c2: cell.1 }; self.rev += 1; }
            else if head_r && !(self.sel.c2 == MAX_COL && (self.sel.r1..=self.sel.r2).contains(&cell.0)) { self.active = (cell.0, 1); self.sel = Cells { r1: cell.0, c1: 1, r2: cell.0, c2: MAX_COL }; self.rev += 1; }
        }
    }
    /// 拖动时先在界面上改，松手才写进文件
    fn resize(&mut self, col: bool, i: i32, px: f32) {
        let ax = if col { &mut self.cols } else { &mut self.rows };
        let mut list: Vec<(i32, f32)> = ax.idx.iter().copied().zip(ax.px.iter().copied()).filter(|l| l.0 != i).collect();
        list.push((i, px));
        ax.set(list);
    }

    fn menu(&mut self, ui: &mut Ui<'_>, area: &Response) {
        ui.context_menu(area).children(|ui| {
            let s = self.sel;
            if ui.menu_item("让 AI 改这里…").icon(IconName::Sparkle).clicked() { self.want_ai = true; }
            ui.menu_separator();
            for (t, cut) in [("剪切", true), ("复制", false)] {
                if ui.menu_item(t).clicked() && let Some(t) = self.copy(cut) { ui.copy_text(t); }
            }
            if ui.menu_item("粘贴").icon(IconName::Clipboard).clicked() && let Some(t) = ui.clipboard_text() { self.paste(&t); }
            ui.menu_separator();
            let rows = if s.r2 == MAX_ROW { 1 } else { s.height() };
            let cols = if s.c2 == MAX_COL { 1 } else { s.width() };
            if s.r2 != MAX_ROW {
                if ui.menu_item(format_args!("在上方插入 {rows} 行")).clicked() { self.run(json!({"op": "insert_rows", "at": s.r1, "count": rows})); }
                if ui.menu_item(format_args!("在下方插入 {rows} 行")).clicked() { self.run(json!({"op": "insert_rows", "at": s.r2 + 1, "count": rows})); }
                if ui.menu_item(format_args!("删除 {rows} 行")).clicked() { self.run(json!({"op": "delete_rows", "at": s.r1, "count": rows})); }
            }
            if s.c2 != MAX_COL {
                ui.menu_separator();
                if ui.menu_item(format_args!("在左侧插入 {cols} 列")).clicked() { self.run(json!({"op": "insert_columns", "at": col_name(s.c1), "count": cols})); }
                if ui.menu_item(format_args!("在右侧插入 {cols} 列")).clicked() { self.run(json!({"op": "insert_columns", "at": col_name(s.c2 + 1), "count": cols})); }
                if ui.menu_item(format_args!("删除 {cols} 列")).clicked() { self.run(json!({"op": "delete_columns", "at": col_name(s.c1), "count": cols})); }
                if ui.menu_item("列宽适应内容").clicked() { self.run(json!({"op": "autofit_columns", "columns": format!("{}:{}", col_name(s.c1), col_name(s.c2))})); }
            }
            ui.menu_separator();
            if ui.menu_item("清除内容").clicked() { self.run(json!({"op": "clear", "range": rect_name(s)})); }
            if ui.menu_item("清除格式").clicked() { self.run(json!({"op": "clear", "range": rect_name(s), "what": "formats"})); }
        });
    }

    fn tabs(&mut self, ui: &mut Ui<'_>) {
        self.count();
        ui.separator();
        ui.row().w_fill().h(34).px(8).gap(2).items_center().bg(WHITE).children(|ui| {
            let names = self.names.clone();
            for (i, (name, hidden, color)) in names.iter().enumerate() {
                if *hidden { continue; }
                ui.key(i, |ui| {
                    if self.rename.as_ref().is_some_and(|r| r.0 == i) {
                        let Some((_, t)) = &mut self.rename else { return };
                        let e = ui.text_input(t).small().w(110).autofocus().aria_label("工作表名称").response();
                        if e.submitted() || e.lost_focus() {
                            let t = self.rename.take().map(|r| r.1.trim().to_string()).unwrap_or_default();
                            if !t.is_empty() && t != *name { self.run(json!({"op": "rename_sheet", "sheet": name, "name": t})); }
                            self.grab_focus = true;
                        }
                        return;
                    }
                    let on = i as u32 == self.sheet;
                    let mut tab = None;
                    ui.column().items_center().children(|ui| {
                        tab = Some(ui.button(name).ghost().small().response());
                        if on || color.is_some() { ui.row().w_fill().h(2).rounded(1).bg(if on { GREEN } else { color.unwrap_or(LINE) }).children(|_| {}); }
                    });
                    let Some(tab) = tab else { return };
                    if tab.double_clicked() { self.rename = Some((i, name.clone())); }
                    else if tab.clicked() && !on { self.goto(i as u32); }
                    ui.context_menu(&tab).children(|ui| {
                        if ui.menu_item("重命名").clicked() { self.rename = Some((i, name.clone())); }
                        if ui.menu_item("复制").clicked() { self.run(json!({"op": "duplicate_sheet", "sheet": name})); }
                        if on && ui.menu_item(if self.lines { "隐藏网格线" } else { "显示网格线" }).clicked() { let show = !self.lines; self.run(json!({"op": "grid_lines", "sheet": name, "show": show})); }
                        ui.menu_separator();
                        if ui.menu_item("删除").danger().clicked() { self.run(json!({"op": "delete_sheet", "sheet": name})); }
                    });
                });
            }
            if tool(ui, IconName::Plus, "新建工作表", false).clicked() && self.run(json!({"op": "add_sheet"})) { self.goto(self.names.len() as u32 - 1); }
        });
    }
    /// 底部左边的求和、平均
    pub fn stats(&self) -> &str { &self.stats.1 }
    fn count(&mut self) {
        let v = self.version.map_or(0, |v| v.0);
        if self.stats.0 == Some((self.sel, v)) { return; }
        self.stats.0 = Some((self.sel, v));
        self.stats.1.clear();
        let s = self.sel;
        if s.r1 == s.r2 && s.c1 == s.c2 { return; }
        if let Ok(j) = self.doc.book().stats(self.sheet, s) {
            let n = j["count"].as_u64().unwrap_or(0);
            self.stats.1 = match (j["sum"].as_f64(), j["avg"].as_f64()) {
                (Some(a), Some(b)) => format!("求和 {}　平均 {}　计数 {n}", thousands(a), thousands(b)),
                _ if n > 0 => format!("计数 {n}"),
                _ => String::new(),
            };
        }
    }

    // ======== 坐标 ========
    fn x_of(&self, c: i32) -> f32 { HEAD_W + (self.cols.pos(c) - if c > self.frozen.1 { self.scroll.0 } else { 0.0 }) as f32 }
    fn y_of(&self, r: i32) -> f32 { HEAD_H + (self.rows.pos(r) - if r > self.frozen.0 { self.scroll.1 } else { 0.0 }) as f32 }
    fn col_at(&self, x: f32) -> i32 {
        let p = (x - HEAD_W).max(0.0) as f64;
        if p < self.cols.pos(self.frozen.1 + 1) { self.cols.at(p) } else { self.cols.at(p + self.scroll.0) }
    }
    fn row_at(&self, y: f32) -> i32 {
        let p = (y - HEAD_H).max(0.0) as f64;
        if p < self.rows.pos(self.frozen.0 + 1) { self.rows.at(p) } else { self.rows.at(p + self.scroll.1) }
    }
    fn box_span(&self, a: Cells) -> Rect {
        let (x, y) = (self.x_of(a.c1), self.y_of(a.r1));
        let far = self.size.0.max(self.size.1) + 100.0;
        // 整行整列只画到看得见的地方
        let x2 = if a.c2 >= MAX_COL { far } else { self.x_of(a.c2) + self.cols.size(a.c2) };
        let y2 = if a.r2 >= MAX_ROW { far } else { self.y_of(a.r2) + self.rows.size(a.r2) };
        Rect::new(x, y, (x2 - x).max(0.0), (y2 - y).max(0.0))
    }
    fn box_of(&self, at: (i32, i32)) -> Rect { self.box_span(self.merge_at(at).unwrap_or(one(at.0, at.1))) }
    /// 能滚多远：数据之后再留一段，继续往下滚会自动变长
    fn extent(&self) -> (f64, f64) {
        let (w, h) = ((self.size.0 - HEAD_W - BAR) as f64, (self.size.1 - HEAD_H - BAR) as f64);
        let end = |ax: &Axis, used: i32, s: f64, view: f64| (ax.pos((used + 20).min(ax.max) + 1).max(s + view + view / 2.0)).min(ax.pos(ax.max + 1)) - view;
        (end(&self.cols, self.used.1, self.scroll.0, w).max(0.0), end(&self.rows, self.used.0, self.scroll.1, h).max(0.0))
    }
    /// 滚动条滑块：(起点, 长度)，以及拖动一像素滚多远
    fn thumb(&self, v: bool) -> ((f32, f32), f64) {
        let (max, s, from, len) = if v { (self.extent().1, self.scroll.1, HEAD_H, self.size.1 - HEAD_H - BAR) } else { (self.extent().0, self.scroll.0, HEAD_W, self.size.0 - HEAD_W - BAR) };
        let size = (len as f64 * len as f64 / (max + len as f64)).max(28.0) as f32;
        let room = (len - size).max(1.0);
        ((from + (s / max.max(1.0)) as f32 * room, size), max / room as f64)
    }

    // ======== 绘制 ========
    pub fn paint(&self, f: &mut Frame<'_>, area: Rect) {
        f.rect(area, WHITE);
        let (fr, fc) = self.frozen;
        let (fx, fy) = (HEAD_W + self.cols.pos(fc + 1) as f32, HEAD_H + self.rows.pos(fr + 1) as f32);
        let v = self.visible();
        let at = |r: Rect| Rect::new(r.x + area.x, r.y + area.y, r.w, r.h);
        let cols = [(1..=fc, HEAD_W, fx), (v.c1.max(fc + 1)..=v.c2, fx, area.w)];
        let rows = [(1..=fr, HEAD_H, fy), (v.r1.max(fr + 1)..=v.r2, fy, area.h)];
        for (rs, y1, y2) in &rows {
            for (cs, x1, x2) in &cols {
                if x2 > x1 && y2 > y1 {
                    f.within(at(Rect::new(*x1, *y1, x2 - x1, y2 - y1)), |f| self.pane(f, area, rs.clone(), cs.clone()));
                }
            }
        }
        if fr > 0 { f.rect(at(Rect::new(HEAD_W, fy - 1.0, area.w, 1.0)), Color::hex(0xc4c4cc)); }
        if fc > 0 { f.rect(at(Rect::new(fx - 1.0, HEAD_H, 1.0, area.h)), Color::hex(0xc4c4cc)); }
        self.heads(f, area, &rows, &cols);
        self.bars(f, area);
        f.within(at(Rect::new(HEAD_W, HEAD_H, area.w - HEAD_W, area.h - HEAD_H)), |f| self.paint_edit(f, area));
    }
    fn pane(&self, f: &mut Frame<'_>, area: Rect, rs: std::ops::RangeInclusive<i32>, cs: std::ops::RangeInclusive<i32>) {
        let at = |b: Rect| Rect::new(b.x + area.x, b.y + area.y, b.w, b.h);
        let part = Cells { r1: *rs.start(), c1: *cs.start(), r2: *rs.end(), c2: *cs.end() };
        let merges: Vec<Cells> = self.merges.iter().copied().filter(|m| m.intersects(part)).collect();
        if self.lines {
            for c in cs.clone() { let x = self.x_of(c) + self.cols.size(c); f.rect(at(Rect::new(x - 1.0, 0.0, self.hair, area.h)), GRID); }
            for r in rs.clone() { let y = self.y_of(r) + self.rows.size(r); f.rect(at(Rect::new(0.0, y - 1.0, area.w, self.hair)), GRID); }
        }
        let mut list: Vec<(&Cell, (i32, i32), Rect, bool)> = vec![];
        for r in rs.clone() {
            if self.rows.size(r) == 0.0 { continue; }
            for c in cs.clone() {
                if self.cols.size(c) > 0.0 && let Some(cell) = self.cells.get(&(r, c)) && !merges.iter().any(|m| has(*m, (r, c))) {
                    list.push((cell, (r, c), at(self.box_span(one(r, c))), false));
                }
            }
        }
        for m in &merges {
            let b = at(self.box_span(*m));
            f.rect(Rect::new(b.x, b.y, b.w - 1.0, b.h - 1.0), WHITE);
            if let Some(cell) = self.cells.get(&(m.r1, m.c1)) { list.push((cell, (m.r1, m.c1), b, true)); }
        }
        for (cell, _, b, _) in &list {
            if let Some(c) = cell.st.bg { f.rect(Rect::new(b.x - 1.0, b.y - 1.0, b.w, b.h), c); }
            if let Some((a, z, c, _)) = cell.st.bar { let w = b.w - 5.0; f.rect(Rect::new(b.x + 2.0 + w * a, b.y + 2.0, w * (z - a), b.h - 5.0), c.alpha(0.55)); }
        }
        for (cell, p, b, merged) in &list { self.text(f, cell, *p, *b, *merged); }
        for (cell, _, b, _) in &list {
            let l = &cell.st.lines;
            let mut line = |l: &Option<(String, Color)>, r: Rect| if let Some((style, color)) = l {
                let t = if style == "thick" { 3.0 } else if style.to_lowercase().contains("medium") { 2.0 } else { 1.0 };
                let v = r.w < r.h;
                if style == "double" {
                    for d in [-1.0, 1.0] { f.rect(if v { Rect::new(r.x + d, r.y, 1.0, r.h) } else { Rect::new(r.x, r.y + d, r.w, 1.0) }, *color); }
                } else if style.contains("ash") || style == "dotted" {
                    let (on, step) = if style == "dotted" { (1.0, 3.0) } else { (4.0, 6.0) };
                    let mut d = 0.0;
                    while d < r.w.max(r.h) { f.rect(if v { Rect::new(r.x, r.y + d, t, on) } else { Rect::new(r.x + d, r.y, on, t) }, *color); d += step; }
                } else { f.rect(if v { Rect::new(r.x, r.y, t, r.h) } else { Rect::new(r.x, r.y, r.w, t) }, *color); }
            };
            line(&l[0], Rect::new(b.x - 1.0, b.y - 1.0, b.w + 1.0, 1.0));
            line(&l[1], Rect::new(b.x + b.w - 1.0, b.y - 1.0, 1.0, b.h + 1.0));
            line(&l[2], Rect::new(b.x - 1.0, b.y + b.h - 1.0, b.w + 1.0, 1.0));
            line(&l[3], Rect::new(b.x - 1.0, b.y - 1.0, 1.0, b.h + 1.0));
        }
        self.paint_sel(f, area);
    }
    fn text(&self, f: &mut Frame<'_>, cell: &Cell, (r, c): (i32, i32), b: Rect, merged: bool) {
        let st = &cell.st;
        let font = st.font();
        let mut left = b.x + 4.0;
        if let Some((t, color, _)) = &st.icon { f.text(font, (left, b.y + b.h / 2.0 + st.px * 0.36), t, *color, b); left += f.measure(font, t) + 4.0; }
        let hide = st.bar.as_ref().is_some_and(|b| !b.3) || st.icon.as_ref().is_some_and(|i| !i.2);
        if cell.text.is_empty() || hide || self.edit.as_ref().is_some_and(|e| e.at == (r, c)) { return; }
        let ha = match st.ha.as_str() { "left" | "right" | "center" => st.ha.as_str(), _ => match cell.kind { 'n' => "right", 'c' => "center", _ => "left" } };
        let room = b.x + b.w - 5.0 - left;
        let mut lines: Vec<String> = if st.wrap { cell.text.split('\n').flat_map(|l| wrap(f, font, l, room)).collect() } else { vec![cell.text.replace('\n', " ")] };
        let wide = lines.iter().map(|l| f.measure(font, l)).fold(0.0, f32::max);
        let (mut x1, mut x2) = (b.x, b.x + b.w - 1.0);
        if cell.kind == 'n' && wide > room + 1.0 && !st.wrap {
            lines = vec!["#".repeat(((room / f.measure(font, "#")) as usize).max(1))];
        } else if wide > room && !merged && !st.wrap && cell.kind == 't' {
            // 放不下的文字伸到旁边的空单元格里
            let free = |c: i32| (1..=MAX_COL).contains(&c) && self.cells.get(&(r, c)).is_none_or(|x| x.text.is_empty()) && self.merge_at((r, c)).is_none();
            let over = if ha == "center" { (wide - room) / 2.0 } else { wide - room };
            if ha != "right" { let (mut n, mut k) = (over, c + 1); while n > 0.0 && free(k) { x2 += self.cols.size(k); n -= self.cols.size(k); k += 1; } }
            if ha != "left" { let (mut n, mut k) = (over, c - 1); while n > 0.0 && free(k) { x1 -= self.cols.size(k); n -= self.cols.size(k); k -= 1; } }
        }
        let lh = st.px * 1.3;
        let all = lh * lines.len() as f32;
        let top = match st.va.as_str() { "top" => b.y + 2.0, "center" => b.y + (b.h - all) / 2.0, _ => b.y + b.h - all - 2.0 };
        let clip = Rect::new(x1, b.y, x2 - x1, b.h);
        let color = st.fc.unwrap_or(TEXT);
        for (i, l) in lines.iter().enumerate() {
            let w = f.measure(font, l);
            let x = match ha { "left" => left, "right" => b.x + b.w - 5.0 - w, _ => (left + b.x + b.w - 5.0 - w) / 2.0 };
            let y = top + lh * i as f32 + lh * 0.5 + st.px * 0.36;
            f.text(font, (x, y), l, color, clip);
            if st.u { f.rect_clipped(Rect::new(x, y + st.px * 0.12, w, 1.0), 0.0, color, clip); }
            if st.s { f.rect_clipped(Rect::new(x, y - st.px * 0.3, w, 1.0), 0.0, color, clip); }
        }
    }
    fn paint_sel(&self, f: &mut Frame<'_>, area: Rect) {
        let at = |b: Rect| Rect::new(b.x + area.x, b.y + area.y, b.w, b.h);
        let ring = |f: &mut Frame<'_>, b: Rect, t: f32, c: Color| {
            let o = t - 1.0;
            f.rect(Rect::new(b.x - 1.0 - o / 2.0, b.y - 1.0 - o / 2.0, b.w + t, t), c);
            f.rect(Rect::new(b.x - 1.0 - o / 2.0, b.y + b.h - 1.0 - o / 2.0, b.w + t, t), c);
            f.rect(Rect::new(b.x - 1.0 - o / 2.0, b.y - 1.0, t, b.h + 1.0), c);
            f.rect(Rect::new(b.x + b.w - 1.0 - o / 2.0, b.y - 1.0, t, b.h + 1.0), c);
        };
        let b = at(self.box_span(self.sel));
        let a = at(self.box_of(self.active));
        if self.sel.r1 != self.sel.r2 || self.sel.c1 != self.sel.c2 {
            // 活动单元格不盖颜色
            let c = GREEN.alpha(0.09);
            let (r, d) = (b.x + b.w - 1.0, b.y + b.h - 1.0);
            f.rect(Rect::new(b.x, b.y, b.w - 1.0, a.y - b.y), c);
            f.rect(Rect::new(b.x, a.y + a.h - 1.0, b.w - 1.0, d - a.y - a.h + 1.0), c);
            f.rect(Rect::new(b.x, a.y, a.x - b.x, a.h - 1.0), c);
            f.rect(Rect::new(a.x + a.w - 1.0, a.y, r - a.x - a.w + 1.0, a.h - 1.0), c);
        }
        if let Some(c) = self.clip.as_ref().filter(|c| c.sheet == self.name()) { ring(f, at(self.box_span(c.area)), 1.0, GREEN); }
        if let Some(t) = self.fill_to { ring(f, at(self.box_span(t)), 1.0, GREEN); }
        if self.edit.is_none() {
            ring(f, b, 2.0, if self.focused { GREEN } else { Color::hex(0xc4c4cc) });
            if self.sel.r2 < MAX_ROW && self.sel.c2 < MAX_COL {
                f.rect(Rect::new(b.x + b.w - 5.0, b.y + b.h - 5.0, 8.0, 8.0), WHITE);
                f.rect(Rect::new(b.x + b.w - 4.0, b.y + b.h - 4.0, 6.0, 6.0), GREEN);
            }
        }
        if let Some(Edit { point: Some((_, from)), .. }) = &self.edit { ring(f, at(self.box_of(*from)), 1.0, GREEN); }
    }
    fn heads(&self, f: &mut Frame<'_>, area: Rect, rows: &[(std::ops::RangeInclusive<i32>, f32, f32); 2], cols: &[(std::ops::RangeInclusive<i32>, f32, f32); 2]) {
        let font = Font::ui(12.0);
        let s = self.sel;
        let at = |x: f32, y: f32, w: f32, h: f32| Rect::new(area.x + x, area.y + y, w, h);
        f.rect(at(0.0, 0.0, area.w, HEAD_H), BG);
        f.rect(at(0.0, 0.0, HEAD_W, area.h), BG);
        for (cs, x1, x2) in cols {
            let clip = at(*x1, 0.0, (x2 - x1).max(0.0), HEAD_H);
            for c in cs.clone() {
                let (x, w) = (self.x_of(c), self.cols.size(c));
                if w == 0.0 { continue; }
                let on = (s.c1..=s.c2).contains(&c);
                if on { f.rect_clipped(at(x, 0.0, w - 1.0, HEAD_H), 0.0, GREEN.alpha(0.12), clip); }
                f.rect_clipped(at(x + w - 1.0, 5.0, 1.0, HEAD_H - 10.0), 0.0, LINE, clip);
                let t = col_name(c);
                let tw = f.measure(font, &t);
                f.text(font, (area.x + x + (w - tw) / 2.0, area.y + 16.5), &t, if on { GREEN } else { MUTED }, clip);
            }
        }
        for (rs, y1, y2) in rows {
            let clip = at(0.0, *y1, HEAD_W, (y2 - y1).max(0.0));
            for r in rs.clone() {
                let (y, h) = (self.y_of(r), self.rows.size(r));
                if h == 0.0 { continue; }
                let on = (s.r1..=s.r2).contains(&r);
                if on { f.rect_clipped(at(0.0, y, HEAD_W, h - 1.0), 0.0, GREEN.alpha(0.12), clip); }
                let t = r.to_string();
                let tw = f.measure(font, &t);
                f.text(font, (area.x + (HEAD_W - tw) / 2.0, area.y + y + h / 2.0 + 4.0), &t, if on { GREEN } else { MUTED }, clip);
            }
        }
        f.rect(at(0.0, 0.0, HEAD_W, HEAD_H), BG);
        f.rect(at(0.0, HEAD_H - 1.0, area.w, 1.0), LINE);
        f.rect(at(HEAD_W - 1.0, 0.0, 1.0, area.h), LINE);
    }
    fn bars(&self, f: &mut Frame<'_>, area: Rect) {
        for v in [true, false] {
            let ((p, len), _) = self.thumb(v);
            let on = matches!((self.drag, v), (Some(Drag::V(..)), true) | (Some(Drag::H(..)), false));
            let r = if v { Rect::new(area.x + area.w - BAR + 3.0, area.y + p, 6.0, len) } else { Rect::new(area.x + p, area.y + area.h - BAR + 3.0, len, 6.0) };
            f.rounded(r, 3.0, TEXT.alpha(if on { 0.5 } else { 0.22 }));
        }
    }
    fn paint_edit(&self, f: &mut Frame<'_>, area: Rect) {
        let Some(e) = &self.edit else { return };
        let b = self.box_of(e.at);
        let st = self.cells.get(&e.at).map(|c| c.st.clone()).unwrap_or_else(|| Rc::new(Style { px: 16.0, ..Default::default() }));
        let font = st.font();
        let mut text = e.t.text.clone();
        text.insert_str(e.t.caret, &self.preedit);
        let caret = e.t.caret + self.preedit.len();
        let lines: Vec<&str> = text.split('\n').collect();
        let wide = lines.iter().map(|l| f.measure(font, l)).fold(0.0, f32::max) + 14.0;
        let lh = st.px * 1.3;
        let r = Rect::new(area.x + b.x - 1.0, area.y + b.y - 1.0, wide.max(b.w + 1.0), (lh * lines.len() as f32 + 4.0).max(b.h + 1.0));
        f.shadow(r, 2.0, 12.0, 3.0, TEXT.alpha(0.22), None);
        f.rect(Rect::new(r.x - 1.0, r.y - 1.0, r.w + 2.0, r.h + 2.0), GREEN);
        f.rect(Rect::new(r.x + 1.0, r.y + 1.0, r.w - 2.0, r.h - 2.0), WHITE);
        let top = if lines.len() == 1 { r.y + (r.h - lh) / 2.0 } else { r.y + 2.0 };
        let mut from = 0;
        for (i, l) in lines.iter().enumerate() {
            let (x, y) = (r.x + 5.0, top + lh * i as f32);
            let sel = e.t.range();
            if self.preedit.is_empty() && !sel.is_empty() {
                let (a, z) = (sel.start.clamp(from, from + l.len()) - from, sel.end.clamp(from, from + l.len()) - from);
                if a < z { let (xa, xz) = (f.measure(font, &l[..a]), f.measure(font, &l[..z])); f.rect(Rect::new(x + xa, y, xz - xa, lh), GREEN.alpha(0.2)); }
            }
            f.text(font, (x, y + lh * 0.5 + st.px * 0.36), l, st.fc.unwrap_or(TEXT), f.bounds());
            if (from..=from + l.len()).contains(&caret) {
                let cx = x + f.measure(font, &l[..caret - from]);
                f.rect(Rect::new(cx, y + 1.0, 1.5, lh - 2.0), TEXT);
                if !self.preedit.is_empty() {
                    let a = f.measure(font, &l[..(caret - from).saturating_sub(self.preedit.len())]);
                    f.rect(Rect::new(x + a, y + lh - 2.0, cx - x - a, 1.0), GREEN);
                }
            }
            from += l.len() + 1;
        }
    }
}
#[cfg(test)]
impl Sheet {
    pub fn shown(&self, r: i32, c: i32) -> &str { self.cells.get(&(r, c)).map_or("", |c| &c.text) }
    pub fn raw(&self, r: i32, c: i32) -> String { self.content((r, c)) }
    pub fn bold(&self, r: i32, c: i32) -> bool { self.cells.get(&(r, c)).is_some_and(|c| c.st.b) }
    pub fn tinted(&self, r: i32, c: i32) -> bool { self.cells.get(&(r, c)).is_some_and(|c| c.st.bg.is_some()) }
    pub fn paste_clip(&mut self) { let t = self.clip.as_ref().map(|c| c.text.clone()).unwrap_or_default(); self.paste(&t); }
    /// 两个单元格中心在窗口里的位置
    pub fn at(&self, r1: i32, c1: i32, r2: i32, c2: i32) -> ((f32, f32), (f32, f32)) {
        let p = |r, c| { let b = self.box_of((r, c)); (self.origin.0 + b.x + b.w / 2.0, self.origin.1 + b.y + b.h / 2.0) };
        (p(r1, c1), p(r2, c2))
    }
}

fn wrap(f: &mut Frame<'_>, font: Font, t: &str, room: f32) -> Vec<String> {
    let (mut out, mut line, mut w) = (vec![], String::new(), 0.0);
    let mut parts: Vec<String> = vec![];
    for c in t.chars() {
        match parts.last_mut() {
            Some(p) if c.is_ascii_graphic() && p.ends_with(|c: char| c.is_ascii_graphic()) => p.push(c),
            _ => parts.push(c.into()),
        }
    }
    for p in parts {
        let pw = f.measure(font, &p);
        if w + pw > room && !line.is_empty() { out.push(std::mem::take(&mut line)); w = 0.0; if p == " " { continue; } }
        if pw > room {
            for c in p.chars() {
                let cw = f.measure(font, &c.to_string());
                if w + cw > room && !line.is_empty() { out.push(std::mem::take(&mut line)); w = 0.0; }
                line.push(c);
                w += cw;
            }
        } else { line += &p; w += pw; }
    }
    out.push(line);
    out
}
fn parse_tsv(t: &str) -> Vec<Vec<String>> {
    let (mut rows, mut v, mut q) = (vec![vec![]], String::new(), false);
    let mut it = t.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '"' if q => if it.peek() == Some(&'"') { it.next(); v.push('"'); } else { q = false; },
            _ if q => v.push(c),
            '"' if v.is_empty() => q = true,
            '\t' | '\n' => {
                if let Some(r) = rows.last_mut() { r.push(std::mem::take(&mut v)); }
                if c == '\n' { rows.push(vec![]); }
            }
            c => v.push(c),
        }
    }
    if let Some(r) = rows.last_mut() { r.push(v); }
    rows
}
fn thousands(v: f64) -> String {
    let s = format!("{:.2}", v.abs());
    let (i, d) = s.split_once('.').unwrap_or((&s, ""));
    let mut o = String::new();
    for (k, c) in i.chars().enumerate() { if k > 0 && (i.len() - k) % 3 == 0 { o.push(','); } o.push(c); }
    let d = d.trim_end_matches('0');
    format!("{}{o}{}{d}", if v < 0.0 { "-" } else { "" }, if d.is_empty() { "" } else { "." })
}
