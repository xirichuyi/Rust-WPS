//! OOXML 小工具：包读写、节点查询、段落与文字属性的双向转换。
use std::collections::HashMap;
use std::io::{Cursor, Read, Write};

use roxmltree::{Document, Node as X};

use super::model::{Para, Run};

type Res<T> = Result<T, String>;

pub struct Package {
    pub files: Vec<(String, Vec<u8>)>,
}

impl Package {
    pub fn open(bytes: &[u8]) -> Res<Self> {
        let bad = |e: zip::result::ZipError| format!("不是有效的 docx 文件：{e}");
        let mut z = zip::ZipArchive::new(Cursor::new(bytes)).map_err(bad)?;
        let mut files = vec![];
        let mut left: u64 = 500 << 20; // 防压缩炸弹
        for i in 0..z.len() {
            let f = z.by_index(i).map_err(bad)?;
            if f.is_dir() {
                continue;
            }
            let name = f.name().map_err(bad)?.trim_start_matches('/').to_string();
            let mut data = vec![];
            f.take(left + 1).read_to_end(&mut data).map_err(|e| format!("读取文件失败：{e}"))?;
            left = left.checked_sub(data.len() as u64).ok_or("文件解压后太大")?;
            files.push((name, data));
        }
        Ok(Package { files })
    }

    pub fn write(&self) -> Res<Vec<u8>> {
        let mut z = zip::ZipWriter::new(Cursor::new(vec![]));
        let opt = zip::write::SimpleFileOptions::default();
        for (name, data) in &self.files {
            z.start_file(name.as_str(), opt).map_err(|e| e.to_string())?;
            z.write_all(data).map_err(|e| e.to_string())?;
        }
        z.finish().map(Cursor::into_inner).map_err(|e| e.to_string())
    }

    pub fn get(&self, name: &str) -> Option<&[u8]> {
        self.files.iter().find(|f| f.0.eq_ignore_ascii_case(name)).map(|f| f.1.as_slice())
    }
    pub fn text(&self, name: &str) -> Option<String> {
        let b = self.get(name)?;
        let s = match b {
            [0xff, 0xfe, ..] | [0xfe, 0xff, ..] => {
                let e = if b[0] == 0xff { encoding_rs::UTF_16LE } else { encoding_rs::UTF_16BE };
                e.decode(b).0.into_owned()
            }
            _ => String::from_utf8_lossy(b).trim_start_matches('\u{feff}').to_string(),
        };
        Some(s)
    }
    pub fn set(&mut self, name: &str, data: impl Into<Vec<u8>>) {
        let data = data.into();
        match self.files.iter_mut().find(|f| f.0.eq_ignore_ascii_case(name)) {
            Some(f) => f.1 = data,
            None => self.files.push((name.into(), data)),
        }
    }

    const RELS: &'static str = "word/_rels/document.xml.rels";

    /// rId -> (目标, 类型末段)
    pub fn rels(&self) -> HashMap<String, (String, String)> {
        let t = self.text(Self::RELS).unwrap_or_default();
        let Ok(d) = parse(&t) else { return HashMap::new() };
        d.root_element()
            .children()
            .filter_map(|r| {
                let kind = attr(r, "Type")?.rsplit('/').next()?.to_string();
                Some((attr(r, "Id")?.into(), (attr(r, "Target")?.into(), kind)))
            })
            .collect()
    }

    /// 找到或新建关系，返回 rId。
    pub fn rel(&mut self, kind: &str, target: &str, external: bool) -> String {
        let rels = self.rels();
        if let Some((id, _)) = rels.iter().find(|(_, (t, k))| t == target && k == kind) {
            return id.clone();
        }
        let id = (1..).map(|i| format!("rIdW{i}")).find(|i| !rels.contains_key(i)).unwrap_or_default();
        let mode = if external { " TargetMode=\"External\"" } else { "" };
        let item = format!(
            "<Relationship Id=\"{id}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/{kind}\" Target=\"{}\"{mode}/>",
            esc(target)
        );
        let t = self.text(Self::RELS).filter(|t| t.contains("</Relationships>")).unwrap_or(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"></Relationships>".into(),
        );
        self.set(Self::RELS, t.replacen("</Relationships>", &format!("{item}</Relationships>"), 1));
        id
    }

    pub fn content_type(&mut self, item: &str, key: &str) {
        let name = "[Content_Types].xml";
        let t = self.text(name).unwrap_or_default();
        if !t.to_lowercase().contains(&key.to_lowercase()) {
            self.set(name, t.replacen("</Types>", &format!("{item}</Types>"), 1));
        }
    }
    pub fn part_type(&mut self, part: &str, kind: &str) {
        self.content_type(
            &format!("<Override PartName=\"/{part}\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.{kind}+xml\"/>"),
            &format!("\"/{part}\""),
        );
    }
}

pub fn parse(t: &str) -> Res<Document<'_>> {
    // 默认禁止 DTD，避免实体展开攻击
    Document::parse(t).map_err(|e| format!("XML 解析失败：{e}"))
}

pub fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            // XML 1.0 不允许的控制字符
            '\0'..='\x08' | '\x0b' | '\x0c' | '\x0e'..='\x1f' | '\u{fffe}' | '\u{ffff}' => {}
            _ => o.push(c),
        }
    }
    o
}

pub fn attr<'a>(n: X<'a, '_>, name: &str) -> Option<&'a str> {
    n.attributes().find(|a| a.name() == name).map(|a| a.value())
}
pub fn child<'a, 'i>(n: X<'a, 'i>, name: &str) -> Option<X<'a, 'i>> {
    n.children().find(|c| c.tag_name().name() == name)
}
pub fn val<'a>(n: X<'a, '_>, name: &str) -> Option<&'a str> {
    attr(child(n, name)?, "val")
}
pub fn on(n: X, name: &str) -> Option<bool> {
    let c = child(n, name)?;
    Some(!matches!(attr(c, "val"), Some("0" | "false" | "off" | "none")))
}
/// 二十分之一磅 -> 磅
pub fn pt(s: Option<&str>) -> Option<f64> {
    s?.parse::<f64>().ok().map(|v| v / 20.0)
}
fn tw(v: f64) -> i64 {
    (v * 20.0).round() as i64
}

const NS: &str = r#"<x xmlns:w="w" xmlns:r="r" xmlns:a="a" xmlns:wp="wp" xmlns:pic="pic" xmlns:mc="mc" xmlns:v="v" xmlns:o="o" xmlns:m="m" xmlns:w10="w10" xmlns:w14="w14" xmlns:w15="w15" xmlns:w16="w16" xmlns:w16cex="w16cex" xmlns:w16cid="w16cid" xmlns:w16se="w16se" xmlns:w16du="w16du" xmlns:w16sdtdh="w16sdtdh" xmlns:wp14="wp14" xmlns:wps="wps" xmlns:wpg="wpg" xmlns:wpc="wpc" xmlns:wne="wne" xmlns:wpi="wpi" xmlns:wpsCustomData="wpsc" xmlns:wx="wx" xmlns:sl="sl">"#;

/// 把一段脱离上下文的 XML 拆成 (标签名, 原文) 列表。
pub fn split(raw: &str) -> Vec<(String, String)> {
    let t = format!("{NS}{raw}</x>");
    let Ok(d) = parse(&t) else { return vec![] };
    let Some(root) = d.root_element().first_element_child() else { return vec![] };
    root.children()
        .filter(|c| c.is_element())
        .map(|c| (c.tag_name().name().to_string(), t[c.range()].to_string()))
        .collect()
}
pub fn with_fragment<T>(raw: &str, f: impl FnOnce(X) -> T) -> Option<T> {
    let t = format!("{NS}{raw}</x>");
    let d = parse(&t).ok()?;
    Some(f(d.root_element().first_element_child()?))
}

pub const PPR: &[&str] = &[
    "pStyle", "keepNext", "keepLines", "pageBreakBefore", "framePr", "widowControl", "numPr",
    "suppressLineNumbers", "pBdr", "shd", "tabs", "suppressAutoHyphens", "kinsoku", "wordWrap",
    "overflowPunct", "topLinePunct", "autoSpaceDE", "autoSpaceDN", "bidi", "adjustRightInd",
    "snapToGrid", "spacing", "ind", "contextualSpacing", "mirrorIndents", "suppressOverlap", "jc",
    "textDirection", "textAlignment", "textboxTightWrap", "outlineLvl", "divId", "cnfStyle", "rPr",
    "sectPr", "pPrChange",
];
const RPR: &[&str] = &[
    "rStyle", "rFonts", "b", "bCs", "i", "iCs", "caps", "smallCaps", "strike", "dstrike", "outline",
    "shadow", "emboss", "imprint", "noProof", "snapToGrid", "vanish", "webHidden", "color",
    "spacing", "w", "kern", "position", "sz", "szCs", "highlight", "u", "effect", "bdr", "shd",
    "fitText", "vertAlign", "rtl", "cs", "em", "lang", "eastAsianLayout", "specVanish", "oMath",
];
const TBLPR: &[&str] = &[
    "tblStyle", "tblpPr", "tblOverlap", "bidiVisual", "tblStyleRowBandSize", "tblStyleColBandSize",
    "tblW", "jc", "tblCellSpacing", "tblInd", "tblBorders", "shd", "tblLayout", "tblCellMar",
    "tblLook", "tblCaption", "tblDescription",
];
const TCPR: &[&str] = &[
    "cnfStyle", "tcW", "gridSpan", "hMerge", "vMerge", "tcBorders", "shd", "noWrap", "tcMar",
    "textDirection", "tcFitText", "vAlign", "hideMark",
];

/// 属性容器：保留所有不认识的子元素，只替换改动的部分，按规范顺序写出。
pub struct Props {
    order: &'static [&'static str],
    items: Vec<(String, String)>,
}

impl Props {
    pub fn new(raw: &str, order: &'static [&'static str]) -> Self {
        Props { order, items: if raw.is_empty() { vec![] } else { split(raw) } }
    }
    pub fn table(raw: &str) -> Self {
        Self::new(raw, TBLPR)
    }
    pub fn cell(raw: &str) -> Self {
        Self::new(raw, TCPR)
    }
    pub fn put(&mut self, name: &str, xml: Option<String>) {
        self.items.retain(|i| i.0 != name);
        if let Some(x) = xml {
            self.items.push((name.into(), x));
        }
    }
    pub fn write(mut self, tag: &str) -> String {
        if self.items.is_empty() {
            return String::new();
        }
        let rank = |n: &str| self.order.iter().position(|o| *o == n).unwrap_or(usize::MAX);
        self.items.sort_by_key(|i| rank(&i.0));
        let body: String = self.items.iter().map(|i| i.1.as_str()).collect();
        format!("<w:{tag}>{body}</w:{tag}>")
    }
}

/// 主题字体：名字如 minorEastAsia。
#[derive(Default, Clone)]
pub struct Theme(HashMap<String, String>);

impl Theme {
    pub fn load(p: &Package) -> Theme {
        let mut m = HashMap::new();
        let t = p.text("word/theme/theme1.xml").unwrap_or_default();
        if let Ok(d) = parse(&t) {
            for (tag, pre) in [("majorFont", "major"), ("minorFont", "minor")] {
                let Some(f) = d.descendants().find(|n| n.tag_name().name() == tag) else { continue };
                let face = |k: &str| {
                    child(f, k).and_then(|n| attr(n, "typeface")).filter(|s| !s.is_empty()).map(str::to_string)
                };
                let hans = f
                    .children()
                    .find(|n| attr(*n, "script") == Some("Hans"))
                    .and_then(|n| attr(n, "typeface"))
                    .map(str::to_string);
                if let Some(l) = face("latin") {
                    m.insert(format!("{pre}HAnsi"), l.clone());
                    m.insert(format!("{pre}Ascii"), l);
                }
                if let Some(e) = face("ea").or(hans) {
                    m.insert(format!("{pre}EastAsia"), e);
                }
            }
        }
        Theme(m)
    }
}

const HIGHLIGHT: &[(&str, &str)] = &[
    ("yellow", "#FFFF00"), ("green", "#00FF00"), ("cyan", "#00FFFF"), ("magenta", "#FF00FF"),
    ("blue", "#0000FF"), ("red", "#FF0000"), ("darkBlue", "#000080"), ("darkCyan", "#008080"),
    ("darkGreen", "#008000"), ("darkMagenta", "#800080"), ("darkRed", "#800000"),
    ("darkYellow", "#808000"), ("darkGray", "#808080"), ("lightGray", "#C0C0C0"), ("black", "#000000"),
];

pub fn hex(s: Option<&str>) -> Option<String> {
    let s = s?;
    (s.len() == 6 && s.bytes().all(|b| b.is_ascii_hexdigit())).then(|| format!("#{}", s.to_uppercase()))
}

pub fn read_run(n: Option<X>, theme: &Theme) -> Run {
    let Some(n) = n else { return Run::default() };
    let fonts = child(n, "rFonts");
    let font = |t: &str, k: &str| {
        let f = fonts?;
        attr(f, t).and_then(|t| theme.0.get(t).cloned()).or_else(|| attr(f, k).map(str::to_string))
    };
    Run {
        b: on(n, "b"),
        i: on(n, "i"),
        u: on(n, "u"),
        s: on(n, "strike"),
        color: hex(val(n, "color")),
        hl: val(n, "highlight")
            .and_then(|v| HIGHLIGHT.iter().find(|h| h.0 == v).map(|h| h.1.to_string()))
            .or_else(|| hex(attr(child(n, "shd")?, "fill"))),
        size: val(n, "sz").and_then(|s| s.parse::<f64>().ok()).map(|v| v / 2.0),
        ascii: font("asciiTheme", "ascii"),
        ea: font("eastAsiaTheme", "eastAsia"),
        va: match val(n, "vertAlign") {
            Some("superscript") => Some("super".into()),
            Some("subscript") => Some("sub".into()),
            _ => None,
        },
    }
}

pub fn write_run(raw: &str, new: &Run, theme: &Theme) -> String {
    let old = if raw.is_empty() {
        Run::default()
    } else {
        with_fragment(raw, |n| read_run(Some(n), theme)).unwrap_or_default()
    };
    if old == *new {
        return raw.to_string();
    }
    let mut p = Props::new(raw, RPR);
    let flag = |t: &str, v: bool| format!("<w:{t}{}/>", if v { "" } else { " w:val=\"0\"" });
    if old.b != new.b {
        p.put("b", new.b.map(|v| flag("b", v)));
        p.put("bCs", new.b.map(|v| flag("bCs", v)));
    }
    if old.i != new.i {
        p.put("i", new.i.map(|v| flag("i", v)));
        p.put("iCs", new.i.map(|v| flag("iCs", v)));
    }
    if old.s != new.s {
        p.put("strike", new.s.map(|v| flag("strike", v)));
    }
    if old.u != new.u {
        p.put("u", new.u.map(|v| format!("<w:u w:val=\"{}\"/>", if v { "single" } else { "none" })));
    }
    if old.color != new.color {
        p.put("color", new.color.as_ref().map(|c| format!("<w:color w:val=\"{}\"/>", esc(c.trim_start_matches('#')))));
    }
    if old.hl != new.hl {
        p.put("highlight", None);
        p.put("shd", None);
        if let Some(c) = &new.hl {
            match HIGHLIGHT.iter().find(|h| h.1.eq_ignore_ascii_case(c)) {
                Some(h) => p.put("highlight", Some(format!("<w:highlight w:val=\"{}\"/>", h.0))),
                None => p.put("shd", Some(shade(c))),
            }
        }
    }
    if old.size != new.size {
        for t in ["sz", "szCs"] {
            p.put(t, new.size.map(|v| format!("<w:{t} w:val=\"{}\"/>", (v * 2.0).round() as i64)));
        }
    }
    if (&old.ascii, &old.ea) != (&new.ascii, &new.ea) {
        let mut f = String::new();
        if let Some(a) = &new.ascii {
            f += &format!(" w:ascii=\"{0}\" w:hAnsi=\"{0}\" w:cs=\"{0}\"", esc(a));
        }
        if let Some(e) = &new.ea {
            f += &format!(" w:eastAsia=\"{}\"", esc(e));
        }
        p.put("rFonts", (!f.is_empty()).then(|| format!("<w:rFonts{f}/>")));
    }
    if old.va != new.va {
        p.put("vertAlign", new.va.as_ref().map(|v| {
            format!("<w:vertAlign w:val=\"{}\"/>", if v == "sub" { "subscript" } else { "superscript" })
        }));
    }
    p.write("rPr")
}

pub fn shade(c: &str) -> String {
    format!("<w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"{}\"/>", esc(c.trim_start_matches('#')))
}

pub fn read_para(n: Option<X>) -> Para {
    let Some(n) = n else { return Para::default() };
    let mut p = Para {
        style: val(n, "pStyle").map(str::to_string),
        align: val(n, "jc").and_then(|j| {
            Some(match j {
                "left" | "start" => "left",
                "center" => "center",
                "right" | "end" => "right",
                "both" | "distribute" => "justify",
                _ => return None,
            }.into())
        }),
        pbb: on(n, "pageBreakBefore"),
        ol: val(n, "outlineLvl").and_then(|v| v.parse().ok()),
        ..Default::default()
    };
    if let Some(np) = child(n, "numPr") {
        p.num = val(np, "numId").and_then(|v| v.parse().ok());
        p.lvl = val(np, "ilvl").and_then(|v| v.parse().ok());
    }
    if let Some(s) = child(n, "spacing") {
        let auto = |k: &str| matches!(attr(s, k), Some("1" | "true" | "on")).then_some(14.0);
        p.before = auto("beforeAutospacing").or(pt(attr(s, "before")));
        p.after = auto("afterAutospacing").or(pt(attr(s, "after")));
        if let Some(l) = attr(s, "line").and_then(|v| v.parse::<f64>().ok()) {
            match attr(s, "lineRule") {
                Some("exact" | "atLeast") => p.line_pt = Some(l / 20.0),
                _ => p.line = Some((l / 2.4).round() / 100.0),
            }
        }
    }
    if let Some(i) = child(n, "ind") {
        let ch = |k: &str| attr(i, k).and_then(|v| v.parse::<f64>().ok()).filter(|v| *v != 0.0).map(|v| v / 100.0);
        let side = |a: &str, b: &str, c: &str| {
            pt(attr(i, a).or(attr(i, b))).or_else(|| ch(c).map(|v| v * 10.5))
        };
        p.left = side("left", "start", "leftChars");
        p.right = side("right", "end", "rightChars");
        p.first_ch = ch("firstLineChars").or(ch("hangingChars").map(|v| -v));
        if p.first_ch.is_none() {
            p.first = pt(attr(i, "hanging")).map(|v| -v).or(pt(attr(i, "firstLine")));
        }
    }
    p
}

pub fn write_para(raw: &str, new: &Para) -> String {
    let old = if raw.is_empty() {
        Para::default()
    } else {
        with_fragment(raw, |n| read_para(Some(n))).unwrap_or_default()
    };
    if old == *new {
        return raw.to_string();
    }
    let mut p = Props::new(raw, PPR);
    if old.style != new.style {
        p.put("pStyle", new.style.as_ref().map(|s| format!("<w:pStyle w:val=\"{}\"/>", esc(s))));
    }
    if old.align != new.align {
        p.put("jc", new.align.as_ref().map(|a| {
            format!("<w:jc w:val=\"{}\"/>", if a == "justify" { "both".into() } else { esc(a) })
        }));
    }
    if old.pbb != new.pbb {
        p.put("pageBreakBefore", new.pbb.map(|v| {
            format!("<w:pageBreakBefore{}/>", if v { "" } else { " w:val=\"0\"" })
        }));
    }
    if old.ol != new.ol {
        p.put("outlineLvl", new.ol.map(|v| format!("<w:outlineLvl w:val=\"{v}\"/>")));
    }
    if (old.num, old.lvl) != (new.num, new.lvl) {
        p.put("numPr", new.num.map(|n| {
            format!("<w:numPr><w:ilvl w:val=\"{}\"/><w:numId w:val=\"{n}\"/></w:numPr>", new.lvl.unwrap_or(0))
        }));
    }
    if (old.before, old.after, old.line, old.line_pt) != (new.before, new.after, new.line, new.line_pt) {
        let mut a = String::new();
        if let Some(v) = new.before {
            a += &format!(" w:before=\"{}\"", tw(v));
        }
        if let Some(v) = new.after {
            a += &format!(" w:after=\"{}\"", tw(v));
        }
        if let Some(v) = new.line_pt {
            a += &format!(" w:line=\"{}\" w:lineRule=\"exact\"", tw(v));
        } else if let Some(v) = new.line {
            a += &format!(" w:line=\"{}\" w:lineRule=\"auto\"", (v * 240.0).round() as i64);
        }
        p.put("spacing", (!a.is_empty()).then(|| format!("<w:spacing{a}/>")));
    }
    if (old.left, old.right, old.first, old.first_ch) != (new.left, new.right, new.first, new.first_ch) {
        let mut a = String::new();
        // 字符单位的缩进会盖过磅值，明确写 0 才能覆盖样式里的设置
        if let Some(v) = new.left {
            a += &format!(" w:leftChars=\"0\" w:left=\"{}\"", tw(v));
        }
        if let Some(v) = new.right {
            a += &format!(" w:rightChars=\"0\" w:right=\"{}\"", tw(v));
        }
        if let Some(c) = new.first_ch {
            let (k, n) = if c < 0.0 { ("hanging", -c) } else { ("firstLine", c) };
            a += &format!(" w:{k}Chars=\"{}\" w:{k}=\"{}\"", (n * 100.0).round() as i64, tw(n * 10.5));
        } else if let Some(v) = new.first {
            let (k, n) = if v < 0.0 { ("hanging", -v) } else { ("firstLine", v) };
            a += &format!(" w:{k}Chars=\"0\" w:{k}=\"{}\"", tw(n));
        }
        p.put("ind", (!a.is_empty()).then(|| format!("<w:ind{a}/>")));
    }
    p.write("pPr")
}

/// 样式定义里的 pPr / rPr：在原有基础上叠加修改。
pub fn patch_style(raw_p: &str, raw_r: &str, p: &Para, r: &Run, theme: &Theme) -> (String, String) {
    let mut np = with_fragment(raw_p, |n| read_para(Some(n))).unwrap_or_default();
    np.merge(p);
    let mut nr = with_fragment(raw_r, |n| read_run(Some(n), theme)).unwrap_or_default();
    nr.merge(r);
    (write_para(raw_p, &np), write_run(raw_r, &nr, theme))
}
