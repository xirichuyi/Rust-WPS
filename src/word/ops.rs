//! AI 编辑文档的指令集，以及给 AI 看的文档描述。
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

use super::Word;
use super::model::*;
use super::read::push_text;

type Res<T> = Result<T, String>;

#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
pub struct TextProps {
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub underline: Option<bool>,
    pub strike: Option<bool>,
    /// Points. Chinese sizes: 小二 18, 三号 16, 小三 15, 四号 14, 小四 12, 五号 10.5
    pub size: Option<f64>,
    /// Font for Latin letters and digits, e.g. "Times New Roman"
    pub font: Option<String>,
    /// Font for Chinese text, e.g. "宋体", "黑体", "仿宋", "楷体"
    pub chinese_font: Option<String>,
    /// "#RRGGBB"
    pub color: Option<String>,
    /// "#RRGGBB", or "" to remove
    pub highlight: Option<String>,
}

#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
pub struct ParaProps {
    /// left, center, right or justify
    pub align: Option<String>,
    /// First-line indent in characters; 2 is standard for Chinese body text, 0 removes it
    pub first_line_chars: Option<f64>,
    /// Left indent in points
    pub left_indent: Option<f64>,
    /// Right indent in points
    pub right_indent: Option<f64>,
    /// Points
    pub space_before: Option<f64>,
    /// Points
    pub space_after: Option<f64>,
    /// Multiple of single spacing, e.g. 1.5
    pub line_spacing: Option<f64>,
    /// Exact line height in points, e.g. 28 for Chinese official documents. Overrides line_spacing.
    pub line_exact: Option<f64>,
    pub page_break_before: Option<bool>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum List {
    Bullet,
    Number,
    None,
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Borders {
    All,
    None,
    Outer,
    /// Academic three-line table: rules above and below the table and under the header row
    ThreeLine,
}

#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
pub struct NewBlock {
    /// Paragraph text. Wrap words in ** for bold.
    pub text: String,
    /// Style name; body text if omitted
    pub style: Option<String>,
    /// ID of an existing paragraph whose style and formatting the new one copies
    pub like: Option<String>,
    pub list: Option<List>,
    /// Makes the block a table instead; the first row is the header
    pub table: Option<Vec<Vec<String>>>,
    /// Makes the block a page break instead
    pub page_break: bool,
}

/// Targets are block IDs shown in the document listing: "5" (a paragraph or a table), "5.2" (row 2 of table 5),
/// "5.2.3" (a cell), "5.2.3.1" (a paragraph in that cell), a range such as "3-8" or "5.2-4", or "all".
/// Formatting a table, row or cell formats every paragraph inside it.
#[derive(Deserialize, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum WordOp {
    /// Format text directly
    FormatText {
        targets: Vec<String>,
        /// Only format occurrences of this exact text inside the targets
        #[serde(default)]
        find: Option<String>,
        #[serde(flatten)]
        props: TextProps,
    },
    FormatParagraph {
        targets: Vec<String>,
        /// Paragraph style name from the style list, e.g. "heading 1"
        #[serde(default)]
        style: Option<String>,
        /// First remove direct paragraph and text formatting, so that the style shows through
        #[serde(default)]
        reset: bool,
        #[serde(default)]
        list: Option<List>,
        /// List nesting, 0 is the outermost
        #[serde(default)]
        list_level: Option<i64>,
        #[serde(flatten)]
        props: ParaProps,
    },
    /// Change a style definition. Affects every paragraph that uses it, except where direct formatting overrides it.
    DefineStyle {
        style: String,
        #[serde(default)]
        text: TextProps,
        #[serde(default)]
        paragraph: ParaProps,
    },
    /// Replace text and keep its formatting
    ReplaceText { targets: Vec<String>, find: String, replace: String },
    /// Rewrite a whole paragraph and keep its style and the formatting of its first character
    SetText { target: String, text: String },
    Insert {
        /// Insert after this block; "0" for the start of the document
        after: String,
        blocks: Vec<NewBlock>,
    },
    /// Delete blocks or table rows
    Delete { targets: Vec<String> },
    Move { targets: Vec<String>, after: String },
    FormatTable {
        target: String,
        #[serde(default)]
        borders: Option<Borders>,
        /// Fill of the first row, "#RRGGBB" or "" to remove
        #[serde(default)]
        header_fill: Option<String>,
        /// Table position on the page: left, center or right
        #[serde(default)]
        align: Option<String>,
        /// Centimetres, one per column
        #[serde(default)]
        column_widths: Option<Vec<f64>>,
        /// Repeat the first row on every page
        #[serde(default)]
        repeat_header: Option<bool>,
    },
    /// Insert table rows, formatted like the row they follow
    InsertRows { after: String, rows: Vec<Vec<String>> },
    PageSetup {
        /// A4, A3, B5, Letter or 16K
        #[serde(default)]
        size: Option<String>,
        #[serde(default)]
        landscape: Option<bool>,
        /// Centimetres: top, right, bottom, left
        #[serde(default)]
        margins: Option<[f64; 4]>,
        /// "" removes it
        #[serde(default)]
        header: Option<String>,
        #[serde(default)]
        footer: Option<String>,
        #[serde(default)]
        page_numbers: Option<bool>,
    },
}

const CM: f64 = 72.0 / 2.54;

fn color(c: &str) -> Res<Option<String>> {
    if c.is_empty() {
        return Ok(None);
    }
    let h = c.trim_start_matches('#');
    if h.len() == 6 && h.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(Some(format!("#{}", h.to_uppercase())))
    } else {
        Err(format!("invalid color {c:?}, use #RRGGBB"))
    }
}
fn between(v: Option<f64>, lo: f64, hi: f64, what: &str) -> Res<Option<f64>> {
    match v {
        Some(x) if !(lo..=hi).contains(&x) => Err(format!("{what} must be between {lo} and {hi}")),
        v => Ok(v),
    }
}
fn side(a: &Option<String>) -> Res<Option<String>> {
    match a.as_deref() {
        Some(v) if !["left", "center", "right", "justify"].contains(&v) => Err(format!("unknown align {v:?}")),
        _ => Ok(a.clone()),
    }
}

impl TextProps {
    fn run(&self) -> Res<Run> {
        Ok(Run {
            b: self.bold,
            i: self.italic,
            u: self.underline,
            s: self.strike,
            size: between(self.size, 1.0, 400.0, "size")?,
            ascii: self.font.clone().filter(|f| !f.is_empty()),
            ea: self.chinese_font.clone().filter(|f| !f.is_empty()),
            color: color(self.color.as_deref().unwrap_or(""))?,
            hl: color(self.highlight.as_deref().unwrap_or(""))?,
            va: None,
        })
    }
    fn apply(&self, marks: &[Mark]) -> Res<Vec<Mark>> {
        let set = self.run()?;
        let mut r = Run::from_marks(marks);
        r.merge(&set);
        if self.highlight.as_deref() == Some("") {
            r.hl = None;
        }
        if self.color.as_deref() == Some("") {
            r.color = None;
        }
        Ok(with_run(marks, &r))
    }
}

impl ParaProps {
    fn para(&self) -> Res<Para> {
        Ok(Para {
            align: side(&self.align)?,
            first_ch: between(self.first_line_chars, -20.0, 20.0, "first_line_chars")?,
            left: between(self.left_indent, 0.0, 500.0, "left_indent")?,
            right: between(self.right_indent, 0.0, 500.0, "right_indent")?,
            before: between(self.space_before, 0.0, 500.0, "space_before")?,
            after: between(self.space_after, 0.0, 500.0, "space_after")?,
            line: between(self.line_spacing.filter(|_| self.line_exact.is_none()), 0.5, 10.0, "line_spacing")?,
            line_pt: between(self.line_exact, 5.0, 200.0, "line_exact")?,
            pbb: self.page_break_before,
            ..Default::default()
        })
    }
}

/// 换掉格式标记，保留链接、修订和原始属性。顺序与前端 schema 一致。
fn with_run(marks: &[Mark], r: &Run) -> Vec<Mark> {
    let pick = |k: &[&str]| marks.iter().filter(|m| k.contains(&m.kind.as_str())).cloned().collect::<Vec<_>>();
    [pick(&["link", "wrap"]), r.marks(), pick(&["cs", "rpr"])].concat()
}

fn tag(n: &mut Node, id: &str) {
    for (i, c) in n.content.iter_mut().enumerate() {
        if c.kind == "text" || ["br", "raw", "image"].contains(&c.kind.as_str()) {
            continue;
        }
        let id = if id.is_empty() { (i + 1).to_string() } else { format!("{id}.{}", i + 1) };
        c.attrs.insert("_id".into(), json!(id));
        tag(c, &id);
    }
}

fn find<'n>(n: &'n mut Node, id: &str) -> Option<&'n mut Node> {
    if n.str("_id") == Some(id) {
        return Some(n);
    }
    n.content.iter_mut().find_map(|c| find(c, id))
}
/// 返回目标所在的父节点和位置。
fn locate<'n>(n: &'n mut Node, id: &str) -> Option<(&'n mut Node, usize)> {
    if let Some(i) = n.content.iter().position(|c| c.str("_id") == Some(id)) {
        return Some((n, i));
    }
    n.content.iter_mut().find_map(|c| locate(c, id))
}
fn missing(id: &str) -> String {
    format!("there is no block {id:?} (or it was deleted earlier in this call)")
}

fn expand(doc: &Node, targets: &[String]) -> Res<Vec<String>> {
    let mut out = vec![];
    for t in targets {
        let t = t.trim().trim_matches(['[', ']']);
        if t == "all" {
            out.extend(doc.content.iter().filter_map(|c| c.str("_id")).map(str::to_string));
        } else if let Some((a, b)) = t.split_once('-') {
            let (pre, from) = a.rsplit_once('.').map_or(("", a), |(p, f)| (p, f));
            let to = b.rsplit('.').next().unwrap_or(b);
            let (Ok(from), Ok(to)) = (from.trim().parse::<usize>(), to.trim().parse::<usize>()) else {
                return Err(format!("invalid range {t:?}"));
            };
            if from > to || to - from > 100_000 {
                return Err(format!("invalid range {t:?}"));
            }
            out.extend((from..=to).map(|i| if pre.is_empty() { i.to_string() } else { format!("{pre}.{i}") }));
        } else {
            out.push(t.to_string());
        }
    }
    if out.is_empty() { Err("no targets given".into()) } else { Ok(out) }
}

fn each_para(doc: &mut Node, targets: &[String], mut f: impl FnMut(&mut Node) -> Res<()>) -> Res<()> {
    for id in expand(doc, targets)? {
        let n = find(doc, &id).ok_or_else(|| missing(&id))?;
        let mut res = Ok(());
        n.walk_mut(&mut |n| {
            if n.kind == "para" && res.is_ok() {
                res = f(n);
            }
        });
        res?;
    }
    Ok(())
}

/// 展开成单个字符，非文字内容占一个位置。
fn explode(content: &[Node]) -> Vec<Node> {
    content
        .iter()
        .flat_map(|n| match &n.text {
            Some(t) => t.chars().map(|c| Node::text(c, n.marks.clone())).collect(),
            None => vec![n.clone()],
        })
        .collect()
}
fn implode(items: Vec<Node>) -> Vec<Node> {
    let mut out = vec![];
    for n in items {
        match &n.text {
            Some(t) => push_text(&mut out, t, &n.marks),
            None => out.push(n),
        }
    }
    out
}
fn matches(items: &[Node], find: &str) -> Vec<usize> {
    let hay: Vec<char> =
        items.iter().map(|n| n.text.as_ref().and_then(|t| t.chars().next()).unwrap_or('\u{fffc}')).collect();
    let pat: Vec<char> = find.chars().collect();
    let (mut out, mut i) = (vec![], 0);
    while !pat.is_empty() && i + pat.len() <= hay.len() {
        if hay[i..i + pat.len()] == pat[..] {
            out.push(i);
            i += pat.len();
        } else {
            i += 1;
        }
    }
    out
}

/// 解析 ** 加粗。
fn rich(text: &str, marks: &[Mark]) -> Vec<Node> {
    let mut out = vec![];
    let parts: Vec<&str> = text.split("**").collect();
    let paired = parts.len() % 2 == 1;
    for (i, p) in parts.iter().enumerate() {
        let mut m = marks.to_vec();
        if paired && i % 2 == 1 {
            let mut r = Run::from_marks(marks);
            r.b = Some(true);
            m = with_run(marks, &r);
        }
        push_text(&mut out, &if paired || i == 0 { p.to_string() } else { format!("**{p}") }, &m);
    }
    out
}

fn first_marks(p: &Node) -> Vec<Mark> {
    let m = p.content.iter().find(|n| n.text.is_some()).map(|n| n.marks.clone()).unwrap_or_default();
    m.into_iter().filter(|m| m.kind != "link" && m.kind != "wrap").collect()
}
fn blank_like(p: &Node) -> Node {
    let mut n = Node { kind: "para".into(), attrs: p.attrs.clone(), ..Default::default() };
    for k in ["_id", "k", "pre", "post"] {
        n.attrs.remove(k);
    }
    n
}

fn style_id(doc: &Node, name: &str) -> Res<Option<String>> {
    let a = doc_attrs(doc)?;
    let alias = match name.trim() {
        "正文" | "body" | "Body" | "body text" => "Normal".to_string(),
        "标题" => "Title".to_string(),
        n => match n.strip_prefix("标题").map(str::trim).and_then(|d| d.parse::<u8>().ok()) {
            Some(d) => format!("heading {d}"),
            None => n.to_string(),
        },
    };
    let s = a
        .styles
        .iter()
        .find(|s| s.kind == "paragraph" && (s.name.eq_ignore_ascii_case(&alias) || s.id == name))
        .ok_or_else(|| {
            let all: Vec<_> = a.styles.iter().filter(|s| s.kind == "paragraph" && !s.hidden).map(|s| s.name.as_str()).collect();
            format!("no style {name:?}. Available: {}", all.join(", "))
        })?;
    Ok(if s.default { None } else { Some(s.id.clone()) })
}

fn list_num(doc: &mut Node, kind: &str) -> Res<i64> {
    let a = doc_attrs(doc)?;
    let id = a.nums.iter().map(|n| n.id).max().unwrap_or(0) + 1;
    if let Some(l) = doc.attrs.entry("nums").or_insert(json!([])).as_array_mut() {
        l.push(json!(Num::create(id, kind)));
    }
    Ok(id)
}

fn table(rows: &[Vec<String>], width: f64) -> Res<Node> {
    let cols = rows.iter().map(Vec::len).max().unwrap_or(0);
    if cols == 0 || cols > 60 {
        return Err("a table needs 1 to 60 columns".into());
    }
    let px = (width / cols as f64 / 0.75).round();
    let make = |i: usize, r: &Vec<String>| {
        let cells = (0..cols)
            .map(|c| {
                let bold = if i == 0 && rows.len() > 1 { vec![Mark::new("b", json!({"v": true}))] } else { vec![] };
                let text = r.get(c).map_or("", String::as_str);
                let a = if i == 0 && rows.len() > 1 { json!({"align": "center"}) } else { json!({}) };
                let p = Node::new("para", a, rich(text, &bold));
                Node::new("cell", json!({"colspan": 1, "rowspan": 1, "colwidth": [px], "va": "center"}), vec![p])
            })
            .collect();
        Node::new("row", json!({}), cells)
    };
    let body = rows.iter().enumerate().map(|(i, r)| make(i, r)).collect();
    Ok(Node::new("table", json!({"bd": "111111"}), body))
}

fn has_span(t: &Node) -> bool {
    let mut any = false;
    t.walk(&mut |n| any |= n.kind == "cell" && n.num("rowspan").unwrap_or(1.0) > 1.0);
    any
}

fn remove(doc: &mut Node, id: &str) -> Res<Node> {
    let (p, i) = locate(doc, id).ok_or_else(|| missing(id))?;
    if p.content[i].kind == "cell" {
        return Err("single cells can't be deleted; delete the row or clear the text".into());
    }
    if p.content[i].kind == "row" && has_span(p) {
        return Err("rows can't be deleted from a table with vertically merged cells".into());
    }
    let n = p.content.remove(i);
    if p.content.is_empty() {
        match p.str("_id").map(str::to_string) {
            Some(up) if p.kind != "cell" => {
                remove(doc, &up)?;
            }
            _ => p.content.push(Node::new("para", json!({}), vec![])),
        }
    }
    Ok(n)
}

fn insert_after(doc: &mut Node, after: &str, nodes: Vec<Node>) -> Res<()> {
    if after == "0" {
        doc.content.splice(0..0, nodes);
        return Ok(());
    }
    let (p, i) = locate(doc, after).ok_or_else(|| missing(after))?;
    if p.kind == "table" || p.kind == "row" {
        return Err("to insert here use insert_rows, or a paragraph ID inside the cell".into());
    }
    p.content.splice(i + 1..i + 1, nodes);
    Ok(())
}

impl Word {
    /// 逐条执行；某一条失败时撤回这一条，前面的保留。编号始终指调用开始时的文档。
    pub fn apply(&mut self, ops: Vec<Value>) -> Res<()> {
        let total = ops.len();
        tag(&mut self.doc, "");
        let mut failed = None;
        for (i, raw) in ops.into_iter().enumerate() {
            let before = self.doc.clone();
            let res = serde_json::from_value::<WordOp>(raw).map_err(|e| e.to_string()).and_then(|o| self.one(o));
            if let Err(e) = res {
                self.doc = before;
                failed = Some(format!(
                    "Operation {} of {total} failed: {e}. Operations before it were applied; it and the ones after it were not. Read the document again before using block IDs.",
                    i + 1
                ));
                break;
            }
        }
        self.doc.walk_mut(&mut |n| {
            n.attrs.remove("_id");
        });
        if self.doc.content.is_empty() {
            self.doc.content.push(Node::new("para", json!({}), vec![]));
        }
        normalize(&mut self.doc);
        self.version += 1;
        failed.map_or(Ok(()), Err)
    }

    fn one(&mut self, op: WordOp) -> Res<()> {
        let doc = &mut self.doc;
        match op {
            WordOp::FormatText { targets, find, props } => {
                let mut hits = 0;
                each_para(doc, &targets, |p| {
                    match &find {
                        None => {
                            for n in p.content.iter_mut().filter(|n| n.text.is_some()) {
                                n.marks = props.apply(&n.marks)?;
                            }
                            p.content = implode(std::mem::take(&mut p.content));
                        }
                        Some(f) => {
                            let mut items = explode(&p.content);
                            for at in matches(&items, f) {
                                hits += 1;
                                for n in &mut items[at..at + f.chars().count()] {
                                    n.marks = props.apply(&n.marks)?;
                                }
                            }
                            p.content = implode(items);
                        }
                    }
                    Ok(())
                })?;
                if let (Some(f), 0) = (find, hits) {
                    return Err(format!("{f:?} was not found in the targets"));
                }
                props.run().map(|_| ())
            }
            WordOp::FormatParagraph { targets, style, reset, list, list_level, props } => {
                let set = props.para()?;
                let style = style.map(|s| style_id(doc, &s)).transpose()?;
                let num = match list {
                    Some(List::Bullet) => Some(Some(list_num(doc, "bullet")?)),
                    Some(List::Number) => Some(Some(list_num(doc, "decimal")?)),
                    Some(List::None) => Some(None),
                    None => None,
                };
                let attrs = doc_attrs(doc)?;
                each_para(doc, &targets, |n| {
                    let mut p = n.para();
                    if reset {
                        p = Para { style: p.style, num: p.num, lvl: p.lvl, ..Default::default() };
                        n.attrs.remove("x");
                        for t in &mut n.content {
                            t.marks.retain(|m| m.kind == "link" || m.kind == "wrap");
                        }
                        n.content = implode(std::mem::take(&mut n.content));
                    }
                    if let Some(s) = &style {
                        p.style = s.clone();
                    }
                    match num {
                        Some(Some(id)) => (p.num, p.lvl, p.left, p.first, p.first_ch) = (Some(id), Some(0), None, None, None),
                        // 编号来自样式时，写 0 才能取消
                        Some(None) => {
                            let from_style = attrs.effective(p.style.as_deref()).0.num.is_some();
                            (p.num, p.lvl) = (from_style.then_some(0), None);
                        }
                        None => {}
                    }
                    if let (Some(l), Some(_)) = (list_level, p.num) {
                        p.lvl = Some(l.clamp(0, 8));
                    }
                    p.merge(&set);
                    n.set_para(&p);
                    Ok(())
                })
            }
            WordOp::DefineStyle { style, text, paragraph } => {
                let id = style_id(doc, &style)?;
                let (r, p) = (text.run()?, paragraph.para()?);
                let mut a = doc_attrs(doc)?;
                let s = a
                    .styles
                    .iter_mut()
                    .find(|s| s.kind == "paragraph" && id.as_ref().map_or(s.default, |i| s.id == *i))
                    .ok_or("style not found")?;
                for (o, n) in [(&mut s.p, &p), (&mut s.set_p, &p)] {
                    o.merge(n);
                }
                for (o, n) in [(&mut s.r, &r), (&mut s.set_r, &r)] {
                    o.merge(n);
                }
                doc.attrs.insert("styles".into(), json!(a.styles));
                Ok(())
            }
            WordOp::ReplaceText { targets, find, replace } => {
                let mut hits = 0;
                each_para(doc, &targets, |p| {
                    let mut items = explode(&p.content);
                    for at in matches(&items, &find).into_iter().rev() {
                        hits += 1;
                        let marks = items[at].marks.clone();
                        let new: Vec<Node> = replace.chars().map(|c| Node::text(c, marks.clone())).collect();
                        items.splice(at..at + find.chars().count(), new);
                    }
                    p.content = implode(items);
                    Ok(())
                })?;
                if hits == 0 { Err(format!("{find:?} was not found in the targets")) } else { Ok(()) }
            }
            WordOp::SetText { target, text } => {
                let mut n = find(doc, &target).ok_or_else(|| missing(&target))?;
                if n.kind == "cell" && n.content.len() == 1 {
                    n = &mut n.content[0];
                }
                if n.kind != "para" {
                    return Err("set_text needs a paragraph, or a cell with one paragraph".into());
                }
                if n.content.iter().any(|c| c.text.is_none() && c.kind != "br") {
                    return Err("this paragraph contains an image, formula, field or note that would be lost; use replace_text".into());
                }
                n.content = rich(&text, &first_marks(n));
                Ok(())
            }
            WordOp::Insert { after, blocks } => {
                let a = doc_attrs(doc)?;
                let width = a.page.w - a.page.left - a.page.right;
                let mut nodes: Vec<Node> = vec![];
                let mut nums = [None, None];
                for b in blocks {
                    if b.page_break {
                        nodes.push(Node::new("para", json!({}), vec![Node::new("br", json!({"page": true}), vec![])]));
                        continue;
                    }
                    if let Some(rows) = &b.table {
                        nodes.push(table(rows, width)?);
                        continue;
                    }
                    let (mut n, marks) = match &b.like {
                        Some(id) => {
                            let src = find(doc, id).ok_or_else(|| missing(id))?;
                            if src.kind != "para" {
                                return Err(format!("\"like\" must be a paragraph, {id} is not"));
                            }
                            (blank_like(src), first_marks(src))
                        }
                        None => (Node::new("para", json!({}), vec![]), vec![]),
                    };
                    let mut p = n.para();
                    if let Some(s) = &b.style {
                        p.style = style_id(doc, s)?;
                    }
                    let kind = match b.list {
                        Some(List::Bullet) => Some((0, "bullet")),
                        Some(List::Number) => Some((1, "decimal")),
                        _ => None,
                    };
                    match kind {
                        Some((i, k)) => {
                            if nums[i].is_none() {
                                nums[i] = Some(list_num(doc, k)?);
                            }
                            (p.num, p.lvl) = (nums[i], Some(0));
                        }
                        None => nums = [None, None], // 列表中断后重新编号
                    }
                    n.set_para(&p);
                    // 换行拆成多段，避免一个段落里塞进整篇文字
                    for l in b.text.split('\n') {
                        let mut n = n.clone();
                        n.content = rich(l, &marks);
                        nodes.push(n);
                    }
                }
                insert_after(doc, &after, nodes)
            }
            WordOp::Delete { targets } => {
                for id in expand(doc, &targets)? {
                    remove(doc, &id)?;
                }
                Ok(())
            }
            WordOp::Move { targets, after } => {
                let ids = expand(doc, &targets)?;
                if ids.iter().any(|i| *i == after || after.starts_with(&format!("{i}."))) {
                    return Err("can't move blocks after themselves".into());
                }
                let mut nodes = vec![];
                for id in ids {
                    let n = remove(doc, &id)?;
                    if n.kind == "row" {
                        return Err("rows can't be moved; insert and delete rows instead".into());
                    }
                    nodes.push(n);
                }
                insert_after(doc, &after, nodes)
            }
            WordOp::FormatTable { target, borders, header_fill, align, column_widths, repeat_header } => {
                let align = side(&align)?;
                let fill = header_fill.map(|f| color(&f)).transpose()?;
                let t = find(doc, &target).filter(|t| t.kind == "table").ok_or(format!("{target:?} is not a table"))?;
                if let Some(b) = borders {
                    let v = match b {
                        Borders::All => "111111",
                        Borders::None => "000000",
                        Borders::Outer => "111100",
                        Borders::ThreeLine => "101000",
                    };
                    t.attrs.insert("bd".into(), json!(v));
                    for (i, r) in t.content.iter_mut().enumerate() {
                        for c in &mut r.content {
                            c.attrs.remove("bd");
                            if i == 0 && matches!(b, Borders::ThreeLine) {
                                c.attrs.insert("bd".into(), json!("--1-"));
                            }
                        }
                    }
                }
                if let (Some(f), Some(r)) = (fill, t.content.first_mut()) {
                    for c in &mut r.content {
                        c.attrs.insert("bg".into(), json!(f));
                    }
                }
                if let (Some(h), Some(r)) = (repeat_header, t.content.first_mut()) {
                    r.attrs.insert("head".into(), if h { json!(true) } else { Value::Null });
                }
                if let Some(a) = align {
                    t.attrs.insert("align".into(), if a == "left" { Value::Null } else { json!(a) });
                }
                if let Some(w) = column_widths {
                    if has_span(t) {
                        return Err("column widths can't be set on a table with vertically merged cells".into());
                    }
                    for r in &mut t.content {
                        let mut col = 0;
                        for c in &mut r.content {
                            let n = c.num("colspan").unwrap_or(1.0) as usize;
                            let part = w.get(col..col + n).ok_or("column_widths must have one entry per column")?;
                            if part.iter().any(|v| !(0.3..=50.0).contains(v)) {
                                return Err("column widths must be between 0.3 and 50 cm".into());
                            }
                            c.attrs.insert("colwidth".into(), json!(part.iter().map(|v| (v * CM / 0.75).round()).collect::<Vec<_>>()));
                            col += n;
                        }
                    }
                }
                Ok(())
            }
            WordOp::InsertRows { after, rows } => {
                let (t, i) = locate(doc, &after).filter(|(t, _)| t.kind == "table").ok_or(format!("{after:?} is not a table row"))?;
                if has_span(t) {
                    return Err("rows can't be inserted into a table with vertically merged cells".into());
                }
                let like = t.content[i].clone();
                let new = rows.iter().map(|r| {
                    let mut row = like.clone();
                    for k in ["_id", "head"] {
                        row.attrs.remove(k);
                    }
                    for (j, c) in row.content.iter_mut().enumerate() {
                        c.attrs.remove("_id");
                        let src = c.content.iter().find(|n| n.kind == "para").cloned().unwrap_or(Node::new("para", json!({}), vec![]));
                        let mut p = blank_like(&src);
                        p.content = rich(r.get(j).map_or("", String::as_str), &first_marks(&src));
                        c.content = vec![p];
                    }
                    row
                });
                let new: Vec<Node> = new.collect();
                t.content.splice(i + 1..i + 1, new);
                Ok(())
            }
            WordOp::PageSetup { size, landscape, margins, header, footer, page_numbers } => {
                let mut a = doc_attrs(doc)?;
                let g = &mut a.page;
                let was = g.w > g.h;
                if let Some(s) = size {
                    let (w, h) = match s.to_uppercase().as_str() {
                        "A4" => (21.0, 29.7),
                        "A3" => (29.7, 42.0),
                        "B5" => (17.6, 25.0),
                        "LETTER" => (21.59, 27.94),
                        "16K" => (18.4, 26.0),
                        _ => return Err(format!("unknown page size {s:?}")),
                    };
                    (g.w, g.h) = ((w * CM * 20.0).round() / 20.0, (h * CM * 20.0).round() / 20.0);
                }
                if (g.w > g.h) != landscape.unwrap_or(was) {
                    std::mem::swap(&mut g.w, &mut g.h);
                }
                if let Some(m) = margins {
                    if m.iter().any(|v| !(0.0..=10.0).contains(v)) {
                        return Err("margins must be between 0 and 10 cm".into());
                    }
                    [g.top, g.right, g.bottom, g.left] = m.map(|v| (v * CM * 20.0).round() / 20.0);
                }
                if header.is_some() || footer.is_some() || page_numbers.is_some() {
                    g.hf_changed = true;
                }
                g.header = header.unwrap_or(std::mem::take(&mut g.header));
                g.footer = footer.unwrap_or(std::mem::take(&mut g.footer));
                g.page_num = page_numbers.unwrap_or(g.page_num);
                if g.hf_changed {
                    g.sync_section();
                }
                doc.attrs.insert("page".into(), json!(a.page));
                Ok(())
            }
        }
    }

    // ---- 给 AI 看的描述 ----

    /// 列出 [from, to] 的顶层内容，超过 limit 字符时截断并说明。
    pub fn describe(&self, from: usize, to: usize, formats: bool, limit: usize) -> Res<String> {
        let a = self.attrs()?;
        let total = self.doc.content.len();
        let mut out = String::new();
        for (i, n) in self.doc.content.iter().enumerate().take(to.min(total)).skip(from.max(1) - 1) {
            line(&a, n, &(i + 1).to_string(), formats, &mut out);
            if out.len() > limit && i + 1 < to.min(total) {
                out += &format!("(cut off after block {} of {total}; read more with read_document)\n", i + 1);
                break;
            }
        }
        Ok(out)
    }

    pub fn overview(&self) -> Res<String> {
        let a = self.attrs()?;
        let g = &a.page;
        let mut used = std::collections::HashMap::<String, usize>::new();
        self.doc.walk(&mut |n| {
            if n.kind == "para" {
                *used.entry(n.str("style").unwrap_or("").into()).or_default() += 1;
            }
        });
        let mut s = format!(
            "{} blocks. Page {:.1}x{:.1} cm, margins top {:.2} right {:.2} bottom {:.2} left {:.2} cm, header {:?}, footer {:?}, page numbers {}\nStyles (paragraphs using them; effective format):\n",
            self.doc.content.len(), g.w / CM, g.h / CM, g.top / CM, g.right / CM, g.bottom / CM, g.left / CM, g.header, g.footer, g.page_num
        );
        for st in a.styles.iter().filter(|s| s.kind == "paragraph") {
            let n = used.get(if st.default { "" } else { &st.id }).copied().unwrap_or(0)
                + if st.default { used.get(&st.id).copied().unwrap_or(0) } else { 0 };
            if n == 0 && (st.hidden || !(st.default || st.name.starts_with("heading") || st.name == "Title")) {
                continue;
            }
            let (p, r) = a.effective(Some(&st.id));
            s += &format!("- {} ({n}): {}\n", st.name, props(&p, &r));
        }
        Ok(s)
    }
}

fn props(p: &Para, r: &Run) -> String {
    let mut o = vec![];
    let mut num = |k: &str, v: Option<f64>| o.extend(v.map(|v| format!("{k} {v}")));
    num("size", r.size);
    num("first_line_chars", p.first_ch);
    num("first_line_pt", p.first);
    num("left", p.left);
    num("right", p.right);
    num("before", p.before);
    num("after", p.after);
    num("line", p.line);
    num("line_exact", p.line_pt);
    for (k, v) in [("bold", r.b), ("italic", r.i), ("underline", r.u), ("strike", r.s), ("page_break_before", p.pbb)] {
        o.extend(v.map(|v| if v { k.to_string() } else { format!("not {k}") }));
    }
    for (k, v) in [("font", &r.ascii), ("chinese_font", &r.ea), ("color", &r.color), ("highlight", &r.hl), ("align", &p.align), ("", &r.va)] {
        o.extend(v.as_ref().map(|v| format!("{k} {v}").trim().to_string()));
    }
    o.join(", ")
}

fn line(a: &DocAttrs, n: &Node, id: &str, formats: bool, out: &mut String) {
    match n.kind.as_str() {
        "para" => {
            let p = n.para();
            let style = p.style.as_deref().and_then(|s| a.style(s)).map_or("", |s| s.name.as_str());
            *out += &format!("[{id}]");
            if !style.is_empty() {
                *out += &format!(" <{style}>");
            }
            if let Some(i) = p.num.filter(|i| *i > 0) {
                let f = a.nums.iter().find(|n| n.id == i).and_then(|n| n.levels.get(p.lvl.unwrap_or(0) as usize)).map_or("list", |l| l.fmt.as_str());
                *out += &format!(" <list {f} level {}>", p.lvl.unwrap_or(0));
            }
            if formats {
                let d = props(&p, &Run::default());
                if !d.is_empty() {
                    *out += &format!(" {{{d}}}");
                }
            }
            *out += " ";
            let texts: Vec<&Node> = n.content.iter().filter(|c| c.text.is_some()).collect();
            let runs: Vec<String> = texts.iter().map(|c| props(&Para::default(), &Run::from_marks(&c.marks))).collect();
            let same = runs.windows(2).all(|w| w[0] == w[1]);
            if formats && same && runs.first().is_some_and(|r| !r.is_empty()) {
                *out += &format!("{{text: {}}} ", runs[0]);
            }
            let mut i = 0;
            for c in &n.content {
                match c.kind.as_str() {
                    "text" => {
                        let t = c.text.as_deref().unwrap_or("");
                        if formats && !same && !runs[i].is_empty() {
                            *out += &format!("⟦{}: {t}⟧", runs[i]);
                        } else {
                            *out += t;
                        }
                        i += 1;
                    }
                    "br" => *out += if c.attrs.contains_key("page") { "⟨page break⟩" } else { "⏎" },
                    "image" => *out += &format!("⟨image {}x{} pt⟩", c.num("w").unwrap_or(0.0), c.num("h").unwrap_or(0.0)),
                    _ => *out += &format!("⟨{}{}⟩", c.str("label").map(|l| format!("{l} ")).unwrap_or_default(), c.str("text").unwrap_or("")),
                }
            }
            out.push('\n');
        }
        "table" => {
            *out += &format!("[{id}] table, {} rows{}\n", n.content.len(), if formats { format!(", borders(top right bottom left inner-h inner-v) {}", n.str("bd").unwrap_or("")) } else { String::new() });
            for (r, row) in n.content.iter().enumerate() {
                if formats {
                    for (c, cell) in row.content.iter().enumerate() {
                        for (p, b) in cell.content.iter().enumerate() {
                            line(a, b, &format!("{id}.{}.{}.{}", r + 1, c + 1, p + 1), true, out);
                        }
                    }
                } else {
                    let cells: Vec<String> = row.content.iter().map(|c| c.content.iter().map(Node::plain).collect::<Vec<_>>().join("⏎")).collect();
                    *out += &format!("  [{id}.{}] {}\n", r + 1, cells.join(" | "));
                }
            }
        }
        "group" => {
            *out += &format!("[{id}] content control\n");
            for (i, c) in n.content.iter().enumerate() {
                line(a, c, &format!("{id}.{}", i + 1), formats, out);
            }
        }
        "sect" => *out += &format!("[{id}] ⟨section break⟩\n"),
        _ => {
            let t: String = n.plain().chars().take(200).collect();
            *out += &format!("[{id}] ⟨read-only block, e.g. table of contents⟩ {}\n", t.replace('\n', " ⏎ "));
        }
    }
}
