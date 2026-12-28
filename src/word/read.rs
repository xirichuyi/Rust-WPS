//! 读取 docx。认识的内容变成可编辑节点，不认识的原样存进 pool，保存时写回。
use std::collections::HashMap;

use roxmltree::Node as X;
use serde_json::{Value, json};

use super::model::*;
use super::xml::*;

type Res<T> = Result<T, String>;

/// 原始 XML 片段。前端只拿到编号，既省流量，也避免粘贴内容注入 XML。
#[derive(Default)]
pub struct Pool {
    items: Vec<String>,
    index: HashMap<String, usize>,
}

impl Pool {
    pub fn add(&mut self, s: impl Into<String>) -> Value {
        let s = s.into();
        if s.is_empty() {
            return Value::Null;
        }
        let i = *self.index.entry(s.clone()).or_insert_with(|| {
            self.items.push(s);
            self.items.len()
        });
        json!(i)
    }
    pub fn get(&self, v: Option<&Value>) -> &str {
        v.and_then(Value::as_u64)
            .and_then(|i| self.items.get((i as usize).checked_sub(1)?))
            .map_or("", String::as_str)
    }
    pub fn of(&self, n: &Node, k: &str) -> &str {
        self.get(n.attrs.get(k))
    }
}

pub struct Loaded {
    pub doc: Node,
    pub pool: Pool,
    pub origins: HashMap<i64, (Node, String)>,
    pub theme: Theme,
    pub head: String,
    pub tail: String,
    pub sect: String,
}

struct Reader<'a> {
    src: &'a str,
    theme: Theme,
    pool: Pool,
    rels: HashMap<String, (String, String)>,
    /// 表格样式自带的边框
    borders: HashMap<String, String>,
    /// 目录样式 id -> 级别
    toc: HashMap<String, i64>,
}

pub fn load(p: &Package) -> Res<Loaded> {
    let src = p.text("word/document.xml").ok_or("这不是 Word 文档（缺少 document.xml）")?;
    let d = parse(&src)?;
    let root = d.root_element();
    let body = child(root, "body").ok_or("文档没有正文")?;
    if !src[root.range()].starts_with("<w:document") {
        return Err("这个文档的 XML 写法比较特殊，暂时打不开".into());
    }
    let theme = Theme::load(p);
    let (mut attrs, borders) = styles(p, &theme);
    let toc = attrs
        .styles
        .iter()
        .filter_map(|s| Some((s.id.clone(), s.name.to_lowercase().strip_prefix("toc ")?.trim().parse().ok()?)))
        .collect();
    let mut r = Reader { src: &src, theme, pool: Pool::default(), rels: p.rels(), borders, toc };
    let mut content = r.blocks(body, 0);
    let mut origins = HashMap::new();
    let mut nodes = vec![];
    for (i, (mut n, raw)) in content.drain(..).enumerate() {
        n.attrs.insert("k".into(), json!(i + 1));
        normalize(&mut n);
        origins.insert(i as i64 + 1, (n.clone(), raw));
        nodes.push(n);
    }
    if !nodes.last().is_some_and(|n| n.kind == "para") {
        nodes.push(Node::new("para", json!({}), vec![]));
    }
    let sect = body.children().filter(|c| c.tag_name().name() == "sectPr").last();
    attrs.nums = numbering(p);
    let mut sec = Section::default();
    for n in nodes.iter_mut().filter(|n| n.kind == "sect") {
        let raw = r.pool.of(n, "x").to_string();
        with_fragment(&format!("<w:x>{raw}</w:x>"), |x| section(p, x.first_element_child(), &r.rels, &mut sec));
        n.attrs.insert("sec".into(), json!(sec));
        normalize(n);
    }
    section(p, sect, &r.rels, &mut sec);
    attrs.page = page(sect, sec);
    attrs.page.even = p.text("word/settings.xml").and_then(|t| {
        let d = parse(&t).ok()?;
        let e = child(d.root_element(), "evenAndOddHeaders")?;
        Some(!matches!(attr(e, "val"), Some("0" | "false")))
    }).unwrap_or(false);
    let (first, last) = (body.first_child(), body.last_child());
    let (from, to) = match (first, last) {
        (Some(f), Some(l)) => (f.range().start, l.range().end),
        _ => return Err("文档没有正文".into()),
    };
    let mut doc = Node { kind: "doc".into(), attrs: map(json!(attrs)), content: nodes, ..Default::default() };
    normalize(&mut doc);
    Ok(Loaded {
        doc,
        origins,
        head: src[..from].into(),
        tail: src[to..].into(),
        sect: sect.map(|s| src[s.range()].to_string()).unwrap_or_default(),
        theme: r.theme,
        pool: r.pool,
    })
}

fn name<'a>(n: X<'a, '_>) -> &'a str {
    n.tag_name().name()
}

fn field_step(n: X) -> i32 {
    // 只看直接子元素
    n.children()
        .filter(|c| name(*c) == "fldChar")
        .map(|c| match attr(c, "fldCharType") {
            Some("begin") => 1,
            Some("end") => -1,
            _ => 0,
        })
        .sum()
}
fn fields(n: X) -> i32 {
    n.descendants().filter(|c| name(*c) == "r").map(field_step).sum()
}

/// 一段 XML 里能读出来的文字。
fn plain(n: X) -> String {
    let mut out = String::new();
    fn go(n: X, out: &mut String) {
        for c in n.children() {
            match name(c) {
                "t" => out.push_str(c.text().unwrap_or("")),
                "tab" if name(n) == "r" => out.push('\t'),
                "br" | "cr" => out.push('\n'),
                "Fallback" | "instrText" | "pPr" | "rPr" | "delText" => {}
                "p" => {
                    if !out.is_empty() {
                        out.push('\n');
                    }
                    go(c, out);
                }
                _ => go(c, out),
            }
        }
    }
    go(n, &mut out);
    out
}

impl Reader<'_> {
    fn raw(&self, n: X) -> String {
        self.src[n.range()].to_string()
    }
    fn raw_child(&self, n: X, k: &str) -> String {
        child(n, k).map(|c| self.raw(c)).unwrap_or_default()
    }

    fn blocks(&mut self, parent: X, depth: usize) -> Vec<(Node, String)> {
        let mut out: Vec<(Node, String)> = vec![];
        let mut pending = String::new();
        let kids: Vec<X> = parent.children().filter(|c| c.is_element()).collect();
        let mut i = 0;
        while i < kids.len() {
            let n = kids[i];
            i += 1;
            let raw = self.raw(n);
            // 跨段落的域（常见于目录）整体保留
            if matches!(name(n), "p" | "tbl" | "sdt") {
                let mut open = fields(n);
                // 整个目录域写在一段里的（“右键更新目录”之类的占位）也是目录
                if open != 0 || name(n) == "p" && toc_code(n).is_some() {
                    let mut j = i;
                    while open > 0 && j < kids.len() && name(kids[j]) != "sectPr" {
                        open += fields(kids[j]);
                        j += 1;
                    }
                    let group = if open == 0 { &kids[i - 1..j] } else { &kids[i - 1..i] };
                    // 分节符只允许在最后一段（目录后面紧跟分节很常见），单独拿出来
                    let (last, front) = (group[group.len() - 1], &group[..group.len() - 1]);
                    if !front.iter().any(|g| sect_in(*g).is_some()) {
                        let sect = sect_in(last);
                        let mut end = self.raw(last);
                        if let Some(s) = sect {
                            let o = last.range().start;
                            end.replace_range(s.range().start - o..s.range().end - o, "");
                        }
                        let xml: String = front.iter().map(|g| self.raw(*g)).collect::<String>() + &end;
                        let toc = toc_code(group[0]);
                        match toc {
                            Some(code) if open == 0 => {
                                let (title, xml) = self.toc_title(group[0], &xml);
                                if let Some(t) = title {
                                    out.push(t);
                                }
                                out.push(self.toc_block(std::mem::take(&mut pending) + &xml, group, &code));
                            }
                            _ => {
                                let text = group.iter().map(|g| plain(*g)).collect::<Vec<_>>().join("\n");
                                out.push(self.raw_block(std::mem::take(&mut pending) + &xml, text));
                            }
                        }
                        if let Some(s) = sect {
                            out.push((Node::new("sect", json!({"x": self.pool.add(self.raw(s))}), vec![]), String::new()));
                        }
                        i = i - 1 + group.len();
                        continue;
                    }
                }
            }
            match name(n) {
                "p" => {
                    let (node, raw, sect) = self.para(n, &pending);
                    out.push((node, std::mem::take(&mut pending) + &raw));
                    if let Some(s) = sect {
                        out.push((Node::new("sect", json!({"x": self.pool.add(s)}), vec![]), String::new()));
                    }
                }
                "tbl" if depth < 8 => match self.table(n, depth) {
                    Some(t) => out.push((t, raw)),
                    None => out.push(self.raw_block(raw, plain(n))),
                },
                "sdt" if depth < 8 => {
                    let toc = n.descendants().any(|d| {
                        name(d) == "docPartGallery" && attr(d, "val").is_some_and(|v| v.contains("Contents"))
                    });
                    let inner = child(n, "sdtContent").filter(|c| c.first_element_child().is_some());
                    match inner {
                        Some(c) if toc && !n.descendants().any(|d| name(d) == "sectPr") => {
                            let paras: Vec<X> = c.descendants().filter(|d| name(*d) == "p").collect();
                            let code = n.descendants().filter(|d| name(*d) == "instrText").filter_map(|d| d.text()).find(|t| t.trim().starts_with("TOC")).unwrap_or("TOC").trim().to_string();
                            out.push(self.toc_block(raw, &paras, &code));
                        }
                        Some(c) if !toc && !n.descendants().any(|d| name(d) == "sectPr") => {
                            let kids = self.blocks(c, depth + 1).into_iter().map(|b| b.0).collect::<Vec<_>>();
                            let open = &self.src[n.range().start..c.first_child().map_or(c.range().end, |f| f.range().start)];
                            let close = &self.src[c.last_child().map_or(c.range().end, |f| f.range().end)..n.range().end];
                            let x = self.pool.add(format!("{open}\0{close}"));
                            if kids.is_empty() {
                                out.push(self.raw_block(raw, plain(n)));
                            } else {
                                out.push((Node::new("group", json!({"x": x}), kids), raw));
                            }
                        }
                        _ => out.push(self.raw_block(raw, plain(n))),
                    }
                }
                "sectPr" | "proofErr" | "tcPr" => {}
                "bookmarkStart" | "bookmarkEnd" | "commentRangeStart" | "commentRangeEnd"
                | "permStart" | "permEnd" => pending += &raw,
                _ => out.push(self.raw_block(raw, plain(n))),
            }
        }
        out
    }

    fn raw_block(&mut self, xml: String, text: String) -> (Node, String) {
        let x = self.pool.add(xml.as_str());
        (Node::new("rawblock", json!({"x": x, "text": text.trim_matches('\n')}), vec![]), xml)
    }

    /// “目录”两个字和目录域常写在同一段里，拆成标题和目录两块。
    fn toc_title(&mut self, p: X, xml: &str) -> (Option<(Node, String)>, String) {
        let none = (None, xml.to_string());
        let kids: Vec<X> = p.children().filter(|c| c.is_element()).collect();
        let kind = |c: &X, k: &str| c.children().any(|f| name(f) == "fldChar" && attr(f, "fldCharType") == Some(k));
        let (Some(b), Some(s)) = (kids.iter().position(|c| kind(c, "begin")), kids.iter().position(|c| kind(c, "separate"))) else { return none };
        let title: String = kids[..b].iter().filter(|c| name(**c) != "pPr").map(|c| plain(*c)).collect();
        let rest: String = kids[s + 1..].iter().map(|c| plain(*c)).collect();
        let after = &xml[p.range().len()..];
        if title.trim().is_empty() || !rest.trim().is_empty() || !after.starts_with("<w:p") {
            return none;
        }
        let field: String = kids[b..=s].iter().map(|c| self.raw(*c)).collect();
        // 域的开头移到第一条目录的段落属性之后
        let at = match (after.find("</w:pPr>"), after.find("<w:r")) {
            (Some(e), Some(r)) if e < r || after[..e].contains("<w:pPr") => e + 8,
            _ => return none,
        };
        let (mut node, _, _) = self.para(p, "");
        node.content.pop(); // 没闭合的域
        let raw = format!("{}{}</w:p>", &self.src[p.range().start..kids[0].range().start], kids[..b].iter().map(|c| self.raw(*c)).collect::<String>());
        (Some((node, raw)), format!("{}{field}{}", &after[..at], &after[at..]))
    }

    fn toc_block(&mut self, xml: String, paras: &[X], code: &str) -> (Node, String) {
        let (mut items, mut px, mut lead) = (vec![], [Value::Null, Value::Null, Value::Null], String::new());
        for p in paras {
            let level = child(*p, "pPr").and_then(|q| val(q, "pStyle")).and_then(|s| self.toc.get(s)).copied();
            let text = plain(*p);
            let Some((t, page)) = text.rsplit_once('\t') else {
                if items.is_empty() && !text.trim().is_empty() && !plain(*p).is_empty() && paras.len() > 1 && xml.starts_with("<w:sdt") {
                    lead += &self.raw(*p);
                }
                continue;
            };
            let l = level.unwrap_or(1).clamp(1, 9);
            if let Some(slot) = px.get_mut(l as usize - 1).filter(|s| s.is_null()) {
                *slot = self.pool.add(self.raw_child(*p, "pPr"));
            }
            items.push(json!([l, t.replace('\t', " ").trim(), page.trim()]));
        }
        let px: Vec<Value> = px.into_iter().map(|v| if v.is_null() { json!(0) } else { v }).collect();
        let x = self.pool.add(xml.as_str());
        let lead_text = with_fragment(&format!("<w:x>{lead}</w:x>"), plain).unwrap_or_default();
        let a = json!({"x": x, "items": items, "code": code, "px": px, "lead": self.pool.add(lead), "title": (!lead_text.is_empty()).then_some(lead_text)});
        (Node::new("toc", a, vec![]), xml)
    }

    fn para(&mut self, n: X, before: &str) -> (Node, String, Option<String>) {
        let ppr = child(n, "pPr");
        let mut attrs = map(json!(read_para(ppr)));
        let start = n.range().start;
        let mut raw = self.raw(n);
        let mut ppr_raw = ppr.map(|p| self.raw(p)).unwrap_or_default();
        let sect = ppr.and_then(|p| child(p, "sectPr"));
        if let (Some(s), Some(p)) = (sect, ppr) {
            let r = s.range();
            raw.replace_range(r.start - start..r.end - start, "");
            let o = p.range().start;
            ppr_raw.replace_range(r.start - o..r.end - o, "");
        }
        attrs.insert("x".into(), self.pool.add(ppr_raw));

        let mut items = vec![];
        self.inlines(n, &[], &mut items);
        // 段首段尾看不见的标记（书签、批注范围）挪到段落属性里，不妨碍光标
        let hidden = |n: &Node| n.kind == "raw" && n.str("text").is_none() && n.str("label").is_none();
        let lead = items.iter().take_while(|n| hidden(n)).count();
        let pre: String = items.drain(..lead).map(|n| self.pool.of(&n, "x").to_string()).collect();
        let trail = items.iter().rev().take_while(|n| hidden(n)).count();
        let post: String =
            items.drain(items.len() - trail..).map(|n| self.pool.of(&n, "x").to_string()).collect();
        attrs.insert("pre".into(), self.pool.add(before.to_string() + &pre));
        attrs.insert("post".into(), self.pool.add(post));
        attrs.retain(|_, v| !v.is_null());
        let node = Node { kind: "para".into(), attrs, content: items, ..Default::default() };
        (node, raw, sect.map(|s| self.raw(s)))
    }

    /// outer: 外层标记（链接、修订等）
    fn inlines(&mut self, n: X, outer: &[Mark], out: &mut Vec<Node>) {
        let mut field: Option<(i32, String, String, bool)> = None; // 深度、XML、结果文字、已到结果
        for c in n.children().filter(|c| c.is_element()) {
            let raw = self.raw(c);
            let step = if name(c) == "r" { field_step(c) } else { 0 };
            if let Some((depth, xml, text, shown)) = &mut field {
                xml.push_str(&raw);
                *depth += step;
                if *shown {
                    text.push_str(&plain(c));
                }
                let sep = c.children().any(|k| name(k) == "fldChar" && attr(k, "fldCharType") == Some("separate"));
                *shown |= sep;
                if *depth <= 0 {
                    let (_, xml, text, _) = field.take().unwrap_or_default();
                    let code = parse_field(&xml);
                    let mut a = json!({"x": self.pool.add(xml), "text": text});
                    if text.is_empty() {
                        a = json!({"x": a["x"], "label": code});
                    }
                    out.push(Node { marks: outer.to_vec(), ..Node::new("raw", a, vec![]) });
                }
                continue;
            }
            if step > 0 {
                field = Some((step, raw, String::new(), false));
                continue;
            }
            match name(c) {
                "r" => self.run(c, outer, out),
                "pPr" | "proofErr" => {}
                "bookmarkStart" if attr(c, "name") == Some("_GoBack") => {}
                "hyperlink" => {
                    let href = match (attr(c, "id").and_then(|i| self.rels.get(i)), attr(c, "anchor")) {
                        (Some((t, _)), _) => t.clone(),
                        (_, Some(a)) => format!("#{a}"),
                        _ => String::new(),
                    };
                    let x = self.wrap(c, c);
                    let mut m = vec![Mark::new("link", json!({"href": href, "x": x}))];
                    m.extend(outer.iter().filter(|m| m.kind != "link").cloned());
                    self.inlines(c, &m, out);
                }
                "ins" | "moveTo" | "smartTag" | "sdt" | "customXml" => {
                    let inner = if name(c) == "sdt" { child(c, "sdtContent") } else { Some(c) };
                    let Some(inner) = inner.filter(|i| i.first_element_child().is_some()) else {
                        self.keep(&raw, c, outer, out);
                        continue;
                    };
                    let old = outer.iter().find(|m| m.kind == "wrap").map(|m| self.pool.get(m.attrs.get("x")).to_string());
                    let mut x = self.wrap(c, inner);
                    if let Some((o, c)) = old.as_deref().and_then(|o| o.split_once('\0')) {
                        let (o2, c2) = self.pool.get(Some(&x)).split_once('\0').unwrap_or_default();
                        let both = format!("{o}{o2}\0{c2}{c}");
                        x = self.pool.add(both);
                    }
                    let kind = matches!(name(c), "ins" | "moveTo").then_some("ins");
                    let mut m: Vec<Mark> = outer.iter().filter(|m| m.kind == "link").cloned().collect();
                    m.push(Mark::new("wrap", json!({"x": x, "kind": kind})));
                    self.inlines(inner, &m, out);
                }
                _ => self.keep(&raw, c, outer, out),
            }
        }
        if let Some((_, xml, text, _)) = field {
            let a = json!({"x": self.pool.add(xml), "text": text});
            out.push(Node { marks: outer.to_vec(), ..Node::new("raw", a, vec![]) });
        }
    }

    fn wrap(&mut self, n: X, inner: X) -> Value {
        let (Some(f), Some(l)) = (inner.first_child(), inner.last_child()) else { return Value::Null };
        let open = &self.src[n.range().start..f.range().start];
        let close = &self.src[l.range().end..n.range().end];
        self.pool.add(format!("{open}\0{close}"))
    }

    /// 不认识的行内内容：原样保留，尽量显示其中的文字。
    fn keep(&mut self, raw: &str, n: X, outer: &[Mark], out: &mut Vec<Node>) {
        let has = |k: &[&str]| n.descendants().any(|d| k.contains(&name(d)));
        let mut text = plain(n);
        let label = if matches!(name(n), "del" | "moveFrom") {
            text = n.descendants().filter(|d| name(*d) == "delText").filter_map(|d| d.text()).collect();
            Some("删除的文字")
        } else if has(&["oMath"]) {
            Some("公式")
        } else if has(&["chart"]) {
            Some("图表")
        } else if has(&["txbxContent"]) {
            Some("文本框")
        } else if has(&["OLEObject", "object"]) {
            Some("嵌入对象")
        } else if has(&["footnoteReference", "endnoteReference"]) {
            Some("脚注")
        } else if has(&["commentReference"]) {
            Some("批注")
        } else if has(&["drawing", "pict"]) {
            Some("图形")
        } else {
            None
        };
        let text = (!text.is_empty()).then_some(text);
        let a = json!({"x": self.pool.add(raw), "text": text, "label": label});
        out.push(Node { marks: outer.to_vec(), ..Node::new("raw", a, vec![]) });
    }

    fn run(&mut self, r: X, outer: &[Mark], out: &mut Vec<Node>) {
        let rpr = child(r, "rPr");
        let rpr_raw = rpr.map(|p| self.raw(p)).unwrap_or_default();
        let mut marks = outer.to_vec();
        marks.extend(read_run(rpr, &self.theme).marks());
        if let Some(s) = rpr.and_then(|p| val(p, "rStyle")) {
            marks.push(Mark::new("cs", json!({"v": s})));
        }
        if !rpr_raw.is_empty() {
            marks.push(Mark::new("rpr", json!({"x": self.pool.add(rpr_raw.as_str())})));
        }
        for c in r.children().filter(|c| c.is_element()) {
            let node = |k: &str, a: Value| Node { marks: marks.clone(), ..Node::new(k, a, vec![]) };
            match name(c) {
                "t" => push_text(out, c.text().unwrap_or(""), &marks),
                "tab" => push_text(out, "\t", &marks),
                "noBreakHyphen" => push_text(out, "\u{2011}", &marks),
                "softHyphen" => push_text(out, "\u{ad}", &marks),
                "br" if attr(c, "type") == Some("page") => out.push(node("br", json!({"page": true}))),
                "br" if attr(c, "type") != Some("column") => out.push(node("br", json!({}))),
                "cr" => out.push(node("br", json!({}))),
                "rPr" | "lastRenderedPageBreak" => {}
                _ => {
                    let raw = self.raw(c);
                    if name(c) == "drawing"
                        && let Some(a) = self.image(c, &raw)
                    {
                        out.push(node("image", a));
                        continue;
                    }
                    self.keep(&format!("<w:r>{rpr_raw}{raw}</w:r>"), c, outer, out);
                }
            }
        }
    }

    fn image(&mut self, n: X, raw: &str) -> Option<Value> {
        let mut blips = n.descendants().filter(|d| name(*d) == "blip");
        let (blip, None) = (blips.next()?, blips.next()) else { return None };
        if n.descendants().any(|d| matches!(name(d), "txbxContent" | "wgp" | "wpc")) {
            return None;
        }
        let (target, _) = self.rels.get(attr(blip, "embed")?)?;
        let src = match target.strip_prefix('/') {
            Some(t) => t.to_string(),
            None => format!("word/{target}"),
        };
        let ext = n.descendants().find(|d| name(*d) == "extent")?;
        let emu = |k: &str| attr(ext, k)?.parse::<f64>().ok().map(|v| (v / 1270.0).round() / 10.0);
        let alt = n.descendants().find(|d| name(*d) == "docPr").and_then(|d| attr(d, "descr"));
        // 浮在文字上方或下方的图不占行高，只记下偏移量供显示
        let float = n.descendants().any(|d| name(d) == "wrapNone").then(|| {
            let off = |k: &str| {
                let p = n.descendants().find(|d| name(*d) == k)?;
                let near = matches!(attr(p, "relativeFrom"), Some("column" | "character" | "paragraph" | "line"));
                child(p, "posOffset")?.text()?.trim().parse::<f64>().ok().filter(|_| near).map(|v| (v / 1270.0).round() / 10.0)
            };
            json!([off("positionH").unwrap_or(0.0), off("positionV").unwrap_or(0.0)])
        });
        Some(json!({"fl": float, "src": src, "w": emu("cx")?, "h": emu("cy")?, "x": self.pool.add(raw), "alt": alt.filter(|a| !a.is_empty())}))
    }

    fn table(&mut self, t: X, depth: usize) -> Option<Node> {
        let grid: Vec<f64> = child(t, "tblGrid")?
            .children()
            .filter(|c| name(*c) == "gridCol")
            .map(|c| pt(attr(c, "w")).unwrap_or(0.0))
            .collect();
        struct Cell {
            node: Node,
            col: usize,
            span: usize,
            merge: Option<bool>, // Some(true) 起始，Some(false) 延续
        }
        let mut rows: Vec<(Node, Vec<Cell>)> = vec![];
        for r in t.children().filter(|c| c.is_element()) {
            match name(r) {
                "tr" => {}
                "tblPr" | "tblGrid" | "bookmarkStart" | "bookmarkEnd" => continue,
                _ => return None, // 行级内容控件、修订等，整表保留
            }
            let trpr = child(r, "trPr");
            let skip = |k| trpr.and_then(|p| val(p, k)).and_then(|v| v.parse::<usize>().ok()).unwrap_or(0);
            if skip("gridBefore") > 0 || skip("gridAfter") > 0 {
                return None;
            }
            let (mut cells, mut col) = (vec![], 0);
            for c in r.children().filter(|c| c.is_element()) {
                match name(c) {
                    "tc" => {}
                    "trPr" | "tblPrEx" | "bookmarkStart" | "bookmarkEnd" => continue,
                    _ => return None,
                }
                let pr = child(c, "tcPr");
                if pr.is_some_and(|p| child(p, "hMerge").is_some()) {
                    return None;
                }
                let span = pr.and_then(|p| val(p, "gridSpan")).and_then(|v| v.parse().ok()).unwrap_or(1).max(1);
                let merge = pr.and_then(|p| child(p, "vMerge")).map(|m| attr(m, "val") == Some("restart"));
                let mut kids: Vec<Node> = self.blocks(c, depth + 1).into_iter().map(|b| b.0).collect();
                if kids.is_empty() {
                    kids.push(Node::new("para", json!({}), vec![]));
                }
                let px = grid.get(col..col + span)?.iter().map(|w| (w * 96.0 / 72.0).round().max(10.0)).collect::<Vec<_>>();
                let attrs = json!({
                    "colspan": span, "rowspan": 1, "colwidth": px,
                    "bg": pr.and_then(|p| child(p, "shd")).and_then(|s| hex(attr(s, "fill"))),
                    "va": pr.and_then(|p| val(p, "vAlign")).filter(|v| ["center", "bottom"].contains(v)),
                    "bd": cell_borders(pr.and_then(|p| child(p, "tcBorders"))),
                    "x": self.pool.add(self.raw_child(c, "tcPr")),
                });
                cells.push(Cell { node: Node::new("cell", attrs, kids), col, span, merge });
                col += span;
            }
            if col != grid.len() {
                return None;
            }
            let height = trpr.and_then(|p| child(p, "trHeight"));
            let exact = height.is_some_and(|h| attr(h, "hRule") == Some("exact"));
            let row = json!({"ht": height.and_then(|h| pt(attr(h, "val"))), "hx": exact.then_some(true), "x": self.pool.add(self.raw_child(r, "trPr")), "head": trpr.and_then(|p| child(p, "tblHeader")).is_some().then_some(true)});
            rows.push((Node::new("row", row, vec![]), cells));
        }
        if rows.is_empty() {
            return None;
        }
        // 纵向合并：把延续的单元格折叠到起始单元格的 rowspan 里
        for r in 0..rows.len() {
            for c in 0..rows[r].1.len() {
                if rows[r].1[c].merge == Some(false) {
                    continue;
                }
                let (col, span) = (rows[r].1[c].col, rows[r].1[c].span);
                let mut n = 1;
                if rows[r].1[c].merge == Some(true) {
                    while rows.get(r + n).is_some_and(|x| {
                        x.1.iter().any(|k| k.col == col && k.span == span && k.merge == Some(false))
                    }) {
                        n += 1;
                    }
                }
                for row in &mut rows[r + 1..r + n] {
                    for k in row.1.iter_mut().filter(|k| k.col == col) {
                        k.merge = None;
                        k.span = 0; // 标记为已折叠
                    }
                }
                rows[r].1[c].node.attrs.insert("rowspan".into(), json!(n));
            }
        }
        if rows.iter().any(|r| r.1.iter().all(|c| c.span == 0)) {
            return None;
        }
        let content = rows
            .into_iter()
            .map(|(mut row, cells)| {
                row.content = cells.into_iter().filter(|c| c.span > 0).map(|c| c.node).collect();
                row
            })
            .collect();
        let pr = child(t, "tblPr");
        let style = pr.and_then(|p| val(p, "tblStyle"));
        let own = pr.and_then(|p| child(p, "tblBorders")).map(table_borders);
        let bd = own.or_else(|| self.borders.get(style?).cloned()).unwrap_or("000000".into());
        let align = pr.and_then(|p| val(p, "jc")).filter(|j| ["center", "right"].contains(j));
        Some(Node::new("table", json!({"bd": bd, "align": align, "x": self.pool.add(self.raw_child(t, "tblPr"))}), content))
    }
}

fn parse_field(xml: &str) -> String {
    with_fragment(&format!("<w:x>{xml}</w:x>"), |n| {
        n.descendants().filter(|d| name(*d) == "instrText").filter_map(|d| d.text()).collect::<String>()
    })
    .map(|s| format!("域：{}", s.trim()))
    .unwrap_or("域".into())
}

pub fn push_text(out: &mut Vec<Node>, t: &str, marks: &[Mark]) {
    if t.is_empty() {
        return;
    }
    if let Some(l) = out.last_mut().filter(|l| l.kind == "text" && l.marks == marks) {
        l.text.get_or_insert_default().push_str(t);
    } else {
        out.push(Node::text(t, marks.to_vec()));
    }
}

fn line(n: Option<X>) -> char {
    match n.and_then(|n| attr(n, "val")) {
        None => '-',
        Some("nil" | "none") => '0',
        _ => '1',
    }
}
/// 上右下左 + 内部横线、竖线
pub fn table_borders(b: X) -> String {
    let side = |a: &str, z: &str| line(child(b, a).or_else(|| child(b, z)));
    [side("top", "top"), side("right", "end"), side("bottom", "bottom"), side("left", "start"), side("insideH", "insideH"), side("insideV", "insideV")]
        .iter()
        .map(|c| if *c == '1' { '1' } else { '0' })
        .collect()
}
pub fn cell_borders(b: Option<X>) -> Option<String> {
    let b = b?;
    let side = |a: &str, z: &str| line(child(b, a).or_else(|| child(b, z)));
    let s: String = [side("top", "top"), side("right", "end"), side("bottom", "bottom"), side("left", "start")].iter().collect();
    (s != "----").then_some(s)
}

fn styles(p: &Package, theme: &Theme) -> (DocAttrs, HashMap<String, String>) {
    let mut a = DocAttrs::default();
    let mut borders = HashMap::new();
    let mut bases = HashMap::new();
    let t = p.text("word/styles.xml").unwrap_or_default();
    if let Ok(d) = parse(&t) {
        let root = d.root_element();
        if let Some(def) = child(root, "docDefaults") {
            a.def_r = read_run(child(def, "rPrDefault").and_then(|n| child(n, "rPr")), theme);
            a.def_p = read_para(child(def, "pPrDefault").and_then(|n| child(n, "pPr")));
        }
        for s in root.children().filter(|c| name(*c) == "style") {
            let (Some(id), Some(kind)) = (attr(s, "styleId"), attr(s, "type")) else { continue };
            let base = val(s, "basedOn").map(str::to_string);
            if kind == "table" {
                if let Some(b) = child(s, "tblPr").and_then(|n| child(n, "tblBorders")) {
                    borders.insert(id.to_string(), table_borders(b));
                } else if let Some(b) = base {
                    bases.insert(id.to_string(), b);
                }
                continue;
            }
            if kind != "paragraph" && kind != "character" {
                continue;
            }
            a.styles.push(Style {
                id: id.into(),
                name: val(s, "name").unwrap_or(id).into(),
                kind: kind.into(),
                base,
                default: matches!(attr(s, "default"), Some("1" | "true")),
                hidden: child(s, "semiHidden").is_some() || val(s, "name").is_some_and(|n| n.starts_with("toc ")),
                p: {
                    let p = read_para(child(s, "pPr"));
                    // 内置标题样式即使没写大纲级别也算标题
                    let level = val(s, "name").and_then(|n| n.to_lowercase().strip_prefix("heading ")?.parse::<i64>().ok());
                    Para { style: None, ol: p.ol.or(level.map(|l| l - 1)), ..p }
                },
                r: read_run(child(s, "rPr"), theme),
                ..Default::default()
            });
        }
    }
    for (id, b) in &bases {
        let mut b = Some(b);
        for _ in 0..10 {
            let Some(k) = b else { break };
            if let Some(v) = borders.get(k).cloned() {
                borders.insert(id.clone(), v);
                break;
            }
            b = bases.get(k);
        }
    }
    a.def_r.size.get_or_insert(10.0);
    if !a.styles.iter().any(|s| s.default && s.kind == "paragraph") {
        a.styles.insert(0, Style { id: "WpsNormal".into(), name: "Normal".into(), kind: "paragraph".into(), default: true, added: true, ..Default::default() });
    }
    // 常用样式缺失时补上，用到才写入文件
    let normal = a.styles.iter().find(|s| s.default && s.kind == "paragraph").map(|s| s.id.clone());
    for (i, (n, size, before, after, align)) in [
        ("Title", 22.0, 12.0, 12.0, Some("center")),
        ("heading 1", 16.0, 17.0, 16.5, None),
        ("heading 2", 15.0, 13.0, 13.0, None),
        ("heading 3", 14.0, 13.0, 13.0, None),
    ]
    .into_iter()
    .enumerate()
    {
        if a.styles.iter().any(|s| s.name.eq_ignore_ascii_case(n)) {
            continue;
        }
        let ol = n.strip_prefix("heading ").and_then(|l| l.parse::<i64>().ok()).map(|l| l - 1);
        let p = Para { ol, before: Some(before), after: Some(after), align: align.map(Into::into), ..Default::default() };
        let r = Run { b: Some(true), size: Some(size), ..Default::default() };
        a.styles.push(Style {
            id: format!("WpsStyle{i}"), name: n.into(), kind: "paragraph".into(), base: normal.clone(),
            added: true, set_p: p.clone(), set_r: r.clone(), p, r, ..Default::default()
        });
    }
    (a, borders)
}

fn numbering(p: &Package) -> Vec<Num> {
    let t = p.text("word/numbering.xml").unwrap_or_default();
    let Ok(d) = parse(&t) else { return vec![] };
    let root = d.root_element();
    let level = |l: X| {
        let ind = read_para(child(l, "pPr"));
        Level {
            fmt: val(l, "numFmt").unwrap_or("decimal").into(),
            text: val(l, "lvlText").unwrap_or("").into(),
            start: val(l, "start").and_then(|v| v.parse().ok()).unwrap_or(1),
            left: ind.left,
            first: ind.first,
            lgl: on(l, "isLgl").unwrap_or(false),
        }
    };
    let abs: HashMap<&str, Vec<Level>> = root
        .children()
        .filter(|c| name(*c) == "abstractNum")
        .filter_map(|a| {
            Some((attr(a, "abstractNumId")?, a.children().filter(|c| name(*c) == "lvl").map(level).collect()))
        })
        .collect();
    root.children()
        .filter(|c| name(*c) == "num")
        .filter_map(|n| {
            let a = val(n, "abstractNumId")?;
            let id = attr(n, "numId")?;
            let (mut levels, mut group) = (abs.get(a).cloned().unwrap_or_default(), a.to_string());
            for o in n.children().filter(|c| name(*c) == "lvlOverride") {
                let Some(l) = attr(o, "ilvl").and_then(|v| v.parse::<usize>().ok()).and_then(|i| levels.get_mut(i)) else { continue };
                if let Some(v) = child(o, "lvl") {
                    *l = level(v);
                }
                if let Some(s) = val(o, "startOverride").and_then(|v| v.parse().ok()) {
                    l.start = s;
                    group = format!("n{id}");
                }
            }
            Some(Num { id: id.parse().ok()?, group, levels, kind: None })
        })
        .collect()
}

fn page(sect: Option<X>, sec: Section) -> Page {
    let mut g = Page { w: 595.3, h: 841.9, top: 72.0, right: 90.0, bottom: 72.0, left: 90.0, ..Default::default() };
    // 页码由界面自己画，这里只留其余文字
    let bare = |t: &str| {
        let t = t.replace([F_PAGE, F_PAGES], "");
        if t.chars().any(|c| !c.is_whitespace() && c != '-' && c != '—') { t.trim().to_string() } else { String::new() }
    };
    (g.header, g.footer, g.page_num) = (bare(&sec.hd[0]), bare(&sec.ft[0]), sec.ft[0].contains(F_PAGE));
    g.sec = sec;
    let Some(s) = sect else { return g };
    if let Some(z) = child(s, "pgSz") {
        g.w = pt(attr(z, "w")).filter(|v| *v > 50.0).unwrap_or(g.w);
        g.h = pt(attr(z, "h")).filter(|v| *v > 50.0).unwrap_or(g.h);
    }
    if let Some(m) = child(s, "pgMar") {
        for (k, v) in [("top", &mut g.top), ("right", &mut g.right), ("bottom", &mut g.bottom), ("left", &mut g.left), ("gutter", &mut g.gutter)] {
            *v = pt(attr(m, k)).map_or(*v, f64::abs);
        }
    }
    g.grid = child(s, "docGrid")
        .filter(|d| matches!(attr(*d, "type"), Some("lines" | "linesAndChars")))
        .and_then(|d| pt(attr(d, "linePitch")));
    g
}

/// 更新成这一节的设置。没有写的页眉页脚沿用上一节。
fn section(p: &Package, sect: Option<X>, rels: &HashMap<String, (String, String)>, s: &mut Section) {
    let num = sect.and_then(|x| child(x, "pgNumType"));
    s.kind = sect.and_then(|x| val(x, "type")).unwrap_or("nextPage").into();
    s.start = num.and_then(|n| attr(n, "start")).and_then(|v| v.parse().ok());
    s.fmt = num.and_then(|n| attr(n, "fmt")).unwrap_or("decimal").into();
    let Some(x) = sect else { return };
    s.first = child(x, "titlePg").is_some_and(|t| !matches!(attr(t, "val"), Some("0" | "false")));
    for r in x.children() {
        let slot = match name(r) {
            "headerReference" => &mut s.hd,
            "footerReference" => &mut s.ft,
            _ => continue,
        };
        let i = match attr(r, "type") {
            Some("even") => 1,
            Some("first") => 2,
            _ => 0,
        };
        let part = attr(r, "id").and_then(|i| rels.get(i)).and_then(|(t, _)| p.text(&format!("word/{t}"))).unwrap_or_default();
        slot[i] = parse(&part).map(|d| header_text(d.root_element())).unwrap_or_default();
    }
}

fn sect_in<'a, 'i>(g: X<'a, 'i>) -> Option<X<'a, 'i>> {
    g.descendants().find(|d| name(*d) == "sectPr")
}

fn header_text(root: X) -> String {
    #[derive(Default)]
    struct S {
        out: String,
        code: Vec<String>,
        hide: usize, // 域代码或已用占位符代替的结果
    }
    fn mark(code: &str) -> Option<char> {
        let c = code.trim().to_uppercase();
        let ref_num = c.starts_with("STYLEREF") && (c.contains("\\N") || c.contains("\\R") || c.contains("\\W"));
        match c.split_whitespace().next()? {
            "PAGE" => Some(F_PAGE),
            "NUMPAGES" | "SECTIONPAGES" => Some(F_PAGES),
            "STYLEREF" if ref_num => Some(F_CHAPTER_NUM),
            "STYLEREF" => Some(F_CHAPTER),
            _ => None,
        }
    }
    fn go(n: X, s: &mut S) {
        for c in n.children() {
            match name(c) {
                "Fallback" | "pPr" | "rPr" => {}
                "p" => {
                    if !s.out.is_empty() && !s.out.ends_with('\n') {
                        s.out.push('\n');
                    }
                    go(c, s);
                }
                "fldSimple" => match attr(c, "instr").and_then(mark) {
                    Some(m) => s.out.push(m),
                    None => go(c, s),
                },
                "fldChar" => match attr(c, "fldCharType") {
                    Some("begin") => {
                        s.code.push(String::new());
                        s.hide += 1;
                    }
                    Some("separate") => {
                        if let Some(m) = s.code.last().and_then(|c| mark(c)) {
                            s.out.push(m);
                        } else {
                            s.hide = s.hide.saturating_sub(1);
                            if let Some(c) = s.code.last_mut() {
                                c.clear();
                            }
                        }
                    }
                    Some("end") => {
                        if s.code.pop().is_some_and(|c| !c.is_empty()) {
                            s.hide = s.hide.saturating_sub(1);
                        }
                    }
                    _ => {}
                },
                "instrText" => {
                    if let Some(l) = s.code.last_mut() {
                        l.push_str(c.text().unwrap_or(""));
                    }
                }
                "t" if s.hide == 0 => s.out.push_str(c.text().unwrap_or("")),
                "tab" if s.hide == 0 && name(n) == "r" => s.out.push(' '),
                _ => go(c, s),
            }
        }
    }
    let mut s = S::default();
    go(root, &mut s);
    s.out.trim().to_string()
}

/// 章节目录的域代码。图目录、表目录（\\c、\\a）不是按标题生成的，不算。
fn toc_code(n: X) -> Option<String> {
    let code: String = n.descendants().filter(|d| name(*d) == "instrText").filter_map(|d| d.text()).collect();
    let code = code.split("PAGEREF").next()?.split("HYPERLINK").next()?.trim().to_string();
    (code.starts_with("TOC") && !code.contains("\\c") && !code.contains("\\a")).then_some(code)
}
