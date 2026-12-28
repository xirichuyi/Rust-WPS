//! 把一份文档里的图片、公式、图表、脚注搬进另一份文档。
use std::collections::HashMap;

use serde_json::{Value, json};

use super::Word;
use super::model::*;
use super::xml::*;

pub enum Raw {
    Text(String, bool),
    Node(Node),
    None,
}

pub struct Import<'a> {
    src: &'a Word,
    out: &'a mut Word,
    rels: HashMap<String, (String, String)>,
    /// 源文档里的部件 -> 新位置
    parts: HashMap<String, String>,
    notes: Vec<String>,
    first_note: i64,
    lists: Vec<Num>,
    lost: Vec<String>,
}

/// 去掉会引用到源文档样式、编号、批注的标签，以及编辑痕迹属性。
fn clean(x: &str) -> String {
    let mut out = String::with_capacity(x.len());
    let mut rest = x;
    while let Some(i) = rest.find('<') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let end = rest.find('>').map_or(rest.len(), |e| e + 1);
        let tag = &rest[..end];
        let name = tag.trim_start_matches('<').split([' ', '/', '>']).next().unwrap_or("");
        rest = &rest[end..];
        match name {
            "w:numPr" if !tag.ends_with("/>") => {
                rest = rest.find("</w:numPr>").map_or("", |e| &rest[e + 10..]);
            }
            "w:pStyle" | "w:rStyle" | "w:tblStyle" | "w:numPr" | "w:commentRangeStart" | "w:commentRangeEnd" | "w:bookmarkStart" | "w:bookmarkEnd" => {}
            _ => out.push_str(&strip_attrs(tag)),
        }
    }
    out + rest
}
fn strip_attrs(tag: &str) -> String {
    let mut t = tag.to_string();
    for k in [" w:rsid", " w14:paraId", " w14:textId"] {
        while let Some(a) = t.find(k) {
            let Some(q) = t[a..].find('"') else { break };
            let Some(e) = t[a + q + 1..].find('"') else { break };
            t.replace_range(a..a + q + e + 2, "");
        }
    }
    t
}

fn resolve(dir: &str, target: &str) -> String {
    if let Some(t) = target.strip_prefix('/') {
        return t.into();
    }
    let mut p: Vec<&str> = dir.split('/').filter(|s| !s.is_empty()).collect();
    for s in target.split('/') {
        match s {
            ".." => {
                p.pop();
            }
            "." | "" => {}
            _ => p.push(s),
        }
    }
    p.join("/")
}

impl<'a> Import<'a> {
    pub fn new(src: &'a Word, out: &'a mut Word) -> Self {
        let first_note = out.base.text("word/footnotes.xml").and_then(|t| {
            let d = parse(&t).ok()?;
            d.root_element().children().filter_map(|n| attr(n, "id")?.parse::<i64>().ok()).max()
        });
        Import {
            rels: src.base.rels(), src, out, parts: HashMap::new(), notes: vec![], lists: vec![], lost: vec![],
            first_note: first_note.unwrap_or(0).max(0) + 1,
        }
    }

    pub fn pool(&mut self, x: String) -> Value {
        self.out.pool.add(x)
    }

    fn lose(&mut self, what: &str) {
        if !self.lost.iter().any(|l| l == what) {
            self.lost.push(what.into());
        }
    }

    pub fn new_list(&mut self) -> i64 {
        let used = self.out.attrs().map(|a| a.nums.iter().map(|n| n.id).max().unwrap_or(0)).unwrap_or(0);
        let id = used + 1 + self.lists.len() as i64;
        self.lists.push(Num::create(id, "bullet"));
        id
    }

    /// 复制一个部件连同它引用的东西（图表带着数据表等）。
    fn part(&mut self, path: &str, depth: usize) -> Option<String> {
        if let Some(p) = self.parts.get(path) {
            return Some(p.clone());
        }
        let data = self.src.base.get(path)?.to_vec();
        let (dir, file) = path.rsplit_once('/').unwrap_or(("", path));
        let new = (1..).map(|i| format!("{dir}/imp{i}_{file}")).find(|n| self.out.base.get(n).is_none())?;
        self.parts.insert(path.into(), new.clone());
        self.out.base.set(&new, data);
        // 类型：先看单独声明，再看扩展名
        let t = self.src.base.text("[Content_Types].xml")?;
        let d = parse(&t).ok()?;
        let ext = file.rsplit('.').next().unwrap_or("");
        let own = |n: roxmltree::Node| attr(n, "PartName").is_some_and(|p| p.trim_start_matches('/').eq_ignore_ascii_case(path));
        let by = |n: roxmltree::Node| attr(n, "Extension").is_some_and(|e| e.eq_ignore_ascii_case(ext));
        let root = d.root_element();
        let ct = root.children().find(|n| own(*n)).or_else(|| root.children().find(|n| by(*n))).and_then(|n| attr(n, "ContentType"))?;
        self.out.base.content_type(&format!("<Override PartName=\"/{}\" ContentType=\"{}\"/>", esc(&new), esc(ct)), &format!("\"/{}\"", esc(&new)));
        let rels = format!("{dir}/_rels/{file}.rels");
        if let Some(mut t) = self.src.base.text(&rels).filter(|_| depth < 5) {
            let targets: Vec<String> = parse(&t).ok()?.root_element().children().filter(|r| attr(*r, "TargetMode") != Some("External")).filter_map(|r| attr(r, "Target").map(str::to_string)).collect();
            for g in targets {
                if let Some(n) = self.part(&resolve(dir, &g), depth + 1) {
                    t = t.replace(&format!("Target=\"{}\"", esc(&g)), &format!("Target=\"/{}\"", esc(&n)));
                }
            }
            let (nd, nf) = new.rsplit_once('/')?;
            self.out.base.set(&format!("{nd}/_rels/{nf}.rels"), t);
        }
        Some(new)
    }

    /// 改写 XML 里的 r:id 等引用，并带上缺少的命名空间。
    fn xml(&mut self, x: &str) -> String {
        let x = clean(x);
        let mut out = String::with_capacity(x.len());
        let mut rest = x.as_str();
        while let Some(i) = rest.find(" r:") {
            let Some(q) = rest[i..].find("=\"") else { break };
            let from = i + q + 2;
            let Some(e) = rest[from..].find('"') else { break };
            let id = &rest[from..from + e];
            out.push_str(&rest[..from]);
            match self.rels.get(id).cloned() {
                Some((target, kind)) if kind == "hyperlink" || target.contains("://") => {
                    out += &self.out.base.rel(&kind, &target, true);
                }
                Some((target, kind)) => match self.part(&resolve("word", &target), 0) {
                    Some(p) => out += &self.out.base.rel(&kind, p.strip_prefix("word/").unwrap_or(&p), false),
                    None => out += id,
                },
                None => out += id,
            }
            rest = &rest[from + e..];
        }
        out += rest;
        self.namespaces(&out);
        out
    }

    fn namespaces(&mut self, x: &str) {
        let ns = |head: &str, p: &str| -> Option<String> {
            let at = head.find(&format!("xmlns:{p}=\""))?;
            head[at..].split('"').nth(1).map(str::to_string)
        };
        let mut seen: Vec<String> = vec![];
        for part in x.split(['<', ' ', '/']) {
            let name = part.split(['=', '>']).next().unwrap_or("");
            if let Some((p, _)) = name.split_once(':') {
                seen.push(p.into());
            }
            if let Some(v) = part.strip_prefix("Requires=\"") {
                seen.push(v.split('"').next().unwrap_or("").into());
            }
        }
        seen.sort();
        seen.dedup();
        for p in seen.iter().filter(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_alphanumeric())) {
            if x.contains(&format!("xmlns:{p}=")) || ns(&self.out.head, p).is_some() {
                continue;
            }
            let Some(uri) = ns(&self.src.head, p) else { continue };
            let ignorable = |h: &str| h.split("mc:Ignorable=\"").nth(1).and_then(|s| s.split('"').next()).map(str::to_string);
            let head = &mut self.out.head;
            let Some(at) = head.find("<w:document").map(|i| i + 11) else { continue };
            head.insert_str(at, &format!(" xmlns:{p}=\"{uri}\""));
            if ignorable(&self.src.head).is_some_and(|l| l.split(' ').any(|i| i == p)) {
                match ignorable(head) {
                    Some(l) => *head = head.replacen(&format!("mc:Ignorable=\"{l}\""), &format!("mc:Ignorable=\"{l} {p}\""), 1),
                    None => {
                        let mc = if ns(head, "mc").is_none() { " xmlns:mc=\"http://schemas.openxmlformats.org/markup-compatibility/2006\"" } else { "" };
                        head.insert_str(at, &format!("{mc} mc:Ignorable=\"{p}\""));
                    }
                }
            }
        }
    }

    pub fn image(&mut self, n: &Node, width: f64) -> Option<Node> {
        let src = n.str("src")?;
        let raw = self.src.pool.of(n, "x").to_string();
        let (w, h) = (n.num("w").unwrap_or(100.0), n.num("h").unwrap_or(100.0));
        let k = (width / w).min(1.0);
        let bytes = self.src.media.get(src).cloned().or_else(|| self.src.base.get(src).map(<[u8]>::to_vec))?;
        let mut attrs = json!({"w": (w * k * 10.0).round() / 10.0, "h": (h * k * 10.0).round() / 10.0, "alt": n.str("alt")});
        let cropped = raw.split("srcRect").nth(1).is_some_and(|r| r.starts_with(' '));
        match self.out.add_image(&bytes).ok().filter(|_| !cropped) {
            Some(s) => attrs["src"] = json!(s),
            None => {
                // 裁剪过的或矢量格式的图连同原来的图形一起搬
                let x = self.xml(&raw);
                attrs["src"] = json!(self.parts.get(src)?);
                attrs["x"] = self.out.pool.add(x);
            }
        }
        Some(Node::new("image", attrs, vec![]))
    }

    pub fn raw(&mut self, n: &Node) -> Raw {
        let x = self.src.pool.of(n, "x").to_string();
        let label = n.str("label");
        let text = n.str("text").unwrap_or("");
        match label {
            Some("删除的文字") => return Raw::None,
            Some("批注") => {
                self.lose("原文里的批注没有搬过来");
                return Raw::None;
            }
            Some("脚注") => return self.note(&x),
            None if x.contains("fldChar") || x.contains("fldSimple") => {
                // 文献管理软件的域留着，还能继续更新；其余的域变成普通文字
                if !["ADDIN", "CITATION"].iter().any(|k| x.contains(k)) {
                    return Raw::Text(text.into(), x.contains("superscript"));
                }
            }
            None if text.is_empty() && !x.contains("<w:sym") && !x.contains("<w:ptab") => return Raw::None,
            Some(l) if l.starts_with("域") => return Raw::None,
            _ => {}
        }
        let x = self.xml(&x);
        Raw::Node(Node::new("raw", json!({"x": self.out.pool.add(x), "text": n.str("text"), "label": label}), vec![]))
    }

    /// 独占一段的公式要和编号排在一行，得改成行内公式。
    pub fn inline_math(&mut self, mut items: Vec<Node>) -> Vec<Node> {
        for n in items.iter_mut().filter(|n| n.str("label") == Some("公式")) {
            let x = self.out.pool.of(n, "x").to_string();
            if x.starts_with("<m:oMathPara")
                && let (Some(a), Some(b)) = (x.find("<m:oMath>").or_else(|| x.find("<m:oMath ")), x.rfind("</m:oMath>"))
            {
                n.attrs.insert("x".into(), self.out.pool.add(&x[a..b + 10]));
            }
        }
        items
    }

    /// 读不懂的整块内容（不规则表格等）原样搬过来。
    pub fn block(&mut self, n: &Node) -> Option<Node> {
        if n.kind != "rawblock" || n.str("text").unwrap_or("").is_empty() {
            return None;
        }
        let x = self.src.pool.of(n, "x").to_string();
        if x.contains("Reference ") && (x.contains("<w:footnoteReference") || x.contains("<w:endnoteReference")) {
            self.lose("有一个结构特殊的表格带脚注，没有搬过来");
            return None;
        }
        self.lose("有结构特殊的表格原样保留，格式请检查一下");
        let x = self.xml(&x);
        Some(Node::new("rawblock", json!({"x": self.out.pool.add(x), "text": n.str("text")}), vec![]))
    }

    fn note(&mut self, x: &str) -> Raw {
        let kind = if x.contains("endnoteReference") { "endnote" } else { "footnote" };
        let id = x.split("Reference").find_map(|s| s.split("w:id=\"").nth(1)?.split('"').next().map(str::to_string));
        let t = self.src.base.text(&format!("word/{kind}s.xml")).unwrap_or_default();
        let text = parse(&t).ok().and_then(|d| {
            let n = d.root_element().children().find(|n| attr(*n, "id") == id.as_deref())?;
            Some(n.descendants().filter(|d| d.tag_name().name() == "t").filter_map(|d| d.text()).collect::<String>())
        });
        let Some(text) = text else { return Raw::None };
        if kind == "endnote" {
            self.lose("原文的尾注改成了脚注");
        }
        let id = self.first_note + self.notes.len() as i64;
        let a = self.out.attrs().unwrap_or_default();
        let style = |k: &str| a.styles.iter().find(|s| s.name.eq_ignore_ascii_case(k)).map(|s| esc(&s.id));
        let mark = match style("footnote reference") {
            Some(s) => format!("<w:rPr><w:rStyle w:val=\"{s}\"/></w:rPr>"),
            None => "<w:rPr><w:vertAlign w:val=\"superscript\"/></w:rPr>".into(),
        };
        let p = style("footnote text").map(|s| format!("<w:pPr><w:pStyle w:val=\"{s}\"/></w:pPr>")).unwrap_or_default();
        self.notes.push(format!("<w:footnote w:id=\"{id}\"><w:p>{p}<w:r>{mark}<w:footnoteRef/></w:r><w:r><w:t xml:space=\"preserve\"> {}</w:t></w:r></w:p></w:footnote>", esc(text.trim())));
        let x = self.out.pool.add(format!("<w:r>{mark}<w:footnoteReference w:id=\"{id}\"/></w:r>"));
        Raw::Node(Node::new("raw", json!({"x": x, "label": "脚注"}), vec![]))
    }

    pub fn without_comments(&mut self, v: &Value) -> Option<Value> {
        let x = self.out.pool.get(Some(v)).to_string();
        if !x.contains("<w:commentRange") {
            return None;
        }
        let kept: String = split(&format!("<w:x>{x}</w:x>")).into_iter().filter(|i| !i.0.starts_with("commentRange")).map(|i| i.1).collect();
        Some(self.out.pool.add(kept))
    }

    /// 写入脚注，返回新建的列表和要提醒用户的事。
    pub fn finish(self) -> (Vec<Num>, Vec<String>) {
        if !self.notes.is_empty() {
            let name = "word/footnotes.xml";
            let pkg = &mut self.out.base;
            let had = pkg.get(name).is_some();
            let t = pkg.text(name).filter(|t| t.contains("</w:footnotes>")).unwrap_or("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><w:footnotes xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:footnote w:type=\"separator\" w:id=\"-1\"><w:p><w:r><w:separator/></w:r></w:p></w:footnote><w:footnote w:type=\"continuationSeparator\" w:id=\"0\"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:footnote></w:footnotes>".into());
            pkg.set(name, t.replacen("</w:footnotes>", &format!("{}</w:footnotes>", self.notes.concat()), 1));
            if !had {
                pkg.part_type(name, "footnotes");
                pkg.rel("footnotes", "footnotes.xml", false);
            }
        }
        (self.lists, self.lost)
    }
}
