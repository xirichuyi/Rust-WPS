//! 文字文档的内存模型。节点结构与前端 ProseMirror 的 JSON 完全一致。
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Node {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub attrs: Map<String, Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub content: Vec<Node>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub marks: Vec<Mark>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Mark {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub attrs: Map<String, Value>,
}

pub fn map(v: Value) -> Map<String, Value> {
    match v {
        Value::Object(mut m) => {
            m.retain(|_, v| !v.is_null());
            m
        }
        _ => Map::new(),
    }
}

impl Node {
    pub fn new(kind: &str, attrs: Value, content: Vec<Node>) -> Self {
        Node { kind: kind.into(), attrs: map(attrs), content, ..Default::default() }
    }
    pub fn text(t: impl Into<String>, marks: Vec<Mark>) -> Self {
        Node { kind: "text".into(), text: Some(t.into()), marks, ..Default::default() }
    }
    pub fn str(&self, k: &str) -> Option<&str> {
        self.attrs.get(k)?.as_str()
    }
    pub fn num(&self, k: &str) -> Option<f64> {
        self.attrs.get(k)?.as_f64()
    }
    /// 可读文字：给 AI 看，也用来搜索。
    pub fn plain(&self) -> String {
        match self.kind.as_str() {
            "text" => self.text.clone().unwrap_or_default(),
            "br" => "\n".into(),
            "toc" => {
                let items = self.attrs.get("items").and_then(Value::as_array);
                items.into_iter().flatten().filter_map(|i| i[1].as_str()).collect::<Vec<_>>().join("\n")
            }
            "raw" | "rawblock" => self.str("text").unwrap_or("").into(),
            _ => self.content.iter().map(Node::plain).collect(),
        }
    }
    pub fn walk(&self, f: &mut impl FnMut(&Node)) {
        f(self);
        self.content.iter().for_each(|n| n.walk(f));
    }
    pub fn walk_mut(&mut self, f: &mut impl FnMut(&mut Node)) {
        f(self);
        self.content.iter_mut().for_each(|n| n.walk_mut(f));
    }
    /// 读写与段落、文字格式结构体之间的转换。
    pub fn para(&self) -> Para {
        serde_json::from_value(Value::Object(self.attrs.clone())).unwrap_or_default()
    }
    pub fn set_para(&mut self, p: &Para) {
        for k in Para::KEYS {
            self.attrs.remove(k);
        }
        self.attrs.extend(map(json!(p)));
    }
}

impl Mark {
    pub fn new(kind: &str, attrs: Value) -> Self {
        Mark { kind: kind.into(), attrs: map(attrs) }
    }
}

/// 段落格式。长度单位是磅，None 表示沿用样式。
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct Para {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub style: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub align: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub left: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub right: Option<f64>,
    /// 首行缩进，负数为悬挂
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first: Option<f64>,
    /// 首行缩进的字符数，优先于 first
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_ch: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after: Option<f64>,
    /// 倍数行距
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<f64>,
    /// 固定行距（磅）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line_pt: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub num: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lvl: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pbb: Option<bool>,
    /// 大纲级别，0 是一级标题，9 是正文
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ol: Option<i64>,
}

impl Para {
    pub const KEYS: [&'static str; 14] = [
        "style", "align", "left", "right", "first", "firstCh", "before", "after", "line", "linePt",
        "num", "lvl", "pbb", "ol",
    ];
}

/// 文字格式。
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Run {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub b: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub i: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub u: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub s: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hl: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ascii: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ea: Option<String>,
    /// super / sub
    #[serde(skip_serializing_if = "Option::is_none")]
    pub va: Option<String>,
}

impl Run {
    /// 顺序必须与前端 schema 里标记的顺序一致。
    pub fn marks(&self) -> Vec<Mark> {
        let mut m = vec![];
        for (k, v) in [("b", self.b), ("i", self.i), ("u", self.u), ("s", self.s)] {
            if let Some(v) = v {
                m.push(Mark::new(k, json!({"v": v})));
            }
        }
        for (k, v) in [("color", &self.color), ("hl", &self.hl)] {
            if let Some(v) = v {
                m.push(Mark::new(k, json!({"v": v})));
            }
        }
        if let Some(v) = self.size {
            m.push(Mark::new("size", json!({"v": v})));
        }
        if self.ascii.is_some() || self.ea.is_some() {
            m.push(Mark::new("font", json!({"ascii": self.ascii, "ea": self.ea})));
        }
        if let Some(v) = &self.va {
            m.push(Mark::new("va", json!({"v": v})));
        }
        m
    }

    pub fn from_marks(marks: &[Mark]) -> Self {
        let mut r = Run::default();
        for m in marks {
            let v = m.attrs.get("v");
            let b = v.and_then(Value::as_bool).or(Some(true));
            let s = |k: &str| m.attrs.get(k).and_then(Value::as_str).map(str::to_string);
            match m.kind.as_str() {
                "b" => r.b = b,
                "i" => r.i = b,
                "u" => r.u = b,
                "s" => r.s = b,
                "color" => r.color = s("v"),
                "hl" => r.hl = s("v"),
                "size" => r.size = v.and_then(Value::as_f64),
                "font" => (r.ascii, r.ea) = (s("ascii"), s("ea")),
                "va" => r.va = s("v"),
                _ => {}
            }
        }
        r
    }

    /// 用 other 里有值的项覆盖自己。
    pub fn merge(&mut self, o: &Run) {
        macro_rules! m { ($($f:ident),*) => { $(if o.$f.is_some() { self.$f = o.$f.clone(); })* } }
        m!(b, i, u, s, color, hl, size, ascii, ea, va);
    }
}

impl Para {
    pub fn merge(&mut self, o: &Para) {
        macro_rules! m { ($($f:ident),*) => { $(if o.$f.is_some() { self.$f = o.$f.clone(); })* } }
        if o.line.is_some() || o.line_pt.is_some() {
            (self.line, self.line_pt) = (None, None);
        }
        if o.first.is_some() || o.first_ch.is_some() {
            (self.first, self.first_ch) = (None, None);
        }
        m!(style, align, left, right, first, first_ch, before, after, line, line_pt, num, lvl, pbb, ol);
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Style {
    pub id: String,
    /// Word 里的英文内部名，如 heading 1
    pub name: String,
    /// paragraph / character / table
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    pub default: bool,
    pub hidden: bool,
    /// 原文件里没有、由我们补上的样式，用到时才写入
    pub added: bool,
    /// 样式自己的设置，不含继承
    pub p: Para,
    pub r: Run,
    /// 本次编辑对样式定义的修改，保存时写回
    pub set_p: Para,
    pub set_r: Run,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Level {
    pub fmt: String,
    pub text: String,
    pub start: i64,
    pub left: Option<f64>,
    pub first: Option<f64>,
    /// 上级编号一律用阿拉伯数字（第一章下面是 1.1 而不是 一.1）
    #[serde(default)]
    pub lgl: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Num {
    pub id: i64,
    /// 编号相同的列表共用计数
    pub group: String,
    pub levels: Vec<Level>,
    /// 在这里新建的列表：bullet / decimal，保存时写入文件
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
}

impl Num {
    pub fn create(id: i64, kind: &str) -> Num {
        let levels = (0..9)
            .map(|l| {
                let (fmt, text) = if kind == "bullet" {
                    ("bullet", ["●", "○", "■"][l % 3].to_string())
                } else {
                    (["decimal", "lowerLetter", "lowerRoman"][l % 3], format!("%{}.", l + 1))
                };
                Level {
                    fmt: fmt.into(),
                    text,
                    start: 1,
                    left: Some(21.0 * (l + 1) as f64),
                    first: Some(-21.0),
                    lgl: false,
                }
            })
            .collect();
        Num { id, group: format!("new{id}"), levels, kind: Some(kind.into()) }
    }
}

/// 页眉页脚里的域，用私有字符占位，由界面换成实际内容。
pub const F_PAGE: char = '\u{e001}';
pub const F_PAGES: char = '\u{e002}';
pub const F_CHAPTER_NUM: char = '\u{e003}';
pub const F_CHAPTER: char = '\u{e004}';

/// 一节的页眉页脚和页码设置。
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Section {
    /// 这一节怎样开始：nextPage / continuous / oddPage / evenPage
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start: Option<i64>,
    pub fmt: String,
    /// 首页不同
    pub first: bool,
    /// 默认、偶数页、首页
    pub hd: [String; 3],
    pub ft: [String; 3],
}

/// 页面设置，长度单位是磅。
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Page {
    pub w: f64,
    pub h: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
    pub left: f64,
    /// 装订线，显示时加在左边距上
    pub gutter: f64,
    /// 奇偶页的页眉页脚不同
    pub even: bool,
    pub sec: Section,
    pub header: String,
    pub footer: String,
    pub page_num: bool,
    /// 文档网格的行距（磅）
    pub grid: Option<f64>,
    /// 用户改过页眉页脚，保存时重写
    pub hf_changed: bool,
}

impl Page {
    /// 改了页眉、页脚或页码之后，界面按这份显示。
    pub fn sync_section(&mut self) {
        let foot = match (self.footer.is_empty(), self.page_num) {
            (_, false) => self.footer.clone(),
            (true, true) => F_PAGE.to_string(),
            (false, true) => format!("{}  {F_PAGE}", self.footer),
        };
        (self.sec.hd[0], self.sec.ft[0]) = (self.header.clone(), foot);
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct DocAttrs {
    /// 全文默认格式
    pub def_p: Para,
    pub def_r: Run,
    pub styles: Vec<Style>,
    pub nums: Vec<Num>,
    pub page: Page,
}

pub fn doc_attrs(doc: &Node) -> Result<DocAttrs, String> {
    serde_json::from_value(Value::Object(doc.attrs.clone())).map_err(|e| format!("文档数据不完整：{e}"))
}

impl DocAttrs {
    pub fn style(&self, id: &str) -> Option<&Style> {
        self.styles.iter().find(|s| s.id == id)
    }
    /// 合并默认值和继承链之后的样式。
    pub fn effective(&self, id: Option<&str>) -> (Para, Run) {
        let first = id
            .and_then(|i| self.style(i))
            .or_else(|| self.styles.iter().find(|s| s.default && s.kind == "paragraph"));
        let (mut chain, mut next) = (vec![], first);
        while let Some(s) = next.filter(|_| chain.len() < 20) {
            chain.push(s);
            next = s.base.as_deref().and_then(|b| self.style(b));
        }
        let (mut p, mut r) = (self.def_p.clone(), self.def_r.clone());
        for s in chain.iter().rev() {
            p.merge(&s.p);
            r.merge(&s.r);
        }
        (p, r)
    }
}

/// 去掉空值并统一数字写法，让来自浏览器的节点能和读取时的节点直接比较。
pub fn normalize(n: &mut Node) {
    fn fix(v: &mut Value) {
        match v {
            Value::Number(x) => {
                if let Some(f) = x.as_f64().filter(|f| f.fract() == 0.0 && f.abs() < 1e15) {
                    *v = json!(f as i64);
                }
            }
            Value::Array(a) => a.iter_mut().for_each(fix),
            Value::Object(o) => o.values_mut().for_each(fix),
            _ => {}
        }
    }
    n.walk_mut(&mut |n| {
        for m in std::iter::once(&mut n.attrs).chain(n.marks.iter_mut().map(|m| &mut m.attrs)) {
            m.retain(|_, v| !v.is_null());
            m.values_mut().for_each(fix);
        }
    });
}
