//! 写出 docx。没改过的顶层内容直接用原始 XML，改过的重新生成并带上保留的属性。
use std::collections::{HashMap, HashSet};

use super::Word;
use super::model::*;
use super::read::{cell_borders, table_borders};
use super::xml::*;

type Res<T> = Result<T, String>;
const R_NS: &str = "xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"";

struct Writer<'a> {
    w: &'a Word,
    pkg: Package,
    seen: HashSet<u64>,
    pic: usize,
    used_styles: HashSet<String>,
    used_nums: HashSet<i64>,
}

pub fn save(w: &Word) -> Res<Vec<u8>> {
    let attrs = doc_attrs(&w.doc)?;
    let pkg = Package { files: w.base.files.clone() };
    let mut o = Writer { w, pkg, seen: HashSet::new(), pic: 0, used_styles: HashSet::new(), used_nums: HashSet::new() };
    w.doc.walk(&mut |n| {
        if n.kind == "para" {
            o.used_styles.extend(n.str("style").map(str::to_string));
            o.used_nums.extend(n.num("num").map(|v| v as i64));
        }
    });
    // 目录改过时，给标题加书签，目录才能点击跳转
    let specs: Vec<_> = w.doc.content.iter().filter(|n| n.kind == "toc" && changed_toc(n)).map(super::number::spec).collect();
    let mut heads = 0;
    let mut body = String::new();
    let mut last = 0; // 最后一个段落的起点，分节符要写进它的属性里
    let mut last_para = false;
    for n in &w.doc.content {
        if n.kind == "sect" {
            let sect = w.pool.of(n, "x");
            if !last_para {
                last = body.len();
                body += "<w:p></w:p>";
            }
            let p = body.split_off(last);
            body += &with_sect(p, sect);
            last_para = false;
            continue;
        }
        last = body.len();
        last_para = n.kind == "para";
        let start = body.len();
        let origin = n.attrs.get("k").and_then(|k| k.as_i64()).and_then(|k| w.origins.get(&k));
        match origin {
            Some((old, raw)) if old == n => body += raw,
            _ => {
                let s = o.block(n);
                body += &s;
            }
        }
        if !specs.is_empty() && body[start..].contains(MARK) {
            let p = body.split_off(start);
            body += &drop_marks(&p); // 上次保存时加的
        }
        if specs.iter().any(|s| s.level(&attrs, n).is_some()) {
            heads += 1;
            let p = body.split_off(start);
            body += &with_bookmark(p, heads);
        }
    }
    let sect = o.section(&attrs.page)?;
    let xml = format!("{}{body}{sect}{}", w.head, w.tail);
    parse(&xml).map_err(|e| format!("生成的文档有问题，没有保存：{e}"))?;
    o.pkg.set("word/document.xml", xml);
    if !specs.is_empty() {
        o.update_on_open();
    }
    o.styles(&attrs)?;
    o.numbering(&attrs)?;
    o.pkg.write()
}

pub fn changed_toc(n: &Node) -> bool {
    n.attrs.get("changed").is_some_and(|c| c == true)
}

const MARK: &str = "w:name=\"_Toc9000";

fn drop_marks(p: &str) -> String {
    let ours: Vec<&str> = p.split("<w:bookmarkStart ").skip(1).filter_map(|s| s.split('>').next()).filter(|t| t.contains(MARK)).filter_map(|t| t.split("w:id=\"").nth(1)?.split('"').next()).collect();
    filter_marks(p, |id| !ours.contains(&id))
}

/// 去掉只剩一半或重名的书签（内容被替换后留下的）。
pub fn pair_marks(xml: &str) -> String {
    let ids = |tag: &str| -> Vec<&str> { xml.split(tag).skip(1).filter_map(|s| s.split('>').next()?.split("w:id=\"").nth(1)?.split('"').next()).collect() };
    let (open, close) = (ids("<w:bookmarkStart "), ids("<w:bookmarkEnd "));
    let once = |v: &[&str], id: &str| v.iter().filter(|x| **x == id).count() == 1;
    filter_marks(xml, |id| once(&open, id) && once(&close, id))
}

fn filter_marks(xml: &str, keep: impl Fn(&str) -> bool) -> String {
    let mut out = String::with_capacity(xml.len());
    let mut rest = xml;
    while let Some(i) = rest.find("<w:bookmark") {
        out += &rest[..i];
        let end = rest[i..].find('>').map_or(rest.len(), |e| i + e + 1);
        let tag = &rest[i..end];
        let id = tag.split("w:id=\"").nth(1).and_then(|s| s.split('"').next()).unwrap_or("");
        rest = &rest[end..];
        if keep(id) {
            out += tag;
        } else if !tag.ends_with("/>") && let Some(e) = rest.find("</w:bookmark").and_then(|e| Some(e + rest[e..].find('>')? + 1)) {
            rest = &rest[e..];
        }
    }
    out + rest
}

fn with_bookmark(mut p: String, i: usize) -> String {
    let open = p.find('>').map_or(0, |i| i + 1);
    let at = if p[open..].starts_with("<w:pPr") { p.find("</w:pPr>").map_or(open, |i| i + 8) } else { open };
    let id = 900_000 + i;
    p.insert_str(at, &format!("<w:bookmarkStart w:id=\"{id}\" w:name=\"_Toc{id}\"/><w:bookmarkEnd w:id=\"{id}\"/>"));
    p
}

/// 只在原属性之外插入，保证没改过的段落字节不变。
fn with_sect(mut p: String, sect: &str) -> String {
    let open = p.find('>').map_or(0, |i| i + 1);
    if p[..open].ends_with("/>") {
        p.replace_range(open - 2..open, "></w:p>");
        return with_sect(p, sect);
    }
    if p[open..].starts_with("<w:pPr>") || p[open..].starts_with("<w:pPr ") {
        let end = p.find("</w:pPr>").unwrap_or(open);
        let at = p[..end].find("<w:pPrChange").unwrap_or(end);
        p.insert_str(at, sect);
    } else if p[open..].starts_with("<w:pPr/>") {
        p.replace_range(open..open + 8, &format!("<w:pPr>{sect}</w:pPr>"));
    } else {
        p.insert_str(open, &format!("<w:pPr>{sect}</w:pPr>"));
    }
    p
}

fn sides(names: &[&str], flags: &str) -> String {
    names
        .iter()
        .zip(flags.chars())
        .filter(|(_, f)| *f != '-')
        .map(|(n, f)| {
            if f == '1' {
                // 三线表的上下两条线用 1.5 磅
                let w = if flags.starts_with("1010") && flags.len() == 6 { 12 } else { 4 };
                format!("<w:{n} w:val=\"single\" w:sz=\"{w}\" w:space=\"0\" w:color=\"auto\"/>")
            } else {
                format!("<w:{n} w:val=\"nil\"/>")
            }
        })
        .collect()
}
/// schema 要求的顺序：上、左、下、右、内横、内竖
fn reorder(f: &str) -> String {
    let c: Vec<char> = f.chars().collect();
    [0, 3, 2, 1, 4, 5].iter().filter_map(|i| c.get(*i)).collect()
}

impl Writer<'_> {
    fn block(&mut self, n: &Node) -> String {
        let pool = &self.w.pool;
        match n.kind.as_str() {
            "para" => {
                let ppr = write_para(pool.of(n, "x"), &n.para());
                let (pre, post) = (pool.of(n, "pre"), pool.of(n, "post"));
                format!("<w:p>{ppr}{pre}{}{post}</w:p>", self.inlines(&n.content))
            }
            "group" => {
                let Some((o, c)) = pool.of(n, "x").split_once('\0') else {
                    return n.content.iter().map(|b| self.block(b)).collect();
                };
                let inner: String = n.content.iter().map(|b| self.block(b)).collect();
                format!("{}{inner}{c}", self.once(o))
            }
            "table" => self.table(n),
            "toc" if changed_toc(n) => self.toc(n),
            "rawblock" | "toc" => pool.of(n, "x").into(),
            _ => String::new(),
        }
    }

    fn toc(&mut self, n: &Node) -> String {
        let a = doc_attrs(&self.w.doc).unwrap_or_default();
        let specs: Vec<_> = self.w.doc.content.iter().filter(|n| n.kind == "toc" && changed_toc(n)).map(super::number::spec).collect();
        let heads: Vec<&Node> = self.w.doc.content.iter().filter(|n| specs.iter().any(|s| s.level(&a, n).is_some())).collect();
        let run = |k: &str| format!("<w:r><w:fldChar w:fldCharType=\"{k}\"/></w:r>");
        let code = |c: &str| format!("<w:r><w:instrText xml:space=\"preserve\"> {} </w:instrText></w:r>", esc(c));
        let mut out = self.w.pool.of(n, "lead").to_string();
        let empty = vec![];
        let items = n.attrs.get("items").and_then(|v| v.as_array()).unwrap_or(&empty);
        let mut from = 0;
        for (i, it) in items.iter().enumerate() {
            let (level, text, page) = (it[0].as_i64().unwrap_or(1).clamp(1, 9), it[1].as_str().unwrap_or(""), it[2].as_str().unwrap_or(""));
            let sample = self.w.pool.get(n.attrs.get("px").and_then(|p| p.get(level as usize - 1)));
            let style = a.styles.iter().find(|s| s.name.eq_ignore_ascii_case(&format!("toc {level}")));
            let width = ((a.page.w - a.page.left - a.page.right - a.page.gutter) * 20.0).round();
            let ppr = if !sample.is_empty() {
                sample.to_string()
            } else {
                let s = style.map(|s| format!("<w:pStyle w:val=\"{}\"/>", esc(&s.id))).unwrap_or_default();
                format!("<w:pPr>{s}<w:tabs><w:tab w:val=\"right\" w:leader=\"dot\" w:pos=\"{width}\"/></w:tabs><w:ind w:left=\"{}\" w:firstLineChars=\"0\" w:firstLine=\"0\"/></w:pPr>", (level - 1) * 420)
            };
            // 条目按顺序对应标题，文字以标题结尾即为同一个
            let hit = (from..heads.len()).find(|j| text.ends_with(heads[*j].plain().trim()));
            let body = match hit {
                Some(j) => {
                    from = j + 1;
                    let mark = format!("_Toc{}", 900_001 + j);
                    format!("<w:hyperlink w:anchor=\"{mark}\" w:history=\"1\"><w:r><w:t xml:space=\"preserve\">{}</w:t></w:r><w:r><w:tab/></w:r>{}{}{}<w:r><w:t>{}</w:t></w:r>{}</w:hyperlink>",
                        esc(text), run("begin"), code(&format!("PAGEREF {mark} \\h")), run("separate"), esc(page), run("end"))
                }
                None => format!("<w:r><w:t xml:space=\"preserve\">{}</w:t></w:r><w:r><w:tab/></w:r><w:r><w:t>{}</w:t></w:r>", esc(text), esc(page)),
            };
            let open = if i == 0 { run("begin") + &code(n.str("code").unwrap_or(super::number::DEFAULT_TOC)) + &run("separate") } else { String::new() };
            let close = if i + 1 == items.len() { run("end") } else { String::new() };
            out += &format!("<w:p>{ppr}{open}{body}{close}</w:p>");
        }
        out
    }

    /// 页码由 Word 重新计算，打开时提示更新目录。
    fn update_on_open(&mut self) {
        let name = "word/settings.xml";
        let had = self.pkg.get(name).is_some();
        let t = self.pkg.text(name).unwrap_or("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><w:settings xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"></w:settings>".into());
        if t.contains("<w:updateFields") {
            return;
        }
        // 规范要求的顺序：在这些元素之前
        const AFTER: [&str; 14] = ["hdrShapeDefaults", "footnotePr", "endnotePr", "compat", "docVars", "rsids", "mathPr", "themeFontLang", "clrSchemeMapping", "shapeDefaults", "decimalSymbol", "listSeparator", "docId", "chartTrackingRefBased"];
        let at = parse(&t).ok().and_then(|d| {
            d.root_element().children().find(|c| AFTER.contains(&c.tag_name().name())).map(|c| c.range().start)
        });
        if let Some(at) = at.or(t.rfind("</w:settings>")) {
            let mut t = t;
            t.insert_str(at, "<w:updateFields w:val=\"true\"/>");
            self.pkg.set(name, t);
            if !had {
                self.pkg.part_type(name, "settings");
                self.pkg.rel("settings", "settings.xml", false);
            }
        }
    }

    /// 同一个容器被拆成几段时，后面几段不能重复使用相同的 id。
    fn once(&mut self, open: &str) -> String {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut h = DefaultHasher::new();
        open.hash(&mut h);
        if self.seen.insert(h.finish()) {
            return open.into();
        }
        match (open.find("<w:id "), open.contains("<w:sdt>")) {
            (Some(a), true) => match open[a..].find("/>") {
                Some(e) => format!("{}{}", &open[..a], &open[a + e + 2..]),
                None => open.into(),
            },
            _ => open.into(),
        }
    }

    fn inlines(&mut self, items: &[Node]) -> String {
        fn mark<'n>(n: &'n Node, kind: &str) -> Option<&'n Mark> {
            n.marks.iter().find(|m| m.kind == kind)
        }
        fn group<'n>(items: &'n [Node], kind: &str) -> Vec<(Option<&'n Mark>, &'n [Node])> {
            items.chunk_by(|a, b| mark(a, kind) == mark(b, kind)).map(|c| (mark(&c[0], kind), c)).collect()
        }
        let mut out = String::new();
        for (link, items) in group(items, "link") {
            let mut inner = String::new();
            for (wrap, items) in group(items, "wrap") {
                let body: String = items.iter().map(|n| self.inline(n)).collect();
                match wrap.and_then(|w| self.w.pool.get(w.attrs.get("x")).split_once('\0')) {
                    Some((o, c)) => inner += &format!("{}{body}{c}", self.once(o)),
                    None => inner += &body,
                }
            }
            let Some(l) = link else {
                out += &inner;
                continue;
            };
            if let Some((o, c)) = self.w.pool.get(l.attrs.get("x")).split_once('\0') {
                out += &format!("{o}{inner}{c}");
                continue;
            }
            let href = l.attrs.get("href").and_then(|h| h.as_str()).unwrap_or("");
            if let Some(a) = href.strip_prefix('#') {
                out += &format!("<w:hyperlink w:anchor=\"{}\">{inner}</w:hyperlink>", esc(a));
            } else if ["http://", "https://", "mailto:"].iter().any(|p| href.to_lowercase().starts_with(p)) {
                let id = self.pkg.rel("hyperlink", href, true);
                out += &format!("<w:hyperlink {R_NS} r:id=\"{id}\">{inner}</w:hyperlink>");
            } else {
                out += &inner;
            }
        }
        out
    }

    fn inline(&mut self, n: &Node) -> String {
        if n.kind == "raw" {
            return self.w.pool.of(n, "x").into();
        }
        let raw = n.marks.iter().find(|m| m.kind == "rpr").map_or("", |m| self.w.pool.get(m.attrs.get("x")));
        let mut run = Run::from_marks(&n.marks);
        let new_link = n.marks.iter().any(|m| m.kind == "link" && !m.attrs.contains_key("x"));
        if new_link && run.color.is_none() {
            (run.color, run.u) = (Some("#0563C1".into()), run.u.or(Some(true)));
        }
        let rpr = write_run(raw, &run, &self.w.theme);
        let body = match n.kind.as_str() {
            "text" => {
                let t = n.text.as_deref().unwrap_or("");
                let mut s = String::new();
                for (i, part) in t.split('\t').enumerate() {
                    if i > 0 {
                        s += "<w:tab/>";
                    }
                    for (j, l) in part.split('\n').enumerate() {
                        if j > 0 {
                            s += "<w:br/>";
                        }
                        if !l.is_empty() {
                            s += &format!("<w:t xml:space=\"preserve\">{}</w:t>", esc(l));
                        }
                    }
                }
                s
            }
            "br" if n.attrs.get("page").is_some_and(|p| p == true) => "<w:br w:type=\"page\"/>".into(),
            "br" => "<w:br/>".into(),
            "image" => self.image(n),
            _ => String::new(),
        };
        if body.is_empty() { body } else { format!("<w:r>{rpr}{body}</w:r>") }
    }

    fn image(&mut self, n: &Node) -> String {
        let emu = |k: &str| (n.num(k).unwrap_or(100.0).clamp(1.0, 5000.0) * 12700.0).round() as i64;
        let (cx, cy) = (emu("w"), emu("h"));
        let raw = self.w.pool.of(n, "x");
        if !raw.is_empty() {
            // 只改尺寸，其余（环绕、裁剪、效果）不动
            let old = |k: &str| {
                let t = raw.split("<wp:extent").nth(1)?;
                let v = t.split(&format!("{k}=\"")).nth(1)?;
                v.split('"').next()?.parse::<i64>().ok()
            };
            let (Some(ox), Some(oy)) = (old("cx"), old("cy")) else { return raw.into() };
            if (ox - cx).abs() <= 1270 && (oy - cy).abs() <= 1270 {
                return raw.into();
            }
            return raw
                .replace(&format!("cx=\"{ox}\""), &format!("cx=\"{cx}\""))
                .replace(&format!("cy=\"{oy}\""), &format!("cy=\"{cy}\""));
        }
        let src = n.str("src").unwrap_or("");
        let part = if let Some(data) = self.w.media.get(src) {
            let file = src.trim_start_matches("new/");
            let ext = file.rsplit('.').next().unwrap_or("png");
            let mime = if ext == "jpg" { "jpeg" } else { ext };
            self.pkg.content_type(&format!("<Default Extension=\"{ext}\" ContentType=\"image/{mime}\"/>"), &format!("Extension=\"{ext}\""));
            self.pkg.set(&format!("word/media/{file}"), data.clone());
            format!("media/{file}")
        } else if self.w.base.get(src).is_some() {
            src.strip_prefix("word/").map_or(format!("/{src}"), str::to_string)
        } else {
            return String::new();
        };
        let id = self.pkg.rel("image", &part, false);
        self.pic += 1;
        let pic = 90000 + self.pic;
        let alt = esc(n.str("alt").unwrap_or(""));
        format!(
            "<w:drawing><wp:inline xmlns:wp=\"http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing\" distT=\"0\" distB=\"0\" distL=\"0\" distR=\"0\"><wp:extent cx=\"{cx}\" cy=\"{cy}\"/><wp:docPr id=\"{pic}\" name=\"图片 {pic}\" descr=\"{alt}\"/><wp:cNvGraphicFramePr/><a:graphic xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\"><a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/picture\"><pic:pic xmlns:pic=\"http://schemas.openxmlformats.org/drawingml/2006/picture\"><pic:nvPicPr><pic:cNvPr id=\"{pic}\" name=\"图片 {pic}\"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip {R_NS} r:embed=\"{id}\"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"{cx}\" cy=\"{cy}\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing>"
        )
    }

    fn table(&mut self, t: &Node) -> String {
        let span = |c: &Node, k: &str| c.num(k).unwrap_or(1.0).clamp(1.0, 1000.0) as usize;
        // 展开成网格，算出每列宽度和被纵向合并盖住的位置
        let mut widths: Vec<f64> = vec![];
        let mut open: HashMap<usize, (usize, &Node)> = HashMap::new(); // 起始列 -> (剩余行, 单元格)
        let mut rows = String::new();
        let mut lines: Vec<Vec<(&Node, bool)>> = vec![];
        for r in &t.content {
            let mut line = vec![];
            let (mut col, mut cells) = (0, r.content.iter());
            loop {
                let (cell, fresh) = match open.get(&col) {
                    Some((_, c)) => (*c, false),
                    None => match cells.next() {
                        Some(c) => (c, true),
                        None => break,
                    },
                };
                let n = span(cell, "colspan");
                if fresh {
                    if let Some(cw) = cell.attrs.get("colwidth").and_then(|v| v.as_array()) {
                        for (i, w) in cw.iter().enumerate() {
                            if widths.len() <= col + i {
                                widths.resize(col + i + 1, 0.0);
                            }
                            if widths[col + i] == 0.0 {
                                widths[col + i] = w.as_f64().unwrap_or(0.0) * 0.75;
                            }
                        }
                    }
                    if span(cell, "rowspan") > 1 {
                        open.insert(col, (span(cell, "rowspan"), cell));
                    }
                }
                line.push((cell, fresh));
                if let Some(o) = open.get_mut(&col) {
                    o.0 -= 1;
                    if o.0 == 0 {
                        open.remove(&col);
                    }
                }
                col += n;
                if widths.len() < col {
                    widths.resize(col, 0.0);
                }
            }
            lines.push(line);
        }
        let known: Vec<f64> = widths.iter().copied().filter(|w| *w > 0.0).collect();
        let page = doc_attrs(&self.w.doc).map(|a| a.page.w - a.page.left - a.page.right).unwrap_or(400.0);
        let spare = (page - known.iter().sum::<f64>()) / (widths.len() - known.len()).max(1) as f64;
        widths.iter_mut().filter(|w| **w == 0.0).for_each(|w| *w = spare.max(30.0));
        let tw = |v: f64| (v * 20.0).round() as i64;

        for (r, line) in t.content.iter().zip(lines) {
            let mut col = 0;
            let mut cells = String::new();
            for (c, fresh) in line {
                let n = span(c, "colspan");
                let raw = self.w.pool.of(c, "x");
                let mut p = Props::cell(raw);
                let w: f64 = widths[col..col + n].iter().sum();
                p.put("tcW", Some(format!("<w:tcW w:w=\"{}\" w:type=\"dxa\"/>", tw(w))));
                p.put("gridSpan", (n > 1).then(|| format!("<w:gridSpan w:val=\"{n}\"/>")));
                p.put("vMerge", (span(c, "rowspan") > 1).then(|| {
                    if fresh { "<w:vMerge w:val=\"restart\"/>".into() } else { "<w:vMerge/>".into() }
                }));
                let (bg, va, bd) = with_fragment(raw, |x| {
                    (child(x, "shd").and_then(|s| hex(attr(s, "fill"))), val(x, "vAlign").map(str::to_string), cell_borders(child(x, "tcBorders")))
                })
                .unwrap_or_default();
                if bg.as_deref() != c.str("bg") {
                    p.put("shd", c.str("bg").map(shade));
                }
                if va.as_deref().filter(|v| *v != "top") != c.str("va") {
                    p.put("vAlign", c.str("va").map(|v| format!("<w:vAlign w:val=\"{}\"/>", esc(v))));
                }
                if bd.as_deref() != c.str("bd") {
                    p.put("tcBorders", c.str("bd").map(|b| {
                        format!("<w:tcBorders>{}</w:tcBorders>", sides(&["top", "left", "bottom", "right"], &reorder(b)))
                    }));
                }
                let mut inner: String =
                    if fresh { c.content.iter().map(|b| self.block(b)).collect() } else { "<w:p/>".into() };
                // 规范要求单元格以段落结尾
                if fresh && !c.content.last().is_some_and(|l| l.kind == "para") {
                    inner += "<w:p/>";
                }
                cells += &format!("<w:tc>{}{inner}</w:tc>", p.write("tcPr"));
                col += n;
            }
            let mut p = Props::new(self.w.pool.of(r, "x"), &[]);
            p.put("tblHeader", r.attrs.get("head").is_some_and(|h| h == true).then(|| "<w:tblHeader/>".into()));
            if !cells.is_empty() {
                rows += &format!("<w:tr>{}{cells}</w:tr>", p.write("trPr"));
            }
        }
        let raw = self.w.pool.of(t, "x");
        let mut p = Props::table(raw);
        let old = with_fragment(raw, |x| {
            (child(x, "tblBorders").map(table_borders), val(x, "jc").map(str::to_string), val(x, "tblStyle").is_some())
        })
        .unwrap_or_default();
        let bd = t.str("bd").unwrap_or("111111");
        // 边框来自表格样式时，只有改过才写出来
        let inherited = old.0.is_none() && old.2 && self.w.origin_attr(t, "bd").as_deref() == Some(bd);
        if old.0.as_deref() != Some(bd) && !inherited {
            p.put("tblBorders", Some(format!(
                "<w:tblBorders>{}</w:tblBorders>",
                sides(&["top", "left", "bottom", "right", "insideH", "insideV"], &reorder(bd))
            )));
        }
        if old.1.as_deref().filter(|j| ["center", "right"].contains(j)) != t.str("align") {
            p.put("jc", t.str("align").map(|a| format!("<w:jc w:val=\"{}\"/>", esc(a))));
        }
        p.put("tblW", Some(format!("<w:tblW w:w=\"{}\" w:type=\"dxa\"/>", tw(widths.iter().sum()))));
        let grid: String = widths.iter().map(|w| format!("<w:gridCol w:w=\"{}\"/>", tw(*w))).collect();
        format!("<w:tbl>{}<w:tblGrid>{grid}</w:tblGrid>{rows}</w:tbl>", p.write("tblPr"))
    }

    fn section(&mut self, page: &Page) -> Res<String> {
        let raw = &self.w.sect;
        let old = &self.w.page;
        if page == old {
            return Ok(raw.clone());
        }
        let mut items = if raw.is_empty() { vec![] } else { split(raw) };
        let attrs_of = |items: &[(String, String)], k: &str, a: &str| -> Option<String> {
            let x = &items.iter().find(|i| i.0 == k)?.1;
            with_fragment(&format!("<w:x>{x}</w:x>"), |n| child(n, k).and_then(|c| attr(c, a)).map(str::to_string))?
        };
        let tw = |v: f64| (v * 20.0).round() as i64;
        if (page.w, page.h) != (old.w, old.h) {
            let o = if page.w > page.h { " w:orient=\"landscape\"" } else { "" };
            items.retain(|i| i.0 != "pgSz");
            items.push(("pgSz".into(), format!("<w:pgSz w:w=\"{}\" w:h=\"{}\"{o}/>", tw(page.w), tw(page.h))));
        }
        if (page.top, page.right, page.bottom, page.left) != (old.top, old.right, old.bottom, old.left) {
            let keep = |a: &str, d: &str| attrs_of(&items, "pgMar", a).unwrap_or(d.into());
            let (h, f, g) = (keep("header", "851"), keep("footer", "992"), keep("gutter", "0"));
            items.retain(|i| i.0 != "pgMar");
            items.push(("pgMar".into(), format!(
                "<w:pgMar w:top=\"{}\" w:right=\"{}\" w:bottom=\"{}\" w:left=\"{}\" w:header=\"{}\" w:footer=\"{}\" w:gutter=\"{}\"/>",
                tw(page.top), tw(page.right), tw(page.bottom), tw(page.left), esc(&h), esc(&f), esc(&g)
            )));
        }
        if page.hf_changed {
            for (kind, text, num) in [("header", &page.header, false), ("footer", &page.footer, page.page_num)] {
                let same = if kind == "header" { *text == old.header } else { *text == old.footer && num == old.page_num };
                if same {
                    continue;
                }
                let tag = format!("{kind}Reference");
                items.retain(|i| !(i.0 == tag && (i.1.contains("\"default\"") || !i.1.contains(":type="))));
                if text.is_empty() && !num {
                    continue;
                }
                let part = format!("word/{kind}Wps.xml");
                let root = if kind == "header" { "hdr" } else { "ftr" };
                let mut runs = String::new();
                if !text.is_empty() {
                    runs += &format!("<w:r><w:t xml:space=\"preserve\">{}{}</w:t></w:r>", esc(text), if num { "  " } else { "" });
                }
                if num {
                    runs += "<w:r><w:fldChar w:fldCharType=\"begin\"/></w:r><w:r><w:instrText xml:space=\"preserve\"> PAGE </w:instrText></w:r><w:r><w:fldChar w:fldCharType=\"separate\"/></w:r><w:r><w:t>1</w:t></w:r><w:r><w:fldChar w:fldCharType=\"end\"/></w:r>";
                }
                self.pkg.set(&part, format!("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><w:{root} xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:p><w:pPr><w:jc w:val=\"center\"/></w:pPr>{runs}</w:p></w:{root}>"));
                self.pkg.part_type(&part, kind);
                let id = self.pkg.rel(kind, &format!("{kind}Wps.xml"), false);
                items.insert(0, (tag.clone(), format!("<w:{tag} {R_NS} w:type=\"default\" r:id=\"{id}\"/>")));
            }
        }
        const ORDER: [&str; 20] = [
            "headerReference", "footerReference", "footnotePr", "endnotePr", "type", "pgSz", "pgMar", "paperSrc",
            "pgBorders", "lnNumType", "pgNumType", "cols", "formProt", "vAlign", "noEndnote", "titlePg",
            "textDirection", "bidi", "rtlGutter", "docGrid",
        ];
        items.sort_by_key(|i| match ORDER.iter().position(|o| *o == i.0).unwrap_or(99) {
            1 => 0, // 页眉页脚引用可以混排
            p => p,
        });
        Ok(format!("<w:sectPr>{}</w:sectPr>", items.into_iter().map(|i| i.1).collect::<String>()))
    }

    fn styles(&mut self, a: &DocAttrs) -> Res<()> {
        let name = "word/styles.xml";
        let had = self.pkg.get(name).is_some();
        let src = self.pkg.text(name).unwrap_or(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><w:styles xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"></w:styles>".into(),
        );
        let changed: Vec<&Style> = a
            .styles
            .iter()
            .filter(|s| if s.added { self.used_styles.contains(&s.id) || (s.default && s.set_p.clone() != Para::default()) || (s.default && s.set_r != Run::default()) } else { s.set_p != Para::default() || s.set_r != Run::default() })
            .collect();
        if changed.is_empty() {
            return Ok(());
        }
        let d = parse(&src)?;
        let mut edits: Vec<(std::ops::Range<usize>, String)> = vec![];
        let mut extra = String::new();
        for s in changed {
            if s.added {
                let (p, r) = patch_style("", "", &s.set_p, &s.set_r, &self.w.theme);
                let level = s.name.strip_prefix("heading ").and_then(|l| l.parse::<i32>().ok());
                let p = match level {
                    Some(l) => {
                        let mut x = Props::new(&p, PPR);
                        x.put("keepNext", Some("<w:keepNext/>".into()));
                        x.put("outlineLvl", Some(format!("<w:outlineLvl w:val=\"{}\"/>", l - 1)));
                        x.write("pPr")
                    }
                    None => p,
                };
                let base = s.base.as_ref().map(|b| format!("<w:basedOn w:val=\"{0}\"/><w:next w:val=\"{0}\"/>", esc(b))).unwrap_or_default();
                let def = if s.default { " w:default=\"1\"" } else { "" };
                extra += &format!("<w:style w:type=\"paragraph\"{def} w:styleId=\"{}\"><w:name w:val=\"{}\"/>{base}<w:qFormat/>{p}{r}</w:style>", esc(&s.id), esc(&s.name));
                continue;
            }
            let Some(n) = d.root_element().children().find(|n| attr(*n, "styleId") == Some(&s.id)) else { continue };
            let raw = |k: &str| child(n, k).map(|c| src[c.range()].to_string()).unwrap_or_default();
            let (p, r) = patch_style(&raw("pPr"), &raw("rPr"), &s.set_p, &s.set_r, &self.w.theme);
            // pPr、rPr 在样式里位于这些元素之前
            let tail = n.children().find(|c| ["tblPr", "trPr", "tcPr", "tblStylePr"].contains(&c.tag_name().name()));
            let at = tail.map_or(src[n.range()].rfind("</").map_or(n.range().end, |i| n.range().start + i), |t| t.range().start);
            for k in ["pPr", "rPr"] {
                if let Some(c) = child(n, k) {
                    edits.push((c.range(), String::new()));
                }
            }
            edits.push((at..at, p + &r));
        }
        let end = src.rfind("</w:styles>").ok_or("样式表格式不对")?;
        edits.push((end..end, extra));
        edits.sort_by_key(|e| (e.0.start, e.0.end));
        let mut out = src.clone();
        for (r, t) in edits.into_iter().rev() {
            out.replace_range(r, &t);
        }
        parse(&out)?;
        self.pkg.set(name, out);
        if !had {
            self.pkg.part_type(name, "styles");
            self.pkg.rel("styles", "styles.xml", false);
        }
        Ok(())
    }

    fn numbering(&mut self, a: &DocAttrs) -> Res<()> {
        let nums: Vec<&Num> = a.nums.iter().filter(|n| n.kind.is_some() && self.used_nums.contains(&n.id)).collect();
        if nums.is_empty() {
            return Ok(());
        }
        let name = "word/numbering.xml";
        let had = self.pkg.get(name).is_some();
        let mut src = self.pkg.text(name).filter(|t| t.contains("</w:numbering>")).unwrap_or(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><w:numbering xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"></w:numbering>".into(),
        );
        let mut next = parse(&src)?
            .root_element()
            .children()
            .filter_map(|c| attr(c, "abstractNumId")?.parse::<i64>().ok())
            .max()
            .unwrap_or(-1)
            + 1;
        for n in nums {
            let kind = if n.kind.as_deref() == Some("bullet") { "hybridMultilevel" } else { "multilevel" };
            let levels: String = n.levels.iter().enumerate().map(|(i, l)| {
                let left = l.left.unwrap_or(21.0);
                format!(
                    "<w:lvl w:ilvl=\"{i}\"><w:start w:val=\"{}\"/><w:numFmt w:val=\"{}\"/><w:lvlText w:val=\"{}\"/><w:lvlJc w:val=\"left\"/><w:pPr><w:ind w:left=\"{}\" w:hanging=\"{}\"/></w:pPr></w:lvl>",
                    l.start, esc(&l.fmt), esc(&l.text), (left * 20.0) as i64, (-l.first.unwrap_or(-21.0) * 20.0) as i64
                )
            }).collect();
            let abs = format!("<w:abstractNum w:abstractNumId=\"{next}\"><w:multiLevelType w:val=\"{kind}\"/>{levels}</w:abstractNum>");
            let num = format!("<w:num w:numId=\"{}\"><w:abstractNumId w:val=\"{next}\"/></w:num>", n.id);
            next += 1;
            let end = src.rfind("</w:numbering>").unwrap_or(0);
            let at = src.find("<w:num ").unwrap_or(end);
            src.insert_str(at, &abs);
            let end = src.rfind("</w:numbering>").unwrap_or(0);
            let at = src.find("<w:numIdMacAtCleanup").unwrap_or(end);
            src.insert_str(at, &num);
        }
        parse(&src)?;
        self.pkg.set(name, src);
        if !had {
            self.pkg.part_type(name, "numbering");
            self.pkg.rel("numbering", "numbering.xml", false);
        }
        Ok(())
    }
}
