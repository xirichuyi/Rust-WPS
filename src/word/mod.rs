//! 文字文档：docx 读写、与浏览器同步、AI 操作。
pub mod model;
pub mod ops;
mod import;
pub mod number;
mod read;
pub mod template;
mod write;
mod xml;

#[cfg(test)]
mod tests;

use std::collections::HashMap;

use serde::Deserialize;
use serde_json::{Map, Value, json};

use model::{DocAttrs, Node, Page, doc_attrs, normalize};
use read::Pool;
use xml::{Package, Theme};

type Res<T> = Result<T, String>;

pub struct Word {
    pub(crate) doc: Node,
    base: Package,
    pool: Pool,
    /// 顶层内容的初始状态和原始 XML
    origins: HashMap<i64, (Node, String)>,
    /// 本次编辑中新插入的图片
    media: HashMap<String, Vec<u8>>,
    theme: Theme,
    head: String,
    tail: String,
    sect: String,
    page: Page,
    pub version: u64,
    pub saved_version: u64,
}

/// 浏览器发来的局部修改：把 [from, to) 的顶层内容换成 nodes。
#[derive(Deserialize)]
pub struct Patch {
    pub version: u64,
    /// 忽略版本冲突，以这份为准（此时必须是全文）
    #[serde(default)]
    pub force: bool,
    pub from: usize,
    pub to: usize,
    pub nodes: Vec<Node>,
    pub attrs: Option<Map<String, Value>>,
}

const KINDS: [&str; 13] =
    ["toc", "para", "group", "table", "row", "cell", "rawblock", "sect", "text", "br", "image", "raw", "doc"];

impl Word {
    pub fn open(bytes: &[u8]) -> Res<Self> {
        let base = Package::open(bytes)?;
        let l = read::load(&base)?;
        let page = doc_attrs(&l.doc)?.page;
        Ok(Word {
            doc: l.doc, base, pool: l.pool, origins: l.origins, media: HashMap::new(), theme: l.theme,
            head: l.head, tail: l.tail, sect: l.sect, page, version: 1, saved_version: 1,
        })
    }

    pub fn blank() -> Vec<u8> {
        // 都是固定内容，不会失败
        template("<w:p/>").write().unwrap_or_default()
    }

    pub fn from_text(bytes: &[u8]) -> Res<Vec<u8>> {
        let t = match bytes {
            [0xff, 0xfe, ..] => encoding_rs::UTF_16LE.decode(bytes).0.into_owned(),
            _ => match std::str::from_utf8(bytes) {
                Ok(s) => s.trim_start_matches('\u{feff}').to_string(),
                Err(_) => encoding_rs::GB18030.decode(bytes).0.into_owned(),
            },
        };
        let body: String = t
            .lines()
            .map(|l| format!("<w:p><w:r><w:t xml:space=\"preserve\">{}</w:t></w:r></w:p>", xml::esc(l)))
            .collect();
        template(&body).write()
    }

    pub fn to_docx(&self) -> Res<Vec<u8>> {
        write::save(self)
    }
    /// 按现在的标题重做目录。pages 是界面排版后每个顶层内容所在的页码；没有目录时插入到 at。
    pub fn update_toc(&mut self, pages: &[String], at: Option<usize>) -> Res<()> {
        let a = self.attrs()?;
        if !self.doc.content.iter().any(|n| n.kind == "toc") {
            let at = at.ok_or("文档里还没有目录")?.min(self.doc.content.len());
            if number::toc_items(&a, &self.doc.content, &number::TocSpec::new(number::DEFAULT_TOC), &[]).is_empty() {
                return Err("没有找到标题。请先把章节标题设成“标题 1”“标题 2”等样式".into());
            }
            let title = Node::new("para", json!({"align": "center", "firstCh": 0}), vec![Node::text("目　录", vec![model::Mark::new("b", json!({"v": true})), model::Mark::new("size", json!({"v": 16}))])]);
            self.doc.content.splice(at..at, [title, Node::new("toc", json!({"code": number::DEFAULT_TOC}), vec![])]);
            // 插入的两块还没有页码，由界面排版后再更新一次
        }
        let made: Vec<Option<Vec<Value>>> = self.doc.content.iter().map(|n| {
            (n.kind == "toc").then(|| number::toc_items(&a, &self.doc.content, &number::spec(n), pages))
        }).collect();
        if made.iter().flatten().any(Vec::is_empty) {
            return Err("没有找到标题。请先把章节标题设成“标题 1”“标题 2”等样式".into());
        }
        let mut changed = false;
        for (n, items) in self.doc.content.iter_mut().zip(made) {
            let Some(items) = items.map(Value::Array) else { continue };
            if n.attrs.get("items") != Some(&items) {
                n.attrs.insert("items".into(), items);
                n.attrs.insert("changed".into(), json!(true));
                changed = true;
            }
        }
        if changed {
            self.version += 1;
        }
        Ok(())
    }
    /// 顶层内容，供客户端排版和编辑。
    pub fn blocks(&self) -> &[Node] {
        &self.doc.content
    }
    pub fn raw_attrs(&self) -> &Map<String, Value> {
        &self.doc.attrs
    }
    pub fn dirty(&self) -> bool {
        self.version != self.saved_version
    }
    pub fn attrs(&self) -> Res<DocAttrs> {
        doc_attrs(&self.doc)
    }

    fn origin_attr(&self, n: &Node, k: &str) -> Option<String> {
        let id = n.attrs.get("k")?.as_i64()?;
        self.origins.get(&id)?.0.str(k).map(str::to_string)
    }

    pub fn patch(&mut self, p: Patch) -> Res<u64> {
        if p.version != self.version && !p.force {
            return Err("conflict".into());
        }
        let len = self.doc.content.len();
        let (from, to) = if p.force { (0, len) } else { (p.from, p.to) };
        if from > to || to > len {
            return Err("conflict".into());
        }
        let mut nodes = p.nodes;
        let mut bad = None;
        for n in &mut nodes {
            normalize(n);
            n.walk(&mut |n| {
                if !KINDS.contains(&n.kind.as_str()) {
                    bad = Some(n.kind.clone());
                }
            });
        }
        if let Some(b) = bad {
            return Err(format!("不认识的内容类型：{b}"));
        }
        if let Some(a) = p.attrs {
            let mut probe = Node { kind: "doc".into(), attrs: a, ..Default::default() };
            normalize(&mut probe);
            doc_attrs(&probe)?;
            self.doc.attrs = probe.attrs;
        }
        self.doc.content.splice(from..to, nodes);
        self.version += 1;
        Ok(self.version)
    }

    pub fn add_image(&mut self, bytes: &[u8]) -> Res<String> {
        let ext = match sniff(bytes) {
            Some("image/png") => "png",
            Some("image/jpeg") => "jpg",
            Some("image/gif") => "gif",
            _ => return Err("只支持 PNG、JPG 和 GIF 图片".into()),
        };
        let names: Vec<&String> = self.base.files.iter().map(|f| &f.0).collect();
        let name = (self.media.len() + 1..)
            .map(|i| format!("wps{i}.{ext}"))
            .find(|n| !names.iter().any(|f| f.ends_with(n.as_str())) && !self.media.contains_key(&format!("new/{n}")))
            .unwrap_or_default();
        let src = format!("new/{name}");
        self.media.insert(src.clone(), bytes.to_vec());
        Ok(src)
    }

    /// 只提供图片，不暴露包里的其他内容。
    pub fn image(&self, src: &str) -> Option<(&'static str, Vec<u8>)> {
        let b = self.media.get(src).map(Vec::as_slice).or_else(|| self.base.get(src))?;
        Some((sniff(b)?, b.to_vec()))
    }
}

fn sniff(b: &[u8]) -> Option<&'static str> {
    Some(match b {
        [0x89, b'P', b'N', b'G', ..] => "image/png",
        [0xff, 0xd8, 0xff, ..] => "image/jpeg",
        [b'G', b'I', b'F', b'8', ..] => "image/gif",
        [b'B', b'M', ..] => "image/bmp",
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => "image/webp",
        _ => return None,
    })
}

fn template(body: &str) -> Package {
    let h = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>";
    let w = "xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"";
    let o = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let ct = "application/vnd.openxmlformats-officedocument.wordprocessingml";
    let mut styles = format!(
        "{h}<w:styles {w}><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii=\"Times New Roman\" w:hAnsi=\"Times New Roman\" w:cs=\"Times New Roman\" w:eastAsia=\"宋体\"/><w:sz w:val=\"24\"/><w:szCs w:val=\"24\"/><w:lang w:val=\"en-US\" w:eastAsia=\"zh-CN\"/></w:rPr></w:rPrDefault><w:pPrDefault/></w:docDefaults>\
         <w:style w:type=\"paragraph\" w:default=\"1\" w:styleId=\"a\"><w:name w:val=\"Normal\"/><w:qFormat/><w:pPr><w:spacing w:line=\"360\" w:lineRule=\"auto\"/></w:pPr></w:style>"
    );
    for (id, name, size, before, after, extra) in [
        ("Title", "Title", 44, 240, 240, "<w:jc w:val=\"center\"/>"),
        ("1", "heading 1", 32, 240, 120, "<w:outlineLvl w:val=\"0\"/>"),
        ("2", "heading 2", 30, 200, 100, "<w:outlineLvl w:val=\"1\"/>"),
        ("3", "heading 3", 28, 160, 80, "<w:outlineLvl w:val=\"2\"/>"),
        ("4", "heading 4", 24, 120, 60, "<w:outlineLvl w:val=\"3\"/>"),
    ] {
        styles += &format!(
            "<w:style w:type=\"paragraph\" w:styleId=\"{id}\"><w:name w:val=\"{name}\"/><w:basedOn w:val=\"a\"/><w:next w:val=\"a\"/><w:qFormat/><w:pPr><w:keepNext/><w:spacing w:before=\"{before}\" w:after=\"{after}\"/>{extra}</w:pPr><w:rPr><w:rFonts w:eastAsia=\"黑体\"/><w:b/><w:sz w:val=\"{size}\"/><w:szCs w:val=\"{size}\"/></w:rPr></w:style>"
        );
    }
    styles += "</w:styles>";
    let files = [
        ("[Content_Types].xml", format!("{h}<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/><Override PartName=\"/word/document.xml\" ContentType=\"{ct}.document.main+xml\"/><Override PartName=\"/word/styles.xml\" ContentType=\"{ct}.styles+xml\"/></Types>")),
        ("_rels/.rels", format!("{h}<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"{o}/officeDocument\" Target=\"word/document.xml\"/></Relationships>")),
        ("word/_rels/document.xml.rels", format!("{h}<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"{o}/styles\" Target=\"styles.xml\"/></Relationships>")),
        ("word/document.xml", format!("{h}<w:document {w} xmlns:r=\"{o}\"><w:body>{body}<w:sectPr><w:pgSz w:w=\"11906\" w:h=\"16838\"/><w:pgMar w:top=\"1440\" w:right=\"1800\" w:bottom=\"1440\" w:left=\"1800\" w:header=\"851\" w:footer=\"992\" w:gutter=\"0\"/></w:sectPr></w:body></w:document>")),
        ("word/styles.xml", styles),
    ];
    Package { files: files.into_iter().map(|(n, d)| (n.to_string(), d.into_bytes())).collect() }
}

pub fn snapshot(w: &Word) -> Value {
    json!({"doc": w.doc, "version": w.version, "dirty": w.dirty()})
}
