//! 文档排版：分行、表格、分页。分页规则与网页版一致。
//! 内部长度单位是逻辑像素（96 像素/英寸），文档里的长度单位是磅。
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;

use cpui::{Color, Font, FontSystem, FontWeight, TextDirection};
use rust_wps::word::model::*;
use rust_wps::word::number::number;
use serde_json::Value;

use crate::fonts;

pub const PX: f32 = 96.0 / 72.0;
/// 两页之间的空隙
pub const GAP: f32 = 24.0;
const PAD: f32 = 4.9 * PX;
const LINK: Color = Color::hex(0x0563c1);

// ======== 段落内容 ========
#[derive(Clone, PartialEq, Debug)]
pub enum Ut {
    Ch(char),
    Atom(Box<Node>),
}
/// 光标移动的最小单位：一个字符，或一张图片、一个换行、一处特殊内容。
#[derive(Clone, PartialEq, Debug)]
pub struct Unit {
    pub t: Ut,
    pub marks: Rc<Vec<Mark>>,
}

pub fn units(n: &Node) -> Vec<Unit> {
    let mut out = vec![];
    for c in &n.content {
        let marks = Rc::new(c.marks.clone());
        match &c.text {
            Some(t) => out.extend(t.chars().map(|c| Unit { t: Ut::Ch(c), marks: marks.clone() })),
            None => out.push(Unit { t: Ut::Atom(Box::new(c.clone())), marks }),
        }
    }
    out
}
pub fn content(units: &[Unit]) -> Vec<Node> {
    let mut out: Vec<Node> = vec![];
    for u in units {
        match &u.t {
            Ut::Ch(c) => match out.last_mut() {
                Some(Node { text: Some(t), marks, .. }) if *marks == *u.marks => t.push(*c),
                _ => out.push(Node::text(c.to_string(), u.marks.to_vec())),
            },
            Ut::Atom(n) => {
                let mut n = (**n).clone();
                n.marks = u.marks.to_vec();
                out.push(n);
            }
        }
    }
    out
}

pub fn color(c: Option<&str>) -> Option<Color> {
    let h = c?.strip_prefix('#').filter(|h| h.len() == 6)?;
    u32::from_str_radix(h, 16).ok().map(Color::hex)
}
pub fn is_cjk(c: char) -> bool {
    ('\u{2e80}'..='\u{ffef}').contains(&c) && !('\u{e000}'..='\u{f8ff}').contains(&c) || c > '\u{1ffff}'
}
fn wide_mark(c: char) -> bool {
    matches!(c, '“' | '”' | '‘' | '’' | '…' | '—' | '·' | '×' | '●' | '○' | '■' | '①'..='⑳')
}
fn no_start(c: char) -> bool {
    "、。，．：；？！）》」』】〕〉”’…—·%‰℃,.:;?!)]}".contains(c)
}
fn no_end(c: char) -> bool {
    "（《「『【〔〈“‘([{".contains(c)
}

#[derive(Clone, PartialEq)]
struct Look {
    ascii: u8,
    ea: u8,
    /// 像素
    size: f32,
    b: bool,
    i: bool,
    u: bool,
    s: bool,
    color: Color,
    hl: Option<Color>,
    va: i8,
}
impl Look {
    fn new(r: &Run) -> Look {
        let va = match r.va.as_deref() {
            Some("sub") => -1,
            Some(_) => 1,
            None => 0,
        };
        Look {
            ascii: fonts::index(r.ascii.as_deref().unwrap_or("Times New Roman"), false),
            ea: fonts::index(r.ea.as_deref().unwrap_or("宋体"), true),
            size: r.size.unwrap_or(10.0) as f32 * PX * if va == 0 { 1.0 } else { 0.65 },
            b: r.b == Some(true),
            i: r.i == Some(true),
            u: r.u == Some(true),
            s: r.s == Some(true),
            color: color(r.color.as_deref()).unwrap_or(Color::hex(0)),
            hl: color(r.hl.as_deref()),
            va,
        }
    }
    fn font(&self, cjk: bool) -> Font {
        let f = Font::new(fonts::kind(if cjk { self.ea } else { self.ascii }), self.size);
        let f = if self.b { f.weight(FontWeight::BOLD) } else { f };
        if self.i { f.italic() } else { f }
    }
}

#[derive(Clone)]
pub enum Glyphs {
    Text { font: Font, text: String, color: Color, hl: Option<Color>, u: bool, s: bool, dy: f32 },
    Image { src: String, w: f32, h: f32 },
}
#[derive(Clone)]
pub struct Seg {
    pub x: f32,
    pub w: f32,
    pub g: Glyphs,
}
#[derive(Clone, Default)]
pub struct Line {
    pub y: f32,
    pub h: f32,
    pub base: f32,
    pub size: f32,
    pub start: usize,
    pub end: usize,
    /// 每个光标位置的横坐标，共 end - start + 1 个
    pub xs: Vec<f32>,
    pub segs: Vec<Seg>,
    /// 这一行以分页符结束
    pub pb: bool,
}
#[derive(Default)]
pub struct ParaBox {
    pub lines: Vec<Line>,
    pub h: f32,
    pbb: bool,
    /// 浮动图片：相对段落左上角
    pub floats: Vec<(f32, f32, f32, f32, String)>,
}

#[derive(Clone, PartialEq, Default)]
pub struct Label {
    pub text: String,
    left: Option<f64>,
    first: Option<f64>,
}

pub enum BlockBox {
    Para(Rc<ParaBox>),
    Table(TableBox),
    Toc { h: f32, rows: Vec<TocRow> },
    /// 特殊内容：只读
    Raw(Rc<ParaBox>),
    Sect,
    Group(Vec<Rc<BlockBox>>),
}
#[derive(Clone)]
pub struct TocRow {
    pub y: f32,
    pub h: f32,
    pub x: f32,
    pub text: String,
    /// 标题行没有页码
    pub page: Option<String>,
}
pub struct TableBox {
    x: f32,
    rows: Vec<(f32, f32)>,
    /// 可以在哪些行前面分页
    breaks: Vec<bool>,
    cells: Vec<CellBox>,
    h: f32,
}
struct CellBox {
    r: usize,
    /// 在这一行里是第几个
    i: usize,
    x: f32,
    w: f32,
    rs: usize,
    dy: f32,
    bg: Option<Color>,
    /// 上右下左；None 不画，Some(false) 是只在屏幕上看得到的参考线
    edges: [bool; 4],
    blocks: Vec<(f32, Rc<BlockBox>)>,
}

impl BlockBox {
    pub fn height(&self) -> f32 {
        match self {
            BlockBox::Para(p) | BlockBox::Raw(p) => p.h,
            BlockBox::Table(t) => t.h,
            BlockBox::Toc { h, .. } => *h,
            BlockBox::Sect => 0.0,
            BlockBox::Group(b) => b.iter().map(|b| b.height()).sum(),
        }
    }
}

// ======== 整篇的结果 ========
/// 一个可以放光标的段落。
pub struct Leaf {
    pub path: Vec<usize>,
    pub pb: Rc<ParaBox>,
    pub x: f32,
    /// 每一行的顶端
    pub ys: Vec<f32>,
}
pub enum Item {
    Line { leaf: usize, line: usize },
    Raw { pb: Rc<ParaBox>, line: usize, x: f32, y: f32 },
    Fill { x: f32, y: f32, w: f32, h: f32, color: Color },
    Edge { x: f32, y: f32, w: f32, h: f32, black: bool },
    Toc { x: f32, y: f32, w: f32, row: TocRow },
    Image { x: f32, y: f32, w: f32, h: f32, src: String },
}
#[derive(Default)]
pub struct Page {
    pub items: Vec<Item>,
    sec: usize,
    start: bool,
    /// 这一页的一级标题：第几块内容、编号、文字
    heads: Vec<(usize, String, String)>,
    pub label: String,
    pub head: String,
    pub foot: String,
}
#[derive(Default)]
pub struct Layout {
    pub pages: Vec<Page>,
    pub leaves: Vec<Leaf>,
    /// 每个顶层内容从哪一页开始
    pub block_page: Vec<usize>,
    pub w: f32,
    pub ph: f32,
}
impl Layout {
    pub fn height(&self) -> f32 {
        self.pages.len() as f32 * (self.ph + GAP) + GAP
    }
    pub fn page_top(&self, i: usize) -> f32 {
        GAP + i as f32 * (self.ph + GAP)
    }
    pub fn leaf(&self, path: &[usize]) -> Option<usize> {
        self.leaves.binary_search_by(|l| l.path.as_slice().cmp(path)).ok()
    }
    /// 光标的位置：左、上、高
    pub fn caret(&self, leaf: usize, off: usize) -> (f32, f32, f32) {
        let l = &self.leaves[leaf];
        let i = line_of(&l.pb, off);
        let line = &l.pb.lines[i];
        let x = line.xs[(off.max(line.start) - line.start).min(line.xs.len() - 1)];
        (l.x + x, l.ys[i], line.h)
    }
    /// 离 (x, y) 最近的光标位置
    pub fn hit(&self, x: f32, y: f32) -> Option<(usize, usize)> {
        let mut best: Option<(f32, usize, usize)> = None;
        for (li, l) in self.leaves.iter().enumerate() {
            for (i, line) in l.pb.lines.iter().enumerate() {
                let dy = (l.ys[i] - y).max(y - l.ys[i] - line.h).max(0.0);
                let (a, b) = (l.x + line.xs[0], l.x + line.xs.last().unwrap_or(&0.0));
                let dx = (a - x).max(x - b).max(0.0);
                let d = dy * 1000.0 + dx;
                if best.is_none_or(|b| d < b.0) {
                    best = Some((d, li, i));
                }
            }
        }
        let (_, li, i) = best?;
        let l = &self.leaves[li];
        Some((li, at_x(&l.pb.lines[i], x - l.x)))
    }
}
pub fn line_of(p: &ParaBox, off: usize) -> usize {
    p.lines.iter().rposition(|l| l.start <= off).unwrap_or(0)
}
/// 行内离 x 最近的光标位置。换行、分页符后面的位置属于下一行。
pub fn at_x(line: &Line, x: f32) -> usize {
    let last = line.xs.len() - 1;
    let max = if line.pb && last > 0 { last - 1 } else { last };
    let i = (0..=max).min_by(|a, b| (line.xs[*a] - x).abs().total_cmp(&(line.xs[*b] - x).abs())).unwrap_or(0);
    line.start + i
}

// ======== 排版器 ========
type Widths = Rc<(f32, Vec<f32>)>;
#[derive(Default)]
pub struct Engine {
    /// 词的宽度
    words: HashMap<(u64, String), Widths>,
    /// 顶层内容的排版结果。键里有内容的地址，值里留着内容，地址就不会被重用
    boxes: HashMap<(usize, u64), (Rc<Node>, Rc<BlockBox>)>,
    styles: HashMap<Option<String>, Rc<(Para, Run)>>,
}

struct Token {
    start: usize,
    n: usize,
    text: String,
    look: Look,
    cjk: bool,
    kind: Tk,
    w: f32,
    xs: Vec<f32>,
}
#[derive(PartialEq, Clone)]
enum Tk {
    Word,
    Space,
    Tab,
    Break(bool),
    Image(String, f32, f32),
    Tag,
    /// 浮动图片、隐藏的域：不占位置
    Empty,
}

impl Engine {
    /// 样式、页面设置变了以后重来
    pub fn reset(&mut self) {
        self.boxes.clear();
        self.styles.clear();
    }
    pub fn style(&mut self, a: &DocAttrs, id: &Option<String>) -> Rc<(Para, Run)> {
        self.styles.entry(id.clone()).or_insert_with(|| Rc::new(a.effective(id.as_deref()))).clone()
    }

    fn measure(&mut self, fs: &FontSystem, font: Font, text: &str) -> Widths {
        let mut h = DefaultHasher::new();
        (font.kind, font.size.to_bits(), font.weight, font.italic).hash(&mut h);
        let key = (h.finish(), text.to_string());
        if let Some(w) = self.words.get(&key) {
            return w.clone();
        }
        if self.words.len() > 200_000 {
            self.words.clear();
        }
        let n = text.chars().count();
        let mut xs = vec![0.0; n + 1];
        let mut end = 0.0f32;
        let at: HashMap<usize, usize> = text.char_indices().enumerate().map(|(i, (b, _))| (b, i)).collect();
        fs.clusters(font, text, TextDirection::Ltr, |c| {
            let (a, b) = (at.get(&c.range.start).copied().unwrap_or(0), at.get(&c.range.end).copied().unwrap_or(n));
            for i in a..b {
                xs[i] = c.x + c.width * (i - a) as f32 / (b - a) as f32;
            }
            end = end.max(c.x + c.width);
        });
        xs[n] = end;
        let w = Rc::new((end, xs));
        self.words.insert(key, w.clone());
        w
    }

    fn tokens(&mut self, fs: &FontSystem, a: &DocAttrs, us: &[Unit], base: &Run) -> Vec<Token> {
        let mut out: Vec<Token> = vec![];
        let mut looks: Vec<(Rc<Vec<Mark>>, Look)> = vec![];
        for (i, u) in us.iter().enumerate() {
            if looks.last().is_none_or(|l| !Rc::ptr_eq(&l.0, &u.marks) && l.0 != u.marks) {
                let mut r = base.clone();
                for m in u.marks.iter().filter(|m| m.kind == "cs") {
                    if let Some(s) = m.attrs.get("v").and_then(Value::as_str).and_then(|s| a.style(s)) {
                        r.merge(&s.r);
                    }
                }
                r.merge(&Run::from_marks(&u.marks));
                let mut l = Look::new(&r);
                if u.marks.iter().any(|m| m.kind == "link") {
                    (l.u, l.color) = (true, LINK);
                }
                if u.marks.iter().any(|m| m.kind == "wrap" && m.attrs.get("kind").and_then(Value::as_str) == Some("ins")) {
                    l.u = true;
                }
                looks.push((u.marks.clone(), l));
            }
            let look = looks[looks.len() - 1].1.clone();
            let token = |kind, text: String, cjk, look| Some(Token { start: i, n: 1, text, look, cjk, kind, w: 0.0, xs: vec![] });
            let new = match &u.t {
                Ut::Ch('\t') => token(Tk::Tab, String::new(), false, look),
                Ut::Ch('\n') => token(Tk::Break(false), String::new(), false, look),
                Ut::Ch(' ') => token(Tk::Space, " ".into(), false, look),
                Ut::Ch(c) => {
                    let cjk = is_cjk(*c) || wide_mark(*c);
                    match out.last_mut() {
                        Some(t) if !cjk && t.kind == Tk::Word && !t.cjk && t.look == look && !t.text.ends_with(['-', '/']) => {
                            t.text.push(*c);
                            t.n += 1;
                            None
                        }
                        _ => token(Tk::Word, c.to_string(), cjk, look),
                    }
                }
                Ut::Atom(n) => match n.kind.as_str() {
                    "br" => token(Tk::Break(n.attrs.get("page").and_then(Value::as_bool) == Some(true)), String::new(), false, look),
                    "image" if n.attrs.contains_key("fl") => token(Tk::Empty, String::new(), false, look),
                    "image" => {
                        let (w, h) = (n.num("w").unwrap_or(60.0) as f32 * PX, n.num("h").unwrap_or(40.0) as f32 * PX);
                        token(Tk::Image(n.str("src").unwrap_or("").into(), w.max(4.0), h.max(4.0)), String::new(), false, look)
                    }
                    _ => {
                        let (text, label) = (n.str("text").unwrap_or(""), n.str("label").unwrap_or(""));
                        if text.is_empty() && (label.is_empty() || label.starts_with('域')) {
                            token(Tk::Empty, String::new(), false, look)
                        } else if matches!(label, "脚注" | "批注") {
                            let l = Look { size: look.size * 0.65, va: 1, color: LINK, ..look };
                            token(Tk::Tag, if label == "脚注" { "注".into() } else { text.into() }, true, l)
                        } else {
                            let l = Look { s: look.s || label == "删除的文字", ..look };
                            token(Tk::Tag, if text.is_empty() { format!("[{label}]") } else { text.into() }, true, l)
                        }
                    }
                },
            };
            out.extend(new);
        }
        for t in &mut out {
            match &t.kind {
                Tk::Word | Tk::Space => {
                    let w = self.measure(fs, t.look.font(t.cjk), &t.text);
                    (t.w, t.xs) = (w.0, w.1.clone());
                }
                Tk::Tag => {
                    let w = self.mixed(fs, &t.look, &t.text).last().map_or(0.0, |s| s.x + s.w);
                    (t.w, t.xs) = (w, vec![0.0, w]);
                }
                Tk::Image(_, w, _) => (t.w, t.xs) = (*w, vec![0.0, *w]),
                _ => t.xs = vec![0.0, 0.0],
            }
        }
        out
    }

    /// 一小段中英混排的文字，不换行
    fn mixed(&mut self, fs: &FontSystem, look: &Look, text: &str) -> Vec<Seg> {
        let (mut out, mut x): (Vec<Seg>, f32) = (vec![], 0.0);
        let mut run = String::new();
        let mut was = false;
        for c in text.chars().map(Some).chain([None]) {
            let cjk = c.is_some_and(|c| is_cjk(c) || wide_mark(c));
            if !run.is_empty() && (c.is_none() || cjk != was) {
                let font = look.font(was);
                let w = self.measure(fs, font, &run).0;
                out.push(Seg { x, w, g: glyphs(look, font, std::mem::take(&mut run)) });
                x += w;
            }
            was = cjk;
            run.extend(c);
        }
        out
    }

    fn para(&mut self, fs: &FontSystem, a: &DocAttrs, n: &Node, width: f32, label: &Label) -> ParaBox {
        let own = n.para();
        let st = self.style(a, &own.style);
        let mut p = st.0.clone();
        p.merge(&own);
        let us = units(n);
        let base_pt = st.1.size.unwrap_or(10.0) as f32;
        let em = base_pt * PX;
        let mut left = p.left.unwrap_or(0.0) as f32 * PX;
        let mut first = match (p.first_ch, p.first) {
            (Some(c), _) => c as f32 * em,
            (_, Some(f)) => f as f32 * PX,
            _ => 0.0,
        };
        let mut hang = 0.0;
        if !label.text.is_empty() || label.left.is_some() || label.first.is_some() {
            let from = if own.num.is_none() { st.0.clone() } else { Para::default() };
            if let Some(l) = own.left.or(from.left).or(label.left) {
                left = l as f32 * PX;
            }
            if own.first_ch.is_none() && let Some(f) = own.first.or(from.first).or(label.first) {
                first = f as f32 * PX;
                hang = (-first).max(0.0);
            }
        }
        let right = p.right.unwrap_or(0.0) as f32 * PX;
        let room = (width - left - right).max(em);

        // 行高：有文档网格时取网格的整数倍，否则按字号的倍数
        let cjk = us.iter().any(|u| matches!(u.t, Ut::Ch(c) if is_cjk(c)));
        let k = if cjk { 1.3 } else { 1.15 };
        let mut toks = self.tokens(fs, a, &us, &st.1);
        let max = toks.iter().filter(|t| t.look.va == 0 && matches!(t.kind, Tk::Word | Tk::Space)).fold(0.0f32, |m, t| m.max(t.look.size));
        let max = if max == 0.0 { em } else { max };
        let line = p.line.unwrap_or(1.0) as f32;
        let fixed = p.line_pt.map(|l| l as f32 * PX).or_else(|| {
            let g = a.page.grid.filter(|g| *g > 0.0)? as f32 * PX;
            Some((max * k / g - 0.01).ceil() * g * line)
        });
        let height = |size: f32| fixed.unwrap_or(size.max(em) * k * line);

        let mut out = ParaBox { pbb: p.pbb == Some(true), ..Default::default() };
        let before = p.before.unwrap_or(0.0) as f32 * PX;
        let mut y = before;
        let mut lead: Vec<Seg> = vec![];
        let mut indent = first;
        if !label.text.is_empty() {
            lead = self.mixed(fs, &Look::new(&st.1), &label.text);
            let w = lead.last().map_or(0.0, |s| s.x + s.w);
            for s in &mut lead {
                s.x += left + first;
            }
            indent = first + w.max(hang) + if hang > 0.0 && w <= hang { 0.0 } else { 0.3 * em };
        }

        // 分行
        let mut i = 0;
        while i < toks.len() || out.lines.is_empty() || out.lines.last().is_some_and(|l| l.pb || l.end < us.len()) || ends_with_break(&us, &out) {
            let ind = if out.lines.is_empty() { indent } else { 0.0 };
            let avail = room - ind;
            let (from, mut w, mut brk, mut j) = (i, 0.0f32, None, i);
            let (mut hard, mut pb) = (false, false);
            while j < toks.len() {
                if j > from && can_break(&toks[j - 1], &toks[j]) {
                    brk = Some(j);
                }
                match toks[j].kind {
                    Tk::Break(page) => {
                        (hard, pb) = (true, page);
                        j += 1;
                        break;
                    }
                    Tk::Tab => {
                        let at = w + ind;
                        let step = 21.0 * PX;
                        toks[j].w = ((at / step + 0.01).floor() + 1.0) * step - at;
                        toks[j].xs = vec![0.0, toks[j].w];
                    }
                    _ => {}
                }
                // 行末空格可以超出版心
                if toks[j].kind != Tk::Space && w + toks[j].w > avail + 0.5 && (j > from || toks[j].n > 1) {
                    if let Some(b) = brk {
                        j = b;
                    } else if toks[j].n > 1 && j == from {
                        // 一个词比一行还长，从中间断开
                        let cut = toks[j].xs.iter().rposition(|x| *x <= avail).unwrap_or(1).clamp(1, toks[j].n - 1);
                        let t = &toks[j];
                        let (h, r): (String, String) = (t.text.chars().take(cut).collect(), t.text.chars().skip(cut).collect());
                        let (start, n, look, cjk) = (t.start, t.n, t.look.clone(), t.cjk);
                        let (wa, wb) = (self.measure(fs, look.font(cjk), &h), self.measure(fs, look.font(cjk), &r));
                        toks[j] = Token { start, n: cut, text: h, look: look.clone(), cjk, kind: Tk::Word, w: wa.0, xs: wa.1.clone() };
                        toks.insert(j + 1, Token { start: start + cut, n: n - cut, text: r, look, cjk, kind: Tk::Word, w: wb.0, xs: wb.1.clone() });
                        j += 1;
                    }
                    break;
                }
                w += toks[j].w;
                j += 1;
            }
            let last = j >= toks.len() || hard;
            let row = &toks[from..j];
            // 对齐时不算行末空格
            let solid = row.iter().rposition(|t| !matches!(t.kind, Tk::Space | Tk::Break(_))).map_or(0, |i| i + 1);
            let used: f32 = row[..solid].iter().map(|t| t.w).sum();
            let spare = (avail - used).max(0.0);
            let gaps = (1..solid).filter(|g| stretch(&row[g - 1], &row[*g])).count();
            let (mut x, mut add) = (left + ind, 0.0);
            match p.align.as_deref() {
                Some("center") => x += spare / 2.0,
                Some("right") => x += spare,
                Some("justify" | "both") if !last && gaps > 0 => add = spare / gaps as f32,
                _ => {}
            }
            let start = row.first().map_or(us.len(), |t| t.start);
            let mut l = Line { y, start, end: start, xs: vec![x], pb, ..Default::default() };
            if out.lines.is_empty() {
                let shift = x - left - ind;
                l.segs = lead.drain(..).map(|mut s| { s.x += shift; s }).collect();
            }
            let (mut size, mut img) = (0.0f32, 0.0f32);
            for (k, t) in row.iter().enumerate() {
                if k > 0 && k < solid && stretch(&row[k - 1], t) {
                    x += add;
                    if let Some(e) = l.xs.last_mut() { *e = x; }
                }
                let g = match &t.kind {
                    Tk::Word | Tk::Space => {
                        if t.look.va == 0 { size = size.max(t.look.size); }
                        Some(glyphs(&t.look, t.look.font(t.cjk), t.text.clone()))
                    }
                    Tk::Tab => t.look.u.then_some(glyphs(&t.look, t.look.font(false), String::new())),
                    Tk::Image(src, w, h) => { img = img.max(*h); Some(Glyphs::Image { src: src.clone(), w: *w, h: *h }) }
                    Tk::Tag => {
                        for mut s in self.mixed(fs, &t.look, &t.text) { s.x += x; l.segs.push(s); }
                        None
                    }
                    _ => None,
                };
                if let Some(g) = g { l.segs.push(Seg { x, w: t.w, g }); }
                l.xs.extend(t.xs[1..].iter().map(|d| x + d));
                x += t.w;
                l.end = t.start + t.n;
            }
            let size = if size == 0.0 { em } else { size };
            l.h = height(size);
            l.base = l.h / 2.0 + 0.36 * size;
            l.size = size;
            if img > 0.0 {
                let below = l.h - l.base;
                // 固定行距只管文字，图片会把行撑开
                l.h = l.h.max(img + below);
                l.base = l.h - below;
            }
            y += l.h;
            out.lines.push(l);
            i = j;
            if i >= toks.len() && !hard { break; }
        }
        for u in &us {
            if let Ut::Atom(n) = &u.t && let Some(f) = n.attrs.get("fl").and_then(Value::as_array) {
                let g = |i: usize| f.get(i).and_then(Value::as_f64).unwrap_or(0.0) as f32 * PX;
                out.floats.push((g(0), before + g(1), n.num("w").unwrap_or(0.0) as f32 * PX, n.num("h").unwrap_or(0.0) as f32 * PX, n.str("src").unwrap_or("").into()));
            }
        }
        out.h = y + p.after.unwrap_or(0.0) as f32 * PX;
        out
    }

    fn block(&mut self, fs: &FontSystem, a: &DocAttrs, n: &Node, width: f32, labels: &mut std::slice::Iter<Label>) -> BlockBox {
        match n.kind.as_str() {
            "para" => {
                let l = labels.next().cloned().unwrap_or_default();
                BlockBox::Para(Rc::new(self.para(fs, a, n, width, &l)))
            }
            "group" => BlockBox::Group(n.content.iter().map(|c| Rc::new(self.block(fs, a, c, width, labels))).collect()),
            "sect" => BlockBox::Sect,
            "table" => BlockBox::Table(self.table(fs, a, n, width, labels)),
            "toc" => {
                let (mut y, mut rows) = (0.0, vec![]);
                if let Some(t) = n.str("title").filter(|t| !t.is_empty()) {
                    rows.push(TocRow { y, h: 32.0, x: 0.0, text: t.into(), page: None });
                    y += 32.0;
                }
                for i in n.attrs.get("items").and_then(Value::as_array).into_iter().flatten() {
                    let x = (i[0].as_f64().unwrap_or(1.0) - 1.0) as f32 * 21.0 * PX;
                    let page = i[2].as_str().map(str::to_string).unwrap_or_else(|| i[2].to_string());
                    rows.push(TocRow { y, h: 24.0, x, text: i[1].as_str().unwrap_or("").into(), page: Some(page) });
                    y += 24.0;
                }
                BlockBox::Toc { h: y, rows }
            }
            _ => {
                let t = n.str("text").filter(|t| !t.is_empty()).unwrap_or("（特殊内容，保存时原样保留）");
                let mut p = Node::new("para", serde_json::json!({"left": 6, "right": 6, "before": 3, "after": 3, "firstCh": 0, "line": 1.2}), vec![]);
                let marks = Run { size: Some(10.5), ..Default::default() }.marks();
                p.content = vec![Node::text(t, marks)];
                BlockBox::Raw(Rc::new(self.para(fs, a, &p, width, &Label::default())))
            }
        }
    }

    fn table(&mut self, fs: &FontSystem, a: &DocAttrs, n: &Node, width: f32, labels: &mut std::slice::Iter<Label>) -> TableBox {
        // 先排出每个单元格占哪几行哪几列
        let int = |c: &Node, k: &str| c.num(k).unwrap_or(1.0).max(1.0) as usize;
        let mut busy: Vec<usize> = vec![];
        let mut at: Vec<(usize, usize, usize, usize, usize)> = vec![];
        for (r, row) in n.content.iter().enumerate() {
            let mut c = 0;
            for (i, cell) in row.content.iter().enumerate() {
                while busy.get(c).is_some_and(|b| *b > r) { c += 1; }
                let (cs, rs) = (int(cell, "colspan"), int(cell, "rowspan").min(n.content.len() - r));
                if busy.len() < c + cs { busy.resize(c + cs, 0); }
                busy[c..c + cs].fill(r + rs);
                at.push((r, i, c, cs, rs));
                c += cs;
            }
        }
        let cols = busy.len().max(1);
        let mut widths = vec![0.0f32; cols];
        for (r, i, c, cs, _) in &at {
            if let Some(w) = n.content[*r].content[*i].attrs.get("colwidth").and_then(Value::as_array).filter(|w| w.len() == *cs) {
                for (k, w) in w.iter().enumerate() {
                    if widths[c + k] == 0.0 { widths[c + k] = w.as_f64().unwrap_or(0.0) as f32; }
                }
            }
        }
        let known: f32 = widths.iter().sum();
        let missing = widths.iter().filter(|w| **w == 0.0).count();
        for w in widths.iter_mut().filter(|w| **w == 0.0) {
            *w = ((width - known) / missing as f32).max(24.0);
        }
        let xs: Vec<f32> = std::iter::once(0.0).chain(widths.iter().scan(0.0, |s, w| { *s += w; Some(*s) })).collect();
        let total = xs[cols];
        let x = match n.str("align") {
            Some("center") => (width - total) / 2.0,
            Some("right") => width - total,
            _ => 0.0,
        };
        let bd: Vec<char> = n.str("bd").unwrap_or("111111").chars().collect();
        let on = |i: usize| bd.get(i) == Some(&'1');
        let nrows = n.content.len();
        let mut cells = vec![];
        let mut natural = vec![];
        for &(r, i, c, cs, rs) in &at {
            let cell = &n.content[r].content[i];
            let w = xs[c + cs] - xs[c];
            let (mut h, mut blocks) = (0.0, vec![]);
            for b in &cell.content {
                let b = Rc::new(self.block(fs, a, b, (w - 2.0 * PAD - 1.0).max(8.0), labels));
                let bh = b.height();
                blocks.push((h, b));
                h += bh;
            }
            let own: Vec<char> = cell.str("bd").unwrap_or("").chars().collect();
            let outer = [r == 0, c + cs == cols, r + rs == nrows, c == 0];
            let edges = std::array::from_fn(|k| match own.get(k) {
                Some('1') => true,
                Some('0') => false,
                _ if outer[k] => on(k),
                _ => on(if k % 2 == 0 { 4 } else { 5 }),
            });
            natural.push(h + 1.0);
            cells.push(CellBox { r, i, x: xs[c], w, rs, dy: 0.0, bg: color(cell.str("bg")), edges, blocks });
        }
        let mut hs = vec![0.0f32; nrows];
        let mut exact = vec![false; nrows];
        for (r, row) in n.content.iter().enumerate() {
            hs[r] = row.num("ht").unwrap_or(0.0) as f32 * PX;
            exact[r] = hs[r] > 0.0 && row.attrs.get("hx").is_some_and(|v| v.as_bool() == Some(true) || v.as_i64() == Some(1));
        }
        for (c, h) in cells.iter().zip(&natural).filter(|(c, _)| c.rs == 1) {
            if !exact[c.r] { hs[c.r] = hs[c.r].max(*h); }
        }
        for (c, h) in cells.iter().zip(&natural).filter(|(c, _)| c.rs > 1) {
            let have: f32 = hs[c.r..c.r + c.rs].iter().sum();
            if *h > have { hs[c.r + c.rs - 1] += h - have; }
        }
        let mut y = 0.0;
        let rows: Vec<(f32, f32)> = hs.iter().map(|h| { let r = (y, *h); y += h; r }).collect();
        for (c, h) in cells.iter_mut().zip(&natural) {
            let have: f32 = hs[c.r..c.r + c.rs].iter().sum();
            c.dy = match n.content[c.r].content[c.i].str("va") {
                Some("center") => ((have - h) / 2.0).max(0.0),
                Some("bottom") => (have - h).max(0.0),
                _ => 0.0,
            };
        }
        // 被纵向合并跨过的行之间不能分页
        let mut breaks = vec![true; nrows];
        for c in &cells { breaks[c.r + 1..c.r + c.rs].fill(false); }
        TableBox { x, rows, breaks, cells, h: y }
    }

    /// 全文排版。只有变过的内容会重新分行。
    pub fn layout(&mut self, fs: &FontSystem, a: &DocAttrs, blocks: &[Rc<Node>]) -> Layout {
        let g = &a.page;
        let (w, ph) = (g.w as f32 * PX, g.h as f32 * PX);
        let margin = (g.left + g.gutter) as f32 * PX;
        let width = (w - margin - g.right as f32 * PX).max(40.0);
        let labels = labels(self, a, blocks);
        let old = std::mem::take(&mut self.boxes);
        let mut old = old;
        let mut boxes = Vec::with_capacity(blocks.len());
        for (n, l) in blocks.iter().zip(&labels) {
            let mut h = DefaultHasher::new();
            for l in l { (&l.text, l.left.map(f64::to_bits), l.first.map(f64::to_bits)).hash(&mut h); }
            let key = (Rc::as_ptr(n) as usize, h.finish());
            let hit = self.boxes.get(&key).map(|b| b.1.clone()).or_else(|| old.remove(&key).map(|b| b.1));
            let b = hit.unwrap_or_else(|| Rc::new(self.block(fs, a, n, width, &mut l.iter())));
            self.boxes.insert(key, (n.clone(), b.clone()));
            boxes.push(b);
        }
        let mut f = Flow {
            out: Layout { w, ph, pages: vec![Page { start: true, ..Default::default() }], ..Default::default() },
            x: margin, w: width, top: g.top as f32 * PX, limit: ph - g.bottom as f32 * PX,
            y: 0.0, fresh: true, pending: false, sec: 0, head: None,
            secs: blocks.iter().filter(|n| n.kind == "sect").map(|n| n.attrs.get("sec").cloned().and_then(|s| serde_json::from_value(s).ok()).unwrap_or_default()).chain([g.sec.clone()]).collect(),
        };
        f.y = f.top;
        let name = |n: &Node| n.str("style").and_then(|s| a.style(s)).map(|s| s.name.to_lowercase()).unwrap_or_default();
        for (i, (n, b)) in blocks.iter().zip(&boxes).enumerate() {
            let style = if n.kind == "para" { name(n) } else { String::new() };
            let (first, mark) = (f.fresh, f.mark());
            let at = f.walk(b, &mut vec![i]);
            f.out.block_page.push(at);
            if style == "heading 1" && !n.plain().trim().is_empty() {
                let l = labels[i].first().map(|l| l.text.clone()).unwrap_or_default();
                let page = f.out.pages.len() - 1;
                f.out.pages[page].heads.push((i, l, n.plain().trim().to_string()));
            }
            // 连续几级标题一起移动；标题本来就在页首时不用管
            f.head = if style.starts_with("heading") && !first && f.out.pages.len() == mark.0 { f.head.take().or(Some((mark, i))) } else { None };
        }
        number_pages(&mut f.out.pages, &f.secs, g.even);
        f.out
    }
}

fn ends_with_break(us: &[Unit], p: &ParaBox) -> bool {
    p.lines.last().is_some_and(|l| l.end == us.len() && l.start < l.end)
        && match us.last().map(|u| &u.t) {
            Some(Ut::Ch('\n')) => true,
            Some(Ut::Atom(n)) => n.kind == "br",
            _ => false,
        }
}
fn glyphs(l: &Look, font: Font, text: String) -> Glyphs {
    let dy = match l.va { 1 => -l.size * 0.5, -1 => l.size * 0.25, _ => 0.0 };
    Glyphs::Text { font, text, color: l.color, hl: l.hl, u: l.u, s: l.s, dy }
}
fn can_break(a: &Token, b: &Token) -> bool {
    if b.kind == Tk::Space || matches!(b.kind, Tk::Break(_) | Tk::Empty) { return false; }
    if a.kind != Tk::Word || b.kind != Tk::Word { return true; }
    let (x, y) = (a.text.chars().last().unwrap_or(' '), b.text.chars().next().unwrap_or(' '));
    (a.cjk || b.cjk || matches!(x, '-' | '/')) && !no_end(x) && !no_start(y)
}
fn stretch(a: &Token, b: &Token) -> bool {
    a.kind == Tk::Space || (a.cjk || b.cjk) && b.kind != Tk::Space
}

/// 每个顶层内容里各段的自动编号，按出现的顺序
fn labels(e: &mut Engine, a: &DocAttrs, blocks: &[Rc<Node>]) -> Vec<Vec<Label>> {
    let nums: HashMap<i64, &Num> = a.nums.iter().map(|n| (n.id, n)).collect();
    let mut counts: HashMap<&str, Vec<i64>> = HashMap::new();
    let mut one = |n: &Node| -> Label {
        let (style, num, lvl) = (n.str("style").map(str::to_string), n.num("num").map(|v| v as i64), n.num("lvl").map(|v| v as i64));
        let st = e.style(a, &style);
        let Some(num) = num.or(st.0.num).and_then(|i| nums.get(&i)) else { return Label::default() };
        let lvl = lvl.or(st.0.lvl).unwrap_or(0).clamp(0, 8) as usize;
        let Some(l) = num.levels.get(lvl) else { return Label::default() };
        let c = counts.entry(&num.group).or_default();
        while c.len() <= lvl {
            let s = num.levels.get(c.len()).map_or(1, |l| l.start);
            c.push(if c.len() == lvl { s - 1 } else { s });
        }
        c[lvl] += 1;
        c.truncate(lvl + 1);
        let mut text = String::new();
        if l.fmt == "bullet" {
            text = l.text.chars().map(|c| match c {
                '\u{f06e}' | '\u{f0a7}' => '■', '\u{f075}' => '◆', '\u{f0d8}' => '➢', '\u{f0fc}' => '✓', '\u{f0e8}' => '➔',
                '\u{e000}'..='\u{f8ff}' => '●', c => c,
            }).collect();
        } else {
            let mut it = l.text.chars().peekable();
            while let Some(ch) = it.next() {
                match it.peek().and_then(|d| d.to_digit(10)).filter(|_| ch == '%') {
                    Some(d) => {
                        it.next();
                        let i = (d as usize).saturating_sub(1);
                        if let Some(u) = num.levels.get(i) {
                            text += &number(c.get(i).copied().unwrap_or(u.start), if l.lgl && u.fmt != "decimalZero" { "decimal" } else { &u.fmt });
                        }
                    }
                    None => text.push(ch),
                }
            }
        }
        Label { text, left: l.left, first: l.first }
    };
    blocks.iter().map(|n| {
        let mut v = vec![];
        paras(n, &mut |p| v.push(one(p)));
        v
    }).collect()
}
/// 依次访问每个可编辑的段落，顺序与排版时相同
pub fn paras<'a>(n: &'a Node, f: &mut impl FnMut(&'a Node)) {
    match n.kind.as_str() {
        "para" => f(n),
        "group" | "table" | "row" | "cell" => n.content.iter().for_each(|c| paras(c, f)),
        _ => {}
    }
}

// ======== 分页 ========
/// (页数, 这一页已有几项, 已有几个段落, 当前高度)
type Spot = (usize, usize, usize, f32);
struct Flow {
    out: Layout,
    x: f32,
    w: f32,
    top: f32,
    limit: f32,
    /// 当前页里已经排到的高度
    y: f32,
    /// 当前页还没有内容
    fresh: bool,
    pending: bool,
    secs: Vec<Section>,
    sec: usize,
    /// 紧挨在前面的标题：不让它单独留在页底
    head: Option<(Spot, usize)>,
}

impl Flow {
    fn mark(&self) -> Spot {
        (self.out.pages.len(), self.out.pages[self.out.pages.len() - 1].items.len(), self.out.leaves.len(), self.y)
    }
    fn abs(&self) -> f32 {
        self.out.page_top(self.out.pages.len() - 1)
    }
    fn new_page(&mut self) {
        let start = self.out.pages.last().is_some_and(|p| p.sec != self.sec);
        self.out.pages.push(Page { sec: self.sec, start, ..Default::default() });
        self.y = self.top;
        self.fresh = true;
    }
    /// 换页。keep：前面紧挨着的标题一起带走
    fn cut(&mut self, keep: bool) {
        let head = self.head.take().filter(|_| keep);
        let from = self.abs();
        self.new_page();
        let Some(((pages, items, leaves, y0), block)) = head else { return };
        if pages != self.out.pages.len() - 1 { return; }
        let dy = self.abs() - from + self.top - y0;
        let moved = self.out.pages[pages - 1].items.split_off(items);
        let new_top = self.abs();
        let mut bottom = self.top;
        for l in &mut self.out.leaves[leaves..] {
            l.ys.iter_mut().for_each(|y| *y += dy);
            bottom = bottom.max(l.ys[0] - new_top - l.pb.lines[0].y + l.pb.h);
        }
        for mut m in moved {
            match &mut m {
                Item::Raw { y, .. } | Item::Fill { y, .. } | Item::Edge { y, .. } | Item::Toc { y, .. } | Item::Image { y, .. } => *y += dy,
                Item::Line { .. } => {}
            }
            self.out.pages[pages].items.push(m);
        }
        // 一起搬走的一级标题，章名也跟过去
        let (stay, go) = std::mem::take(&mut self.out.pages[pages - 1].heads).into_iter().partition(|h| h.0 < block);
        (self.out.pages[pages - 1].heads, self.out.pages[pages].heads) = (stay, go);
        for p in self.out.block_page.iter_mut().skip(block) { *p = pages; }
        self.y = bottom;
        self.fresh = false;
    }
    fn push(&mut self, i: Item) {
        if let Some(p) = self.out.pages.last_mut() { p.items.push(i); }
    }

    /// 返回这块内容从哪一页开始
    fn walk(&mut self, b: &BlockBox, path: &mut Vec<usize>) -> usize {
        if let BlockBox::Group(list) = b {
            let mut at = None;
            for (i, c) in list.iter().enumerate() {
                path.push(i);
                let p = self.walk(c, path);
                path.pop();
                at.get_or_insert(p);
                self.head = None;
            }
            return at.unwrap_or(self.out.pages.len() - 1);
        }
        if matches!(b, BlockBox::Sect) {
            self.sec += 1;
            let Some(next) = self.secs.get(self.sec) else { return self.out.pages.len() - 1 };
            if next.kind != "continuous" {
                self.pending = true;
            } else if self.fresh && let Some(p) = self.out.pages.last_mut() {
                p.start |= p.sec != self.sec;
                p.sec = self.sec;
            }
            return self.out.pages.len() - 1;
        }
        let pbb = matches!(b, BlockBox::Para(p) if p.pbb);
        if std::mem::take(&mut self.pending) || pbb {
            if self.fresh {
                // 上一页空着时直接用它，但节要跟上
                let sec = self.sec;
                if let Some(p) = self.out.pages.last_mut() { p.start |= p.sec != sec; p.sec = sec; }
            } else {
                self.cut(false);
            }
        }
        match b {
            BlockBox::Para(p) => self.para(p, path),
            BlockBox::Raw(p) => {
                if self.y + p.h > self.limit + 1.0 && !self.fresh { self.cut(true); }
                let at = self.out.pages.len() - 1;
                let (x, y) = (self.x, self.abs() + self.y);
                self.raw(p, x, y, self.w);
                self.y += p.h;
                self.fresh = false;
                at
            }
            BlockBox::Toc { rows, .. } => {
                let mut at = None;
                for r in rows {
                    if self.y + r.h > self.limit + 1.0 && !self.fresh { self.cut(false); }
                    at.get_or_insert(self.out.pages.len() - 1);
                    let (x, y, w) = (self.x, self.abs() + self.y, self.w);
                    self.push(Item::Toc { x, y, w, row: r.clone() });
                    self.y += r.h;
                    self.fresh = false;
                }
                at.unwrap_or(self.out.pages.len() - 1)
            }
            BlockBox::Table(t) => self.table(t, path),
            _ => self.out.pages.len() - 1,
        }
    }

    fn para(&mut self, p: &Rc<ParaBox>, path: &[usize]) -> usize {
        // 行里的文字能放下就算放下，行距留白可以超出版心
        let need = |l: &Line| l.y + (l.h + 1.2 * l.size) / 2.0;
        if !self.fresh && self.y + p.h > self.limit + 1.0 && p.lines.first().is_some_and(|l| self.y + need(l) > self.limit + 1.0) {
            self.cut(true);
        }
        let at = self.out.pages.len() - 1;
        let whole = self.y + p.h <= self.limit + 1.0;
        let leaf = self.out.leaves.len();
        let mut ys = Vec::with_capacity(p.lines.len());
        let mut origin = self.y;
        let head = self.head.take();
        let (px, py) = (self.x, self.abs() + self.y);
        for (fx, fy, w, h, src) in &p.floats {
            self.push(Item::Image { x: px + fx, y: py + fy, w: *w, h: *h, src: src.clone() });
        }
        let n = p.lines.len();
        for (i, l) in p.lines.iter().enumerate() {
            if i > 0 && (p.lines[i - 1].pb || !whole && !self.fresh && origin + need(l) > self.limit + 1.0) {
                // 段落以分页符结尾时，最后的空行不单独占一页，由下一段换页
                if p.lines[i - 1].pb && i == n - 1 && l.start == l.end {
                    self.pending = true;
                } else {
                    self.new_page();
                    origin = self.y - l.y;
                }
            }
            ys.push(self.abs() + origin + l.y);
            self.push(Item::Line { leaf, line: i });
            self.fresh = false;
        }
        self.head = head.filter(|_| self.out.pages.len() - 1 == at);
        self.out.leaves.push(Leaf { path: path.to_vec(), pb: p.clone(), x: self.x, ys });
        self.y = origin + p.h;
        at
    }

    fn table(&mut self, t: &TableBox, path: &mut Vec<usize>) -> usize {
        let mut at = None;
        let mut r = 0;
        while r < t.rows.len() {
            let mut e = r + 1;
            while e < t.rows.len() && !t.breaks[e] { e += 1; }
            let (y0, h) = (t.rows[r].0, t.rows[e - 1].0 + t.rows[e - 1].1 - t.rows[r].0);
            if self.y + h > self.limit + 1.0 && !self.fresh { self.cut(r == 0); }
            at.get_or_insert(self.out.pages.len() - 1);
            let top = self.abs() + self.y - y0;
            self.cells(t, r..e, self.x + t.x, top, path);
            self.y += h;
            self.fresh = false;
            r = e;
        }
        at.unwrap_or(self.out.pages.len() - 1)
    }

    /// 画一段连续的行，不分页
    fn cells(&mut self, t: &TableBox, rows: std::ops::Range<usize>, x: f32, top: f32, path: &mut Vec<usize>) {
        let mut lines = vec![];
        for c in t.cells.iter().filter(|c| rows.contains(&c.r)) {
            let (y, last) = (top + t.rows[c.r].0, t.rows[(c.r + c.rs - 1).min(t.rows.len() - 1)]);
            let h = top + last.0 + last.1 - y;
            let cx = x + c.x;
            if let Some(color) = c.bg { self.push(Item::Fill { x: cx, y, w: c.w, h, color }); }
            path.extend([c.r, c.i]);
            for (i, (by, b)) in c.blocks.iter().enumerate() {
                path.push(i);
                self.fixed(b, cx + PAD + 0.5, y + c.dy + by + 0.5, c.w - 2.0 * PAD - 1.0, path);
                path.pop();
            }
            path.truncate(path.len() - 2);
            let [a, b, d, e] = c.edges;
            lines.push(Item::Edge { x: cx, y, w: c.w + 1.0, h: 1.0, black: a });
            lines.push(Item::Edge { x: cx + c.w, y, w: 1.0, h: h + 1.0, black: b });
            lines.push(Item::Edge { x: cx, y: y + h, w: c.w + 1.0, h: 1.0, black: d });
            lines.push(Item::Edge { x: cx, y, w: 1.0, h: h + 1.0, black: e });
        }
        // 黑线盖在参考线上
        lines.sort_by_key(|l| matches!(l, Item::Edge { black: true, .. }));
        lines.into_iter().for_each(|l| self.push(l));
    }
    fn fixed(&mut self, b: &BlockBox, x: f32, y: f32, w: f32, path: &mut Vec<usize>) {
        match b {
            BlockBox::Para(p) => {
                let leaf = self.out.leaves.len();
                for (fx, fy, w, h, src) in &p.floats { self.push(Item::Image { x: x + fx, y: y + fy, w: *w, h: *h, src: src.clone() }); }
                (0..p.lines.len()).for_each(|line| self.push(Item::Line { leaf, line }));
                self.out.leaves.push(Leaf { path: path.clone(), pb: p.clone(), x, ys: p.lines.iter().map(|l| y + l.y).collect() });
            }
            BlockBox::Raw(p) => self.raw(p, x, y, w),
            BlockBox::Table(t) => self.cells(t, 0..t.rows.len(), x + t.x, y, path),
            BlockBox::Toc { rows, .. } => rows.iter().for_each(|r| self.push(Item::Toc { x, y: y + r.y, w, row: r.clone() })),
            BlockBox::Group(l) => {
                let mut dy = 0.0;
                for (i, b) in l.iter().enumerate() {
                    path.push(i);
                    self.fixed(b, x, y + dy, w, path);
                    path.pop();
                    dy += b.height();
                }
            }
            BlockBox::Sect => {}
        }
    }
    fn raw(&mut self, p: &Rc<ParaBox>, x: f32, y: f32, w: f32) {
        self.push(Item::Fill { x, y, w, h: p.h, color: Color::hex(0xf4f4f5) });
        for (line, l) in p.lines.iter().enumerate() { self.push(Item::Raw { pb: p.clone(), line, x, y: y + l.y }); }
    }
}

fn number_pages(pages: &mut [Page], secs: &[Section], even: bool) {
    let (mut n, total) = (0i64, pages.len());
    let mut chapter = (String::new(), String::new());
    let none = Section::default();
    for p in pages {
        let s = secs.get(p.sec).unwrap_or(&none);
        n = s.start.filter(|_| p.start).unwrap_or(n + 1);
        if p.start && s.start.is_none() && (s.kind == "oddPage" && n % 2 == 0 || s.kind == "evenPage" && n % 2 != 0) { n += 1; }
        p.label = if s.fmt == "numberInDash" { format!("- {n} -") } else { number(n, &s.fmt) };
        let pick = |h: Option<&(usize, String, String)>| h.map(|h| (h.1.clone(), h.2.clone()));
        let here = pick(p.heads.first()).unwrap_or_else(|| chapter.clone());
        chapter = pick(p.heads.last()).unwrap_or(chapter);
        let i = if p.start && s.first { 2 } else if even && n % 2 == 0 { 1 } else { 0 };
        let fill = |t: &str| {
            let mut o = String::new();
            for c in t.chars() {
                match c {
                    F_PAGE => o += &p.label,
                    F_PAGES => o += &total.to_string(),
                    F_CHAPTER_NUM => o += &here.0,
                    F_CHAPTER => o += &here.1,
                    c => o.push(c),
                }
            }
            o
        };
        (p.head, p.foot) = (fill(&s.hd[i]), fill(&s.ft[i]));
    }
}
