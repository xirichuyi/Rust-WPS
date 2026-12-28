//! 套用模板：以别人的模板文件为底，把自己的内容按模板里每种段落的样子填进去。
//!
//! 做法是先把两份文档都认成“摘要、目录、正文章节、参考文献、致谢……”几个区域，
//! 从模板里为每种内容（各级标题、正文、图题、表题、参考文献……）学一个样板段落，
//! 再用样板重写自己的内容。封面、声明、页眉页脚、分节、目录格式都原样来自模板。
use std::collections::HashMap;

use serde::Serialize;
use serde_json::{Map, Value, json};

use super::{Package, Word};
use super::import::Import;
use super::model::*;
use super::number::{chinese, labels, spec, toc_items};
use super::read::push_text;

type Res<T> = Result<T, String>;

/// 告诉用户做了什么、还有什么要自己处理。
#[derive(Default, Serialize)]
pub struct Report {
    pub done: Vec<String>,
    pub todo: Vec<String>,
}

const MISSING: &str = "【待补充】";

// ======== 认内容 ========

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Kind {
    Front,
    AbsCn,
    AbsEn,
    Toc,
    Body,
    Refs,
    Ack,
    Appendix,
    Works,
    Other,
}

struct Region {
    kind: Kind,
    /// 有单独一段标题（“摘要”自成一段）。没有时内容从 start 开始
    head: bool,
    start: usize,
    end: usize,
}

impl Region {
    fn content(&self) -> std::ops::Range<usize> {
        self.start + self.head as usize..self.end
    }
}

fn norm(t: &str) -> String {
    t.chars().filter(|c| !c.is_whitespace() && !"：:　【】[]".contains(*c)).collect::<String>().to_lowercase()
}

/// 手打的标题编号。
#[derive(Clone, Debug, PartialEq)]
enum Manual {
    /// 第一章 / 第1章
    Chapter { cn: bool },
    /// 1.1、1.1.1，或单独的 1
    Dotted(usize),
    /// 一、
    Cn,
    /// （一）
    CnParen,
    /// 1. 或 1、
    Dec(char),
    /// （1）
    DecParen,
}

const CN_NUM: &str = "〇零一二三四五六七八九十百";

/// 拆出开头的编号：(种类, 编号后的空白, 其余文字)
fn manual(t: &str) -> Option<(Manual, String, String)> {
    let t = t.trim_start();
    let c: Vec<char> = t.chars().collect();
    let run = |from: usize, ok: &dyn Fn(char) -> bool| c[from.min(c.len())..].iter().take_while(|x| ok(**x)).count();
    let digit = |x: char| x.is_ascii_digit();
    let cnum = |x: char| CN_NUM.contains(x);
    let done = |k: Manual, n: usize| {
        let gap = run(n, &|x| x.is_whitespace());
        Some((k, c[n..n + gap].iter().collect(), c[n + gap..].iter().collect()))
    };
    if c.first() == Some(&'第') {
        let gap = run(1, &|x| x == ' ');
        let (d, z) = (run(1 + gap, &digit), run(1 + gap, &cnum));
        let n = 1 + gap + d.max(z);
        let n = n + run(n, &|x| x == ' ');
        return (d.max(z) > 0 && c.get(n) == Some(&'章')).then(|| done(Manual::Chapter { cn: z > 0 }, n + 1))?;
    }
    if matches!(c.first(), Some('（' | '(')) {
        let (d, z) = (run(1, &digit), run(1, &cnum));
        let n = 1 + d.max(z);
        return (d.max(z) > 0 && d <= 2 && matches!(c.get(n), Some('）' | ')')))
            .then(|| done(if z > 0 { Manual::CnParen } else { Manual::DecParen }, n + 1))?;
    }
    let z = run(0, &cnum);
    if z > 0 {
        return (c.get(z) == Some(&'、')).then(|| done(Manual::Cn, z + 1))?;
    }
    let mut n = run(0, &digit);
    if n == 0 || n > 2 {
        return None;
    }
    let mut parts = 1;
    while matches!(c.get(n), Some('.' | '．')) && (1..=2).contains(&run(n + 1, &digit)) {
        n += 1 + run(n + 1, &digit);
        parts += 1;
    }
    match c.get(n) {
        Some(p @ ('.' | '、' | '．')) if parts == 1 => done(Manual::Dec(*p), n + 1),
        Some('.' | '．') => done(Manual::Dotted(parts), n + 1),
        // “2026年”“3个”之类不是编号
        Some(x) if parts > 1 || x.is_whitespace() => done(Manual::Dotted(parts), n),
        _ => None,
    }
}

/// 图题、表题：(图或表, 章, 序号, 其余文字)。没有章号时章是空的。
struct Cap {
    fig: bool,
    chapter: String,
    n: String,
    sep: String,
    gap: String,
    title: String,
}
fn caption(t: &str) -> Option<Cap> {
    let t = t.trim();
    if t.chars().count() > 90 || t.ends_with(['。', '；', '，']) {
        return None;
    }
    let mut it = t.chars();
    let fig = match it.next()? {
        '图' => true,
        '表' => false,
        _ => return None,
    };
    let (k, len) = figure_number(it.as_str())?;
    let rest = &it.as_str()[len..];
    let title = rest.trim_start_matches([' ', '\u{3000}', '\t', '\u{a0}', ':', '：', '.', '、']);
    // “图 3.1 是……”这种正文不算，除非后面确实有空隙或直接结束
    if title.starts_with(['是', '为', '中', '所', '给', '展', '显', '列', '的']) && title.len() == rest.len() {
        return None;
    }
    Some(Cap { fig, chapter: k.0, n: k.1, sep: k.2, gap: rest[..rest.len() - title.len()].into(), title: title.into() })
}
/// 读 “ 3-1”“3.1”“5”，返回 ((章, 序号, 连接符), 用掉的字节)
fn figure_number(t: &str) -> Option<((String, String, String), usize)> {
    let lead = t.len() - t.trim_start_matches([' ', '\u{a0}']).len();
    let digits = |s: &str| s.len() - s.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let s = &t[lead..];
    let a = match digits(s) {
        0 if s.starts_with(|c: char| c.is_ascii_uppercase()) => 1, // 附录 A.1
        n => n,
    };
    if a == 0 || a > 3 {
        return None;
    }
    if let Some(c) = s[a..].chars().next().filter(|c| ".-－–—．".contains(*c)) {
        let b = digits(&s[a + c.len_utf8()..]);
        if (1..=3).contains(&b) {
            let from = a + c.len_utf8();
            return Some(((s[..a].into(), s[from..from + b].into(), c.into()), lead + from + b));
        }
    }
    s.starts_with(|c: char| c.is_ascii_digit()).then(|| ((String::new(), s[..a].into(), String::new()), lead + a))
}

/// 一份文档加上识别时反复用到的信息。
struct Scan<'a> {
    a: DocAttrs,
    blocks: &'a [Node],
    labels: Vec<String>,
    /// 正文字号
    size: f64,
    styled: bool,
}

/// 一段里字数最多的那种格式
fn dominant(n: &Node) -> Vec<Mark> {
    let mut sizes: Vec<(&[Mark], usize)> = vec![];
    for c in n.content.iter().filter(|c| c.kind == "text") {
        let len = c.text.as_deref().map_or(0, |t| t.chars().filter(|c| !c.is_whitespace()).count());
        match sizes.iter_mut().find(|s| s.0 == c.marks) {
            Some(s) => s.1 += len,
            None => sizes.push((&c.marks, len)),
        }
    }
    sizes.into_iter().max_by_key(|s| s.1).map(|s| s.0.to_vec()).unwrap_or_default()
}

fn has(n: &Node, f: &dyn Fn(&Node) -> bool) -> bool {
    let mut hit = false;
    n.walk(&mut |c| hit |= f(c));
    hit
}
fn is_math(n: &Node) -> bool {
    n.kind == "raw" && matches!(n.str("label"), Some("公式" | "嵌入对象"))
}
fn is_picture(n: &Node) -> bool {
    n.kind == "image" || n.kind == "raw" && matches!(n.str("label"), Some("图表" | "图形"))
}
fn is_break(n: &Node) -> bool {
    n.kind == "br" && n.attrs.contains_key("page")
}
/// 没有可见内容的段落（可以带分页符）
fn is_blank(n: &Node) -> bool {
    n.kind == "para" && n.plain().trim().is_empty() && !has(n, &|c| is_math(c) || is_picture(c) || c.kind == "raw" && c.str("label").is_some())
}

impl<'a> Scan<'a> {
    fn new(a: DocAttrs, blocks: &'a [Node]) -> Self {
        let mut s = Scan { labels: labels(&a, blocks), size: 12.0, styled: false, a, blocks };
        let mut by: HashMap<i64, usize> = HashMap::new();
        for n in blocks.iter().filter(|n| n.kind == "para") {
            *by.entry((s.run(n).size.unwrap_or(10.5) * 2.0) as i64).or_default() += n.plain().chars().count();
        }
        s.size = by.into_iter().max_by_key(|e| (e.1, e.0)).map_or(12.0, |e| e.0 as f64 / 2.0);
        s.styled = blocks.iter().filter(|n| s.outline(n).is_some()).count() > 1;
        s
    }
    /// 段落主要文字的实际格式
    fn run(&self, n: &Node) -> Run {
        let mut r = self.a.effective(n.str("style")).1;
        let m = dominant(n);
        if let Some(c) = m.iter().find(|m| m.kind == "cs").and_then(|m| self.a.style(m.attrs.get("v")?.as_str()?)) {
            r.merge(&c.r);
        }
        r.merge(&Run::from_marks(&m));
        r
    }
    fn para(&self, n: &Node) -> Para {
        let mut p = self.a.effective(n.str("style")).0;
        p.merge(&n.para());
        p
    }
    fn outline(&self, n: &Node) -> Option<i64> {
        (n.kind == "para" && !is_blank(n)).then(|| self.para(n).ol).flatten().filter(|l| *l < 9)
    }
    /// 看起来像标题：比正文大、加粗、黑体或居中
    fn bold(&self, n: &Node) -> bool {
        let r = self.run(n);
        r.b == Some(true) || r.size.unwrap_or(0.0) > self.size + 0.4 || r.ea.as_deref().is_some_and(|f| f.contains('黑'))
    }

    /// 标题级别，从 1 开始。
    fn level(&self, i: usize) -> Option<u8> {
        let n = &self.blocks[i];
        if n.kind != "para" || is_blank(n) || has(n, &is_picture) {
            return None;
        }
        let t = n.plain();
        let t = t.trim();
        if t.chars().count() > 80 {
            return None;
        }
        if let Some(l) = self.outline(n) {
            return caption(t).is_none().then_some(l as u8 + 1);
        }
        if t.chars().count() > 45 || t.ends_with(['。', '；', '，', '：', ';', ':']) || t.contains('\t') {
            return None;
        }
        let looks = self.bold(n);
        let (k, _, rest) = match manual(t) {
            Some(m) if !m.2.trim().is_empty() || matches!(m.0, Manual::Chapter { .. }) => m,
            _ => return (looks && matches!(norm(t).as_str(), "绪论" | "引言" | "前言" | "导论" | "结论" | "总结与展望" | "结论与展望")).then_some(1),
        };
        if self.styled && !looks {
            return None;
        }
        match k {
            Manual::Chapter { .. } => Some(1),
            Manual::Dotted(n) if n > 1 => (n < 5 && !rest.starts_with(|c: char| c.is_ascii_digit())).then_some(n as u8),
            Manual::Dotted(_) | Manual::Cn => looks.then_some(1),
            Manual::CnParen => looks.then_some(2),
            Manual::Dec(_) => {
                // “一、”下面的“1.”是三级，否则“1.”就是一级
                let cn = self.blocks[..i].iter().any(|b| b.kind == "para" && matches!(manual(&b.plain()), Some((Manual::Cn, ..))));
                looks.then_some(if cn { 3 } else { 1 })
            }
            Manual::DecParen => looks.then_some(4),
        }
    }
    fn numbered(&self, i: usize) -> bool {
        !self.labels[i].is_empty() || manual(&self.blocks[i].plain()).is_some()
    }

    fn anchor(&self, i: usize) -> Option<(Kind, bool)> {
        let n = &self.blocks[i];
        if n.kind == "toc" || n.kind == "rawblock" && n.str("text").is_some_and(|t| t.lines().filter(|l| l.contains('\t')).count() > 3) {
            return Some((Kind::Toc, false));
        }
        if n.kind != "para" {
            return None;
        }
        let full = n.plain();
        let t = manual(full.trim()).map_or(full.clone(), |m| m.2);
        let t = norm(&t);
        let len = t.chars().count();
        if len < 34 {
            let k = match t.as_str() {
                "摘要" | "中文摘要" | "内容摘要" | "论文摘要" => Kind::AbsCn,
                "abstract" | "英文摘要" | "摘要abstract" => Kind::AbsEn,
                "目录" | "目次" | "contents" | "tableofcontents" => Kind::Toc,
                "参考文献" | "主要参考文献" | "references" | "参考文献references" | "参考文献reference" => Kind::Refs,
                "致谢" | "谢辞" | "致谢辞" | "致谢词" | "后记" | "acknowledgements" | "acknowledgments" => Kind::Ack,
                // “附录A 代码”“附录 代码”是标题，“附录内容如下”不是
                _ if t.starts_with("附录") && !full.contains(['。', '，']) && {
                    let rest = full.trim().split_once('录').map_or("", |x| x.1);
                    rest.is_empty() || self.level(i).is_some() || rest.starts_with(|c: char| c.is_whitespace() || c.is_ascii_alphanumeric() || "：:一二三四五六七八九十（(×".contains(c))
                } => Kind::Appendix,
                _ if ["攻读", "在学期间", "读书期间", "在校期间"].iter().any(|k| t.contains(k)) && ["成果", "论文", "发表", "获奖", "情况"].iter().any(|k| t.contains(k)) && !full.contains('。') => Kind::Works,
                _ => return None,
            };
            return Some((k, true));
        }
        // “摘要：本文……”写在同一段里
        let lead = full.trim_start().trim_start_matches(['【', '[']);
        let open = |k: &str| {
            let s = lead.get(..k.len()).is_some_and(|x| x.eq_ignore_ascii_case(k));
            s && lead[k.len()..].trim_start().starts_with(['：', ':', '】', ']'])
        };
        if ["摘要", "摘　要", "摘 要", "内容摘要"].iter().any(|k| open(k)) {
            return Some((Kind::AbsCn, false));
        }
        open("Abstract").then_some((Kind::AbsEn, false))
    }

    /// 把全文切成区域。template 为真时正文必须从章标题开始。
    fn regions(&self, template: bool) -> Vec<Region> {
        let n = self.blocks.len();
        let level: Vec<Option<u8>> = (0..n).map(|i| self.level(i)).collect();
        let anchors: Vec<Option<(Kind, bool)>> = (0..n).map(|i| self.anchor(i)).collect();
        let top = level.iter().flatten().min().copied().unwrap_or(1);
        let skip = |i: usize| ["声明", "承诺", "授权", "毕业设计", "毕业论文", "学位论文", "说明", "题目"].iter().any(|k| self.blocks[i].plain().contains(k));
        let intro = |i: usize| ["绪论", "引言", "前言", "导论"].contains(&norm(&manual(&self.blocks[i].plain()).map_or(self.blocks[i].plain(), |m| m.2)).as_str());
        let chapter = |i: &usize| level[*i] == Some(top) && anchors[*i].is_none();
        let lead = |k: Kind| matches!(k, Kind::AbsCn | Kind::AbsEn | Kind::Toc);
        let body = (0..n).filter(chapter).find(|i| (self.numbered(*i) || intro(*i)) && !(skip(*i) && self.labels[*i].is_empty())).or_else(|| {
            let last = (0..n).rev().find(|i| anchors[*i].is_some_and(|a| lead(a.0)));
            (last.unwrap_or(0)..n).filter(chapter).find(|i| !skip(*i))
        });
        let mut out = vec![Region { kind: Kind::Front, head: false, start: 0, end: 0 }];
        let mut cut = |i: usize, kind: Kind, head: bool| {
            if let Some(l) = out.last_mut() {
                l.end = i;
            }
            out.push(Region { kind, head, start: i, end: n });
        };
        let mut now = Kind::Front;
        let mut words = false; // 已经过了关键词
        for i in 0..n {
            let started = body.is_some_and(|b| i >= b);
            if body == Some(i) {
                (now, words) = (Kind::Body, false);
                cut(i, now, false);
                continue;
            }
            match anchors[i] {
                Some((k, head)) if lead(k) && !started && !matches!(now, Kind::Body) => {
                    // 目录标题后面的目录本身不另起一区
                    if k != now || head {
                        (now, words) = (k, false);
                        cut(i, k, head);
                    }
                    continue;
                }
                Some((k, _)) if !lead(k) && (started || body.is_none() && !template) => {
                    // 正文里顺带提到的小节不算
                    if !(level[i].is_some_and(|l| l > top) && self.numbered(i)) {
                        now = k;
                        cut(i, k, true);
                    }
                    continue;
                }
                _ => {}
            }
            if started && now != Kind::Body && chapter(&i) {
                now = Kind::Other;
                cut(i, now, true);
                continue;
            }
            // 没有任何章标题的短文：关键词之后就是正文
            if body.is_none() && !template && matches!(now, Kind::AbsCn | Kind::AbsEn) {
                if words && !is_blank(&self.blocks[i]) && self.blocks[i].kind != "sect" {
                    now = Kind::Body;
                    cut(i, now, false);
                } else {
                    words |= keywords(&self.blocks[i].plain()).is_some();
                }
            }
        }
        if let Some(l) = out.last_mut() {
            l.end = n;
        }
        if body.is_none() && !template && !out.iter().any(|r| r.kind == Kind::Body) {
            out[0].kind = Kind::Body;
        }
        out
    }

    fn role(&self, i: usize) -> Role {
        let n = &self.blocks[i];
        match n.kind.as_str() {
            "table" => return Role::Table,
            "para" => {}
            _ => return Role::Keep,
        }
        if let Some(l) = self.level(i) {
            return Role::Head(l);
        }
        let t = n.plain();
        let bare = t.trim();
        if has(n, &is_picture) && bare.chars().count() < 20 {
            return Role::Figure;
        }
        if has(n, &is_math) {
            let rest: String = n.content.iter().filter(|c| c.kind == "text").filter_map(|c| c.text.as_deref()).collect();
            let rest = rest.trim();
            if rest.is_empty() || equation_number(rest).is_some() || rest.chars().all(|c| "，。,.…·. ".contains(c)) {
                return Role::Equation;
            }
        }
        if let Some(c) = caption(bare) {
            let r = self.para(n);
            let near = |j: usize| self.blocks.get(j).is_some_and(|b| if c.fig { has(b, &is_picture) } else { b.kind == "table" });
            let name = n.str("style").and_then(|s| self.a.style(s)).map(|s| s.name.to_lowercase()).unwrap_or_default();
            if r.align.as_deref() == Some("center") || name.contains('题') || name == "caption" || near(i + 1) || i > 0 && near(i - 1) {
                return if c.fig { Role::FigCap } else { Role::TabCap };
            }
        }
        let name = n.str("style").and_then(|s| self.a.style(s)).map(|s| s.name.to_lowercase()).unwrap_or_default();
        let font = self.run(n).ascii.unwrap_or_default().to_lowercase();
        if name.contains("代码") || name.contains("code") || ["courier", "consolas", "mono", "menlo"].iter().any(|f| font.contains(f)) {
            return Role::Code;
        }
        if self.labels[i] == "•" { Role::Bullet } else { Role::Body }
    }
}

fn equation_number(t: &str) -> Option<String> {
    let t = t.trim().trim_matches(['…', '·', '.', ' ']);
    let t = t.strip_prefix(['（', '('])?.strip_suffix(['）', ')'])?;
    let t = t.trim_start_matches('式').trim();
    (!t.is_empty() && t.len() < 9 && t.starts_with(|c: char| c.is_ascii_alphanumeric()) && t.chars().all(|c| c.is_ascii_alphanumeric() || ".-–—．".contains(c))).then(|| t.into())
}

/// “关键词：a；b” 拆成 (标签, 内容)
fn keywords(t: &str) -> Option<(usize, String)> {
    let s = t.trim_start();
    let off = t.len() - s.len();
    let key: String = s.chars().take(12).collect::<String>().to_lowercase().chars().filter(|c| !c.is_whitespace() && !"【[".contains(*c)).collect();
    if !["关键词", "关键字", "主题词", "keywords", "keyword"].iter().any(|k| key.starts_with(k)) {
        return None;
    }
    // 标签后面必须是冒号，或者空开一段；“关键词是……”是说明文字
    let word = s.char_indices().find(|(i, c)| *i > 0 && !c.is_alphabetic() && !(*c == ' ' && s[*i..].trim_start().to_lowercase().starts_with("word"))).filter(|(i, _)| *i < 24);
    let (at, c) = word.filter(|(i, c)| "：:】]".contains(*c) || s[*i..].starts_with(['\t', '\u{3000}']) || s[*i..].starts_with("  "))?;
    let mut end = off + at + c.len_utf8();
    while let Some(c) = t[end..].chars().next().filter(|c| "：:】] \u{3000}\t".contains(*c)) {
        end += c.len_utf8();
    }
    Some((end, t[end..].trim().to_string()))
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Role {
    Head(u8),
    Body,
    Bullet,
    Figure,
    FigCap,
    TabCap,
    Table,
    Equation,
    Code,
    Keep,
}

// ======== 从模板学样板 ========

/// 样板段落：段落属性和主要文字格式。
#[derive(Clone, Default)]
struct Look {
    attrs: Map<String, Value>,
    marks: Vec<Mark>,
    text: String,
    /// 模板会自动编号
    auto: bool,
}

/// 去掉只属于模板示例文字的格式（红字提示、下划线等）。
fn plain_marks(marks: &[Mark]) -> Vec<Mark> {
    marks.iter().filter(|m| !["color", "hl", "u", "i", "s", "va", "link", "wrap"].contains(&m.kind.as_str())).cloned().collect()
}

impl Look {
    fn of(s: &Scan, i: usize) -> Look {
        let n = &s.blocks[i];
        let mut attrs = n.attrs.clone();
        for k in ["k", "pre", "post"] {
            attrs.remove(k);
        }
        Look { attrs, marks: plain_marks(&dominant(n)), text: n.plain().trim().into(), auto: !s.labels[i].is_empty() }
    }
    fn set(mut self, k: &str, v: Value) -> Look {
        if v.is_null() {
            self.attrs.remove(k);
        } else {
            self.attrs.insert(k.into(), v);
        }
        self
    }
    fn para(&self, content: Vec<Node>) -> Node {
        Node { kind: "para".into(), attrs: self.attrs.clone(), content, ..Default::default() }
    }
    fn say(&self, t: &str) -> Node {
        self.para(vec![Node::text(t, self.marks.clone())])
    }
}

/// 选最常见的写法。标题按次数，正文按字数；尽量避开红字、蓝字的说明。
fn choose(s: &Scan, picks: &[usize], by_chars: bool) -> Option<Look> {
    let mut groups: Vec<(String, usize, usize)> = vec![];
    let tinted = |i: usize| s.run(&s.blocks[i]).color.is_some_and(|c| {
        let v = i64::from_str_radix(c.trim_start_matches('#'), 16).unwrap_or(0);
        let (r, g, b) = (v >> 16, v >> 8 & 255, v & 255);
        r.max(g).max(b) - r.min(g).min(b) > 60
    });
    let clean: Vec<usize> = picks.iter().copied().filter(|i| !tinted(*i)).collect();
    for i in if clean.is_empty() { picks } else { &clean } {
        let n = &s.blocks[*i];
        let sig = format!("{:?}{:?}", n.para(), Run::from_marks(&plain_marks(&dominant(n))));
        let w = if by_chars { n.plain().chars().count() } else { 1 };
        match groups.iter_mut().find(|g| g.0 == sig) {
            Some(g) => g.1 += w,
            None => groups.push((sig, w, *i)),
        }
    }
    let best = groups.iter().map(|g| g.1).max()?;
    groups.iter().find(|g| g.1 == best).map(|g| Look::of(s, g.2))
}

struct TableLook {
    node: Node,
    first: Node,
    middle: Node,
    last: Node,
}

struct Looks {
    heads: Vec<Look>,
    body: Look,
    roles: HashMap<Role, Look>,
    /// 不编号的一级标题
    back: Look,
    table: Option<TableLook>,
    page_break: bool,
}

fn table_look(t: &Node) -> Option<TableLook> {
    let cell = |r: &Node| {
        let mut c = r.content.first()?.clone();
        // 边框照抄，但左上角那种单独的竖线不能传染给整行
        if let Some(m) = r.content.get(1) {
            c.attrs = m.attrs.clone();
        }
        for k in ["colspan", "rowspan", "colwidth", "bg"] {
            c.attrs.remove(k);
        }
        c.content = vec![c.content.iter().find(|p| p.kind == "para")?.clone()];
        let p = &mut c.content[0];
        for k in ["k", "pre", "post"] {
            p.attrs.remove(k);
        }
        p.content = vec![Node::text("x", plain_marks(&dominant(p)))];
        Some(c)
    };
    let rows = &t.content;
    let (first, last) = (cell(rows.first()?)?, cell(rows.last()?)?);
    let mid = rows.get(1).filter(|_| rows.len() > 2).and_then(cell);
    let mut node = t.clone();
    node.content.clear();
    node.attrs.remove("k");
    let middle = mid.unwrap_or_else(|| {
        let mut m = last.clone();
        m.attrs.remove("bd");
        m.attrs.remove("x");
        m
    });
    Some(TableLook { node, first, middle, last })
}

fn learn(s: &Scan, regions: &[Region]) -> Looks {
    let mut by: HashMap<Role, Vec<usize>> = HashMap::new();
    let mut tables = vec![];
    for r in regions.iter().filter(|r| r.kind == Kind::Body) {
        for i in r.content() {
            if !is_blank(&s.blocks[i]) {
                let role = s.role(i);
                if role == Role::Table {
                    // 紧跟在表题后面的才是示例表格
                    let titled = s.blocks[r.start..i].iter().rev().find(|b| !is_blank(b)).is_some_and(|b| caption(&b.plain()).is_some_and(|c| !c.fig));
                    if titled || tables.is_empty() {
                        tables.push((titled, i));
                    }
                }
                by.entry(role).or_default().push(i);
            }
        }
    }
    let named = |names: &[&str], p: Value, r: Value| -> Option<Look> {
        let st = s.a.styles.iter().find(|x| x.kind == "paragraph" && names.iter().any(|n| x.name.to_lowercase().contains(n)))?;
        let mut a = map(p);
        a.insert("style".into(), json!(st.id));
        let auto = s.a.effective(Some(&st.id)).0.num.is_some_and(|n| n > 0 && s.a.nums.iter().any(|x| x.id == n));
        let marks = serde_json::from_value::<Run>(r).unwrap_or_default().marks();
        Some(Look { attrs: a, marks, text: String::new(), auto })
    };
    let pick = |r: Role, chars: bool| by.get(&r).and_then(|v| choose(s, v, chars));
    let all: Vec<usize> = (0..s.blocks.len()).filter(|i| s.role(*i) == Role::Body && s.blocks[*i].plain().chars().count() > 20).collect();
    let body = pick(Role::Body, true)
        .or_else(|| named(&["论文正文", "正文首行", "body text"], json!({}), json!({})))
        .or_else(|| choose(s, &all, true))
        .unwrap_or_else(|| Look { attrs: map(json!({"firstCh": 2, "line": 1.5})), ..Default::default() });
    let body = ["num", "lvl", "pbb"].iter().fold(body, |b, k| b.set(k, Value::Null));

    let mut heads: Vec<Look> = vec![];
    for l in 1..=6u8 {
        let mut h = pick(Role::Head(l), false).or_else(|| named(&[&format!("heading {l}")], json!({}), json!({})));
        if h.is_none() {
            h = heads.last().cloned().map(|p| Look { text: String::new(), auto: false, ..p });
        }
        let mut h = h.unwrap_or_else(|| body.clone());
        // 直接调格式做出来的标题补上大纲级别，这样才能生成目录
        let st = s.a.effective(h.attrs.get("style").and_then(Value::as_str)).0;
        if h.attrs.get("ol").is_none() && st.ol != Some(l as i64 - 1) {
            h = h.set("ol", json!(l - 1));
        }
        heads.push(h);
    }
    // 有的模板三级标题误挂在另一个列表上，第三章里会编成 1.1.1。写法一致时改用一级标题的列表
    let list = |h: &Look| -> Option<(i64, i64)> {
        let st = s.a.effective(h.attrs.get("style").and_then(Value::as_str)).0;
        let get = |k: &str, d: Option<i64>| h.attrs.get(k).and_then(Value::as_i64).or(d);
        Some((get("num", st.num).filter(|n| *n > 0)?, get("lvl", st.lvl).unwrap_or(0)))
    };
    let level = |n: i64, l: i64| s.a.nums.iter().find(|x| x.id == n).and_then(|x| Some((x.group.as_str(), x.levels.get(l as usize)?)));
    if let Some((first, 0)) = list(&heads[0]) {
        for h in heads.iter_mut().skip(1).filter(|h| h.auto) {
            let Some((n, l)) = list(h).filter(|(n, l)| *n != first && *l > 0) else { continue };
            if let (Some(a), Some(b)) = (level(first, l), level(n, l))
                && a.0 != b.0 && a.1.text.trim() == b.1.text.trim() && a.1.fmt == b.1.fmt
            {
                *h = h.clone().set("num", json!(first)).set("lvl", json!(l));
            }
        }
    }
    let heads1: Vec<usize> = regions.iter().filter(|r| matches!(r.kind, Kind::Refs | Kind::Ack | Kind::Works | Kind::Appendix) && r.head).map(|r| r.start).collect();
    let back = choose(s, &heads1, false).unwrap_or_else(|| {
        let h = heads[0].clone();
        if h.auto { h.set("num", json!(0)) } else { h }
    });
    // 模板的章标题前面有没有分页
    let chapters = by.get(&Role::Head(1)).cloned().unwrap_or_default();
    let page_break = chapters.iter().skip(1).any(|i| {
        let before = s.blocks[..*i].iter().rev().take_while(|b| is_blank(b) || b.kind == "sect").any(|b| b.kind == "sect" && b.attrs.get("sec").and_then(|x| x["kind"].as_str()) != Some("continuous") || has(b, &is_break));
        before || s.blocks[i - 1].content.last().is_some_and(is_break) || s.blocks[*i].content.first().is_some_and(is_break)
    });
    let center = |b: &Look| ["left", "right", "first", "line", "linePt", "x"].iter().fold(b.clone(), |b, k| b.set(k, Value::Null)).set("align", json!("center")).set("firstCh", json!(0));
    let mut roles = HashMap::new();
    let small = json!({"size": 10.5});
    let cap = pick(Role::FigCap, false).or_else(|| named(&["图题", "题注", "caption"], json!({"align": "center"}), json!({})));
    let tcap = pick(Role::TabCap, false).or_else(|| named(&["表题"], json!({"align": "center"}), json!({}))).or_else(|| cap.clone());
    let cap = cap.or_else(|| tcap.clone());
    let plain = || {
        let mut c = center(&body);
        c.marks.retain(|m| m.kind != "size" && m.kind != "rpr");
        let mut r = Run::from_marks(&c.marks);
        r.merge(&serde_json::from_value(small.clone()).unwrap_or_default());
        c.marks = r.marks();
        c
    };
    roles.insert(Role::FigCap, cap.unwrap_or_else(plain));
    roles.insert(Role::TabCap, tcap.unwrap_or_else(plain).set("pbb", Value::Null));
    // 固定行距会把图片切掉一截，图片段落一律用倍数行距
    let fig = pick(Role::Figure, false).unwrap_or_else(|| center(&body));
    let p = s.a.effective(fig.attrs.get("style").and_then(Value::as_str)).0;
    let fig = if fig.attrs.contains_key("linePt") || p.line_pt.is_some() { fig.set("linePt", Value::Null).set("line", json!(1)) } else { fig };
    roles.insert(Role::Figure, fig.set("align", json!("center")).set("left", Value::Null).set("first", Value::Null).set("firstCh", json!(0)));
    roles.insert(Role::Equation, pick(Role::Equation, false).unwrap_or_else(|| center(&body)));
    let code = pick(Role::Code, true).or_else(|| named(&["代码", "code"], json!({}), json!({}))).unwrap_or_else(|| {
        let mut c = body.clone().set("firstCh", json!(0)).set("first", Value::Null).set("align", json!("left"));
        c.marks.extend(Run { ascii: Some("Courier New".into()), ea: Some("宋体".into()), ..Default::default() }.marks());
        c
    });
    roles.insert(Role::Code, code);
    tables.sort_by_key(|t| !t.0);
    let table = tables.first().and_then(|t| table_look(&s.blocks[t.1]));
    Looks { heads, body, roles, back, table, page_break }
}

// ======== 重写 ========

struct Maker<'a> {
    src: Scan<'a>,
    looks: Looks,
    imp: Import<'a>,
    /// 旧图表编号 -> 新编号
    figures: HashMap<(char, String), String>,
    counts: [i64; 9],
    captions: [i64; 2],
    cap_format: [(String, String); 2],
    bullets: Option<i64>,
    width: f64,
    stats: [usize; 6],
    same_number: bool,
}

impl Maker<'_> {
    /// 行内内容换成样板的格式，只保留加粗、斜体、下划线和上下标。
    fn inlines(&mut self, items: &[Node], base: &[Mark], emphasis: bool) -> Vec<Node> {
        let mut out: Vec<Node> = vec![];
        let with = |r: Run| -> Vec<Mark> {
            let mut b = Run::from_marks(base);
            b.merge(&r);
            // 顺序：文字格式、cs、rpr
            let mut m = b.marks();
            m.extend(base.iter().filter(|m| m.kind == "cs").cloned());
            m.extend(base.iter().filter(|m| m.kind == "rpr").cloned());
            m
        };
        for n in items {
            let r = Run::from_marks(&n.marks);
            let mut keep = Run { va: r.va, ..Default::default() };
            if emphasis {
                keep.b = r.b.filter(|b| *b);
                keep.i = r.i.filter(|b| *b);
                keep.u = r.u.filter(|b| *b);
            } else {
                keep.i = r.i.filter(|b| *b);
            }
            match n.kind.as_str() {
                "text" => push_text(&mut out, n.text.as_deref().unwrap_or(""), &with(keep)),
                "br" if !is_break(n) => out.push(Node { marks: with(keep), ..n.clone() }),
                "image" => {
                    if let Some(i) = self.imp.image(n, self.width) {
                        out.push(i);
                    }
                }
                "raw" => match self.imp.raw(n) {
                    super::import::Raw::Text(t, sup) => {
                        if sup {
                            keep.va = Some("super".into());
                        }
                        push_text(&mut out, &t, &with(keep));
                    }
                    super::import::Raw::Node(n) => out.push(n),
                    super::import::Raw::None => {}
                },
                _ => {}
            }
        }
        out
    }

    fn trim(items: &mut Vec<Node>) {
        while let Some(f) = items.first_mut().filter(|f| f.kind == "text") {
            let t = f.text.as_deref().unwrap_or("").trim_start().to_string();
            if t.is_empty() {
                items.remove(0);
                continue;
            }
            f.text = Some(t);
            break;
        }
        while let Some(l) = items.last_mut().filter(|f| f.kind == "text") {
            let t = l.text.as_deref().unwrap_or("").trim_end().to_string();
            if t.is_empty() {
                items.pop();
                continue;
            }
            l.text = Some(t);
            break;
        }
    }

    /// 从开头去掉 n 个字节的文字（编号）。
    fn drop_front(items: &mut Vec<Node>, mut n: usize) {
        while n > 0 {
            let Some(f) = items.first_mut().filter(|f| f.kind == "text") else { return };
            let t = f.text.clone().unwrap_or_default();
            if t.len() <= n {
                n -= t.len();
                items.remove(0);
            } else {
                f.text = t.get(n..).map(str::to_string);
                return;
            }
        }
    }

    fn head(&mut self, i: usize, level: u8, numbered: bool) -> Node {
        let l = (level as usize).clamp(1, 6);
        let look = if l == 1 && !numbered { self.looks.back.clone() } else { self.looks.heads[l - 1].clone() };
        let n = self.src.blocks[i].clone();
        let mut items = self.inlines(&n.content, &look.marks, false);
        items.retain(|n| n.kind != "br");
        Self::trim(&mut items);
        let own = manual(&n.plain());
        let text: String = items.iter().map(Node::plain).collect();
        if numbered {
            self.counts[l - 1] += 1;
            self.counts[l..].fill(0);
            if l == 1 {
                self.captions = [0; 2];
            }
        }
        let format = manual(&look.text);
        let mut lead = None;
        if look.auto || format.is_some() {
            // 模板有自己的编号，去掉原来手打的
            if let Some((_, _, rest)) = &own {
                Self::drop_front(&mut items, text.len().saturating_sub(rest.len()));
            }
            if let (false, true, Some((k, gap, _))) = (look.auto, numbered, format) {
                let c = &self.counts;
                let num = c[l - 1];
                lead = Some(match k {
                    Manual::Chapter { cn } => format!("第{}章", if cn { chinese(num) } else { num.to_string() }),
                    Manual::Dotted(p) => c[..p.max(l).min(l)].iter().map(i64::to_string).collect::<Vec<_>>().join("."),
                    Manual::Cn => format!("{}、", chinese(num)),
                    Manual::CnParen => format!("（{}）", chinese(num)),
                    Manual::Dec(p) => format!("{num}{p}"),
                    Manual::DecParen => format!("（{num}）"),
                } + &gap);
            }
        } else if !self.src.labels[i].is_empty() && own.is_none() {
            lead = Some(format!("{} ", self.src.labels[i]));
        }
        if let Some(t) = lead {
            items.insert(0, Node::text(t, look.marks.clone()));
        }
        let mut p = look.para(items);
        p.attrs.remove("pbb");
        if look.attrs.get("pbb").is_some_and(|v| v == true) || l == 1 && self.looks.page_break {
            p.attrs.insert("pbb".into(), json!(true));
        }
        self.stats[0] += 1;
        p
    }

    /// 图题、表题：编号改成模板的写法，记下新旧对应关系以便改正文里的引用。
    fn caption(&mut self, i: usize, role: Role) -> Node {
        let look = self.looks.roles[&role].clone();
        let n = self.src.blocks[i].clone();
        let mut items = self.inlines(&n.content, &look.marks, false);
        Self::trim(&mut items);
        let text: String = items.iter().map(Node::plain).collect();
        let Some(c) = caption(&text) else { return look.para(items) };
        let k = !c.fig as usize;
        self.captions[k] += 1;
        let (sep, gap) = self.cap_format[k].clone();
        let new = if sep.is_empty() {
            // 模板用“图1”全文连续编号
            self.stats[if c.fig { 2 } else { 3 }] += 1;
            self.stats[if c.fig { 2 } else { 3 }].to_string()
        } else {
            self.stats[if c.fig { 2 } else { 3 }] += 1;
            if c.chapter.is_empty() { format!("{}{sep}{}", self.counts[0].max(1), self.captions[k]) } else { format!("{}{sep}{}", c.chapter, c.n) }
        };
        let kind = if c.fig { '图' } else { '表' };
        let old = if c.chapter.is_empty() { c.n.clone() } else { format!("{}.{}", c.chapter, c.n) };
        self.same_number &= self.figures.insert((kind, old), new.clone()).is_none();
        let used = text.len() - c.title.len();
        Self::drop_front(&mut items, used);
        let gap = if gap.is_empty() && c.gap.is_empty() { " ".into() } else if gap.is_empty() { c.gap } else { gap };
        items.insert(0, Node::text(format!("{kind}{new}{gap}"), look.marks.clone()));
        look.para(items)
    }

    fn equation(&mut self, i: usize) -> Node {
        let look = self.looks.roles[&Role::Equation].clone();
        let n = self.src.blocks[i].clone();
        let text: String = n.content.iter().filter(|c| c.kind == "text").filter_map(|c| c.text.as_deref()).collect();
        let number = equation_number(&text);
        let mut math: Vec<Node> = n.content.iter().filter(|c| c.kind != "text" && c.kind != "br").cloned().collect();
        math = self.inlines(&math, &look.marks, false);
        self.stats[4] += 1;
        let t = |s: String| Node::text(s, look.marks.clone());
        // 居中的公式加右对齐的编号：用制表位，和 Word 里的常规做法一样
        let style = look.attrs.get("style").cloned();
        let Some(num) = number else {
            return Look { attrs: map(json!({"style": style, "align": "center", "firstCh": 0})), ..look }.para(math);
        };
        let num = num.replace(['-', '–', '—', '．'], if self.cap_format[0].0.is_empty() { "-" } else { &self.cap_format[0].0 });
        let (open, close) = if look.text.contains('（') { ('（', '）') } else { ('(', ')') };
        let tw = (self.width * 20.0) as i64;
        let sid = style.as_ref().and_then(Value::as_str).map(|s| format!("<w:pStyle w:val=\"{}\"/>", super::xml::esc(s))).unwrap_or_default();
        let x = format!("<w:pPr>{sid}<w:tabs><w:tab w:val=\"center\" w:pos=\"{}\"/><w:tab w:val=\"right\" w:pos=\"{tw}\"/></w:tabs><w:ind w:left=\"0\" w:firstLine=\"0\" w:firstLineChars=\"0\"/><w:jc w:val=\"left\"/></w:pPr>", tw / 2);
        let mut items = vec![t("\t".into())];
        items.extend(self.imp.inline_math(math));
        items.push(t(format!("\t{open}{num}{close}")));
        let x = self.imp.pool(x);
        Look { attrs: map(json!({"style": style, "align": "left", "left": 0, "first": 0, "x": x})), ..look }.para(items)
    }

    fn table(&mut self, n: &Node) -> Node {
        let mut t = n.clone();
        t.attrs.remove("k");
        t.attrs.remove("x");
        let pictures = has(n, &is_picture);
        let look = self.looks.table.as_ref().filter(|_| !pictures).map(|l| (l.node.clone(), l.first.clone(), l.middle.clone(), l.last.clone()));
        // 列宽按比例缩到版心以内
        let mut cols: Vec<f64> = vec![];
        if let Some(r) = n.content.first() {
            for c in &r.content {
                let w = c.attrs.get("colwidth").and_then(Value::as_array);
                cols.extend(w.into_iter().flatten().filter_map(Value::as_f64));
            }
        }
        let total: f64 = cols.iter().sum::<f64>() * 0.75;
        let scale = if total > self.width { self.width / total } else { 1.0 };
        if let Some((node, ..)) = &look {
            t.attrs = node.attrs.clone();
        }
        t.attrs.insert("align".into(), json!("center"));
        let body = self.looks.body.clone();
        let figure = self.looks.roles[&Role::Figure].clone();
        let rows = t.content.len();
        for (r, row) in t.content.iter_mut().enumerate() {
            ["x", "ht", "hx"].iter().for_each(|k| {
                row.attrs.remove(*k);
            });
            for c in &mut row.content {
                let last = r + c.num("rowspan").unwrap_or(1.0) as usize >= rows;
                let model = look.as_ref().map(|(_, f, m, l)| if r == 0 { f } else if last { l } else { m });
                if let Some(m) = model {
                    for k in ["bd", "va", "bg", "x"] {
                        c.attrs.remove(k);
                        if let Some(v) = m.attrs.get(k) {
                            c.attrs.insert(k.into(), v.clone());
                        }
                    }
                } else {
                    c.attrs.remove("x");
                }
                if let Some(w) = c.attrs.get_mut("colwidth").and_then(Value::as_array_mut) {
                    w.iter_mut().for_each(|v| *v = json!((v.as_f64().unwrap_or(0.0) * scale).round()));
                }
                let mut kids = vec![];
                for p in &c.content {
                    if p.kind == "table" {
                        kids.push(self.table(p));
                        continue;
                    }
                    if p.kind != "para" || is_blank(p) && c.content.len() > 1 {
                        continue;
                    }
                    let base = match model {
                        Some(m) => Look { attrs: m.content[0].attrs.clone(), marks: m.content[0].content[0].marks.clone(), ..Default::default() },
                        None if has(p, &is_picture) || pictures => figure.clone(),
                        None => body.clone().set("firstCh", json!(0)).set("first", Value::Null).set("align", p.attrs.get("align").cloned().unwrap_or(json!("center"))),
                    };
                    let items = self.inlines(&p.content, &base.marks, r > 0);
                    kids.push(base.para(items));
                }
                if !kids.last().is_some_and(|k| k.kind == "para") {
                    kids.push(body.para(vec![]));
                }
                c.content = kids;
            }
        }
        self.stats[5] += 1;
        t
    }

    /// 把源文档一段范围写成模板的样子。
    fn convert(&mut self, range: std::ops::Range<usize>, body: &Look, shift: u8, chapters: bool) -> Vec<Node> {
        let mut out: Vec<(Role, Node)> = vec![];
        for i in range {
            let n = &self.src.blocks[i];
            if is_blank(n) || n.kind == "sect" || n.kind == "toc" {
                continue;
            }
            let n = n.clone();
            let role = self.src.role(i);
            let node = match role {
                Role::Head(l) => {
                    let l = l.saturating_sub(shift).max(1);
                    let numbered = !chapters || l > 1 || self.src.numbered(i) || self.unnumbered();
                    self.head(i, l, numbered)
                }
                Role::FigCap | Role::TabCap => self.caption(i, role),
                Role::Equation => self.equation(i),
                Role::Table => self.table(&n),
                Role::Figure | Role::Code => {
                    let look = self.looks.roles[&role].clone();
                    let items = self.inlines(&n.content, &look.marks, false);
                    look.para(items)
                }
                Role::Keep => match self.imp.block(&n) {
                    Some(b) => b,
                    None => continue,
                },
                Role::Body | Role::Bullet => {
                    let mut look = body.clone();
                    if role == Role::Bullet {
                        let id = *self.bullets.get_or_insert_with(|| self.imp.new_list());
                        look = look.set("num", json!(id)).set("lvl", json!(n.para().lvl.unwrap_or(0))).set("firstCh", Value::Null).set("first", Value::Null).set("x", Value::Null);
                    }
                    self.stats[1] += 1;
                    // 用软回车分段的拆成真正的段落
                    let label = self.src.labels[i].clone();
                    for (j, part) in n.content.split(|c| c.kind == "br").enumerate() {
                        let mut items = self.inlines(part, &look.marks, true);
                        Self::trim(&mut items);
                        if items.is_empty() {
                            continue;
                        }
                        if j == 0 && !label.is_empty() && role == Role::Body {
                            items.insert(0, Node::text(label.clone() + if label.ends_with(['）', '、', ')']) { "" } else { " " }, look.marks.clone()));
                        }
                        out.push((role, look.para(items)));
                    }
                    continue;
                }
            };
            out.push((role, node));
        }
        // 表题在表上方，图题在图下方
        let mut i = 0;
        while i + 1 < out.len() {
            let before = if i > 0 { Some(out[i - 1].0) } else { None };
            let after = out.get(i + 2).map(|o| o.0);
            match (out[i].0, out[i + 1].0) {
                (Role::Table, Role::TabCap) if before != Some(Role::TabCap) && after != Some(Role::Table) => {
                    out.swap(i, i + 1);
                    i += 1;
                }
                (Role::FigCap, Role::Figure) if before != Some(Role::Figure) && after != Some(Role::FigCap) => {
                    out.swap(i, i + 1);
                    i += 1;
                }
                _ => {}
            }
            i += 1;
        }
        out.into_iter().map(|o| o.1).collect()
    }

    /// 源文档的章标题全都没编号（那就都按要编号处理）
    fn unnumbered(&self) -> bool {
        !(0..self.src.blocks.len()).any(|i| self.src.level(i).is_some() && self.src.numbered(i))
    }
}

/// 正文里的“图3-1”“表 2”“式(2-1)”跟着改成新编号。
fn renumber(n: &mut Node, map: &HashMap<(char, String), String>, sep: &str) {
    n.walk_mut(&mut |n| {
        let Some(t) = n.text.as_ref().filter(|t| t.contains(['图', '表', '式'])) else { return };
        let mut out = String::with_capacity(t.len());
        let mut rest = t.as_str();
        while let Some(c) = rest.chars().next() {
            rest = &rest[c.len_utf8()..];
            out.push(c);
            if c == '图' || c == '表' {
                let Some(((a, b, _), used)) = figure_number(rest) else { continue };
                let key = if a.is_empty() { b } else { format!("{a}.{b}") };
                if let Some(new) = map.get(&(c, key)) {
                    out += new;
                    rest = &rest[used..];
                }
            } else if c == '式' && !sep.is_empty() {
                let s = rest.trim_start();
                let Some(open) = s.chars().next().filter(|c| "（(".contains(*c)) else { continue };
                if let Some(((a, b, _), used)) = figure_number(&s[open.len_utf8()..]).filter(|f| !f.0.0.is_empty()) {
                    out += &format!("{open}{a}{sep}{b}");
                    rest = &s[open.len_utf8() + used..];
                }
            }
        }
        n.text = Some(out);
    });
}

// ======== 封面 ========

const FIELDS: [(&str, &[&str]); 9] = [
    ("题目", &["题目", "论文题目", "毕业论文题目", "毕业设计题目", "设计题目", "论文名称", "中文题目", "论文中文题目", "课题名称", "题名", "毕业设计（论文）题目"]),
    ("英文题目", &["英文题目", "论文英文题目", "外文题目"]),
    ("姓名", &["学生姓名", "姓名", "作者", "作者姓名", "学生"]),
    ("学号", &["学号", "学生学号"]),
    ("学院", &["学院", "院系", "所在学院", "学院名称", "院（系）", "院(系)", "院（系）名称", "院(系)名称", "院系名称", "学院（系）", "系别", "培养单位"]),
    ("专业", &["专业", "专业名称", "所学专业", "专业班级"]),
    ("班级", &["班级"]),
    ("指导教师", &["指导教师", "指导老师", "导师", "指导教师姓名", "导师姓名"]),
    ("年级", &["年级", "届别"]),
];
fn field(t: &str) -> Option<&'static str> {
    let t: String = t.chars().filter(|c| !c.is_whitespace() && !"：:".contains(*c)).collect();
    FIELDS.iter().find(|f| f.1.contains(&t.as_str())).map(|f| f.0)
}
fn placeholder(t: &str) -> bool {
    let t = t.trim();
    t.is_empty() || ["教授", "副教授", "讲师", "姓名", "职称"].contains(&t) || t.chars().all(|c| "×xX＿_－-—….。*＊□ 　/（）()某年月日".contains(c)) || t.contains("××") || t.contains("请填") || t.contains("此处") || t.contains(MISSING)
}
/// “姓名：张三”拆成标签和值
fn pair(t: &str) -> Option<(&'static str, usize)> {
    let (at, c) = t.char_indices().find(|(_, c)| "：:".contains(*c))?;
    Some((field(&t[..at])?, at + c.len_utf8()))
}

/// 从自己的封面里读出姓名、学号等。
fn read_fields(blocks: &[Node]) -> HashMap<&'static str, String> {
    let mut out = HashMap::new();
    let mut put = |k: &'static str, v: &str| {
        let v = v.trim().trim_matches(['_', '＿']).trim();
        if !placeholder(v) && v.chars().count() < 80 {
            out.entry(k).or_insert(v.to_string());
        }
    };
    for b in blocks {
        b.walk(&mut |n| match n.kind.as_str() {
            "row" => {
                for w in n.content.windows(2) {
                    if let Some(k) = field(&w[0].plain()) {
                        put(k, &w[1].plain());
                    }
                }
            }
            "para" => {
                if let Some((k, at)) = pair(&n.plain()) {
                    put(k, &n.plain()[at..]);
                }
            }
            _ => {}
        });
    }
    out
}

/// 填模板封面，返回填好的和没填上的项目。
fn fill(blocks: &mut Vec<Node>, values: &HashMap<&'static str, String>) -> (Vec<&'static str>, Vec<&'static str>) {
    let (mut ok, mut left) = (vec![], vec![]);
    let mut note = |k: &'static str, hit: bool| {
        let v = if hit { &mut ok } else { &mut left };
        if !v.contains(&k) {
            v.push(k);
        }
    };
    let ink = |marks: Vec<Mark>| -> Vec<Mark> { marks.into_iter().filter(|m| m.kind != "color" && m.kind != "hl").collect() };
    for b in blocks.iter_mut() {
        b.walk_mut(&mut |n| match n.kind.as_str() {
            "row" => {
                for i in 1..n.content.len() {
                    let Some(k) = field(&n.content[i - 1].plain()) else { continue };
                    let Some(v) = values.get(k) else {
                        note(k, false);
                        continue;
                    };
                    if let Some(p) = n.content[i].content.iter_mut().find(|p| p.kind == "para") {
                        p.content = vec![Node::text(v.clone(), ink(dominant(p)))];
                        let p = p.clone();
                        n.content[i].content = vec![p];
                        note(k, true);
                    }
                }
            }
            "para" => {
                let t = n.plain();
                if let Some((k, at)) = pair(&t).filter(|(_, at)| t[*at..].trim().chars().count() < 30 && pair(&t[*at..]).is_none()) {
                    let Some(v) = values.get(k) else {
                        note(k, false);
                        return;
                    };
                    // 标签留着，后面的占位符换成内容，沿用它的下划线
                    let (mut keep, mut used, mut style) = (vec![], 0, None);
                    for c in &n.content {
                        let s = c.plain();
                        if used < at && c.kind == "text" {
                            let cut = (at - used).min(s.len());
                            keep.push(Node::text(&s[..cut], c.marks.clone()));
                            if cut < s.len() {
                                style.get_or_insert(c.marks.clone());
                            }
                        } else if c.kind == "text" && style.as_ref().is_none_or(|_| c.marks.iter().any(|m| m.kind == "u")) {
                            style = Some(c.marks.clone());
                        }
                        used += s.len();
                    }
                    let marks = style.or(keep.last().map(|k| k.marks.clone())).unwrap_or_default();
                    keep.push(Node::text(v.clone(), ink(marks)));
                    n.content = keep;
                    note(k, true);
                } else if field(&t) == Some("题目") && !t.contains(['：', ':']) && t.chars().filter(|c| !c.is_whitespace()).count() > 2 {
                    if let Some(v) = values.get("题目") {
                        n.content = vec![Node::text(v.clone(), ink(dominant(n)))];
                        note("题目", true);
                    }
                }
            }
            _ => {}
        });
    }
    // 题目用 ABCDEFG、×××× 占位的封面
    if !ok.contains(&"题目") && let Some(v) = values.get("题目") {
        let fake = |n: &Node| {
            let t: String = n.plain().chars().filter(|c| !c.is_whitespace()).collect();
            n.kind == "para" && t.len() > 4 && n.para().align.as_deref() == Some("center") && (t.chars().all(|c| c.is_ascii_uppercase()) || t.chars().all(|c| "×Xx＊*".contains(c)))
        };
        let mut hit = false;
        for n in blocks.iter_mut().skip_while(|n| !fake(n)).take_while(|n| fake(n)) {
            n.content = if hit { vec![] } else { vec![Node::text(v.clone(), ink(dominant(n)))] };
            hit = true;
        }
        if hit { ok.push("题目") } else { left.push("题目") }
    }
    // “题目”两个字在表格里会先被当成标签看到，填上了就不算缺
    left.retain(|k| !ok.contains(k));
    (ok, left)
}

/// 自己论文的题目：Title 样式，或摘要前最大的那行字。
fn title(s: &Scan, front: &[usize]) -> Option<String> {
    let bad = ["毕业设计", "毕业论文", "学位论文", "大学", "学院", "声明", "承诺", "课程论文"];
    let name = |i: &usize| s.blocks[*i].str("style").and_then(|x| s.a.style(x)).map(|x| x.name.to_lowercase());
    let ok = |i: &&usize| {
        let n = &s.blocks[**i];
        let t = n.plain();
        n.kind == "para" && (4..80).contains(&t.trim().chars().count()) && pair(&t).is_none() && !bad.iter().any(|b| t.contains(b)) && s.anchor(**i).is_none()
    };
    let hit = front.iter().filter(ok).find(|i| name(i).as_deref() == Some("title")).or_else(|| {
        let size = |i: &usize| s.run(&s.blocks[*i]).size.unwrap_or(0.0);
        let top = front.iter().filter(ok).filter(|i| s.bold(&s.blocks[**i])).map(size).fold(0.0, f64::max);
        front.iter().filter(ok).find(|i| top > 0.0 && size(i) == top)
    })?;
    Some(s.blocks[*hit].plain().split_whitespace().collect::<Vec<_>>().join(" "))
}

// ======== 总装 ========

/// 模板里保留下来的段落去掉批注和文本框说明。
fn scrub(n: &mut Node, imp: &mut Import, boxes: bool) {
    let noise = |c: &Node| c.kind == "raw" && (c.str("label") == Some("批注") || boxes && c.str("label") == Some("文本框"));
    let mut hit = false;
    n.walk_mut(&mut |n| {
        let len = n.content.len();
        n.content.retain(|c| !noise(c));
        hit |= n.content.len() != len;
        for k in ["pre", "post"] {
            if let Some(v) = n.attrs.get(k).cloned() {
                if let Some(new) = imp.without_comments(&v) {
                    n.attrs.insert(k.into(), new);
                    hit = true;
                }
            }
        }
    });
}

pub fn apply(src: &Word, bytes: &[u8]) -> Res<(Vec<u8>, Report)> {
    let mut tpl = Word::open(bytes).map_err(|e| format!("模板打不开：{e}"))?;
    // .dotx 模板和普通文档只差一个类型声明
    if let Some(t) = tpl.base.text("[Content_Types].xml") {
        tpl.base.set("[Content_Types].xml", t.replace("wordprocessingml.template.main+xml", "wordprocessingml.document.main+xml"));
    }
    let ta = tpl.attrs()?;
    // 整篇包在内容控件里的，拆开才认得出章节
    let open = |blocks: &[Node], a: &DocAttrs| -> Vec<Node> {
        blocks.iter().flat_map(|n| {
            let inner = n.kind == "group" && (0..n.content.len()).any(|i| {
                let s = Scan { labels: vec![String::new(); n.content.len()], size: 12.0, styled: true, a: a.clone(), blocks: &n.content };
                s.level(i).is_some() || s.anchor(i).is_some()
            });
            if inner { n.content.clone() } else { vec![n.clone()] }
        }).collect()
    };
    let tb = open(&tpl.doc.content, &ta);
    let sa = src.attrs()?;
    let sb: Vec<Node> = src.doc.content.iter().flat_map(|n| if n.kind == "group" { n.content.clone() } else { vec![n.clone()] }).collect();

    let ts = Scan::new(ta.clone(), &tb);
    let mut tr = ts.regions(true);
    let mut report = Report::default();
    if !tr.iter().any(|r| r.kind == Kind::Body) {
        if !ts.a.styles.iter().any(|s| s.name.to_lowercase().starts_with("heading") && !s.added) && tr.len() < 2 {
            return Err("没在这份模板里找到“摘要”“第一章”“参考文献”这类示例内容，学不到格式。请换一份带示例正文的模板".into());
        }
        // 只有封面和样式的模板：正文接在最后
        let n = tb.len();
        let at = tr.iter().position(|r| !matches!(r.kind, Kind::Front | Kind::AbsCn | Kind::AbsEn | Kind::Toc)).unwrap_or(tr.len());
        let i = tr.get(at).map_or(n, |r| r.start);
        tr.insert(at, Region { kind: Kind::Body, head: false, start: i, end: i });
        report.todo.push("模板里没有示例章节，标题和正文用的是模板里的同名样式，请留意是否符合学校要求".into());
    }
    if !tr.iter().any(|r| matches!(r.kind, Kind::AbsCn | Kind::AbsEn | Kind::Toc | Kind::Refs)) {
        report.todo.push("这份文件里没有摘要、目录、参考文献的示例，更像是文字版的“撰写规范”。如果学校另有模板文件，请用模板文件".into());
    }
    let looks = learn(&ts, &tr);
    let ss = Scan::new(sa, &sb);
    let sr = ss.regions(false);

    // 唯一的一级标题其实是论文题目，下面的二级标题才是章
    let body_heads: Vec<(usize, u8)> = sr.iter().filter(|r| r.kind == Kind::Body).flat_map(|r| r.content()).filter(|i| ss.anchor(*i).is_none()).filter_map(|i| Some((i, ss.level(i)?))).collect();
    let min = body_heads.iter().map(|h| h.1).min().unwrap_or(1);
    let ones: Vec<usize> = body_heads.iter().filter(|h| h.1 == min).map(|h| h.0).collect();
    let titled = ones.len() == 1 && !ss.numbered(ones[0]) && body_heads.first().map(|h| h.0) == ones.first().copied() && body_heads.iter().filter(|h| h.1 == min + 1).count() > 1;
    let shift = min - 1 + titled as u8;
    let front: Vec<usize> = sr.iter().filter(|r| r.kind == Kind::Front).flat_map(|r| r.content()).chain(titled.then(|| ones[0])).collect();
    let mut values = read_fields(&front.iter().map(|i| sb[*i].clone()).collect::<Vec<_>>());
    if let Some(t) = title(&ss, &front) {
        values.entry("题目").or_insert(t);
    }

    let first = tr.iter().find(|r| r.kind == Kind::Body);
    let format = |fig: bool| -> (String, String) {
        let caps = first.into_iter().flat_map(|r| r.content()).filter(|i| matches!(ts.role(*i), Role::FigCap | Role::TabCap)).filter_map(|i| caption(&tb[i].plain()));
        let all: Vec<Cap> = caps.collect();
        let c = all.iter().find(|c| c.fig == fig).or(all.first());
        c.map_or((".".into(), " ".into()), |c| (c.sep.clone(), c.gap.clone()))
    };
    let pg = &ta.page;
    let mut m = Maker {
        cap_format: [format(true), format(false)],
        width: pg.w - pg.left - pg.right - pg.gutter,
        src: ss,
        looks,
        imp: Import::new(src, &mut tpl),
        figures: HashMap::new(),
        counts: [0; 9],
        captions: [0; 2],
        bullets: None,
        stats: [0; 6],
        same_number: true,
    };

    let mut out: Vec<Node> = vec![];
    let mut used = vec![false; sr.len()];
    let mut dropped: Vec<String> = vec![];
    let mut missing: Vec<&str> = vec![];
    for (ri, r) in tr.iter().enumerate() {
        let part = &tb[r.start..r.end];
        let mine: Vec<usize> = (0..sr.len()).filter(|i| sr[*i].kind == r.kind && !used[*i]).collect();
        let head = r.head.then(|| {
            let mut h = tb[r.start].clone();
            scrub(&mut h, &mut m.imp, true);
            h
        });
        // 区域末尾的分页、分节
        let mut tail: Vec<Node> = part.iter().rev().take_while(|b| is_blank(b) || b.kind == "sect").filter(|b| b.kind == "sect" || has(b, &is_break)).cloned().collect();
        tail.reverse();
        let solid = part.iter().rposition(|b| !is_blank(b) && b.kind != "sect");
        let inner_break = solid.is_some_and(|i| part[i].content.last().is_some_and(is_break));
        let local: Vec<usize> = r.content().filter(|i| ts.role(*i) == Role::Body && !is_blank(&tb[*i]) && keywords(&tb[*i].plain()).is_none()).collect();
        let prose = choose(&ts, &local, true).map(|l| ["num", "lvl", "pbb"].iter().fold(l, |b, k| b.set(k, Value::Null)));
        match r.kind {
            Kind::Front => {
                let mut b = part.to_vec();
                b.iter_mut().for_each(|n| scrub(n, &mut m.imp, false));
                let (ok, left) = fill(&mut b, &values);
                if !ok.is_empty() {
                    report.done.push(format!("封面填好了{}", ok.join("、")));
                }
                if !left.is_empty() {
                    report.todo.push(format!("封面还要自己填：{}", left.join("、")));
                }
                if b.iter().any(|n| has(n, &|c| c.kind == "raw" && c.str("label") == Some("文本框"))) {
                    report.todo.push("封面上有文本框，里面的字在 Word 或 WPS 里改".into());
                }
                out.extend(b);
                continue; // 分页、分节已经在里面了
            }
            Kind::AbsCn | Kind::AbsEn => {
                let cn = r.kind == Kind::AbsCn;
                let look = prose.unwrap_or_else(|| m.looks.body.clone());
                let range = mine.first().map(|i| {
                    used[*i] = true;
                    let s = &sr[*i];
                    (s.content(), s.head)
                });
                let (mut paras, mut words) = (vec![], None);
                if let Some((range, own_head)) = range {
                    for i in range {
                        if let Some((_, w)) = keywords(&sb[i].plain()) {
                            words = Some(w);
                            continue;
                        }
                        let mut c = m.convert(i..i + 1, &look, shift, false);
                        if !own_head && paras.is_empty() {
                            // 去掉写在正文前面的“摘要：”
                            if let Some(p) = c.first_mut() {
                                let t = p.plain();
                                if let Some(at) = t.find(['：', ':', '】', ']']) {
                                    let end = t[at..].trim_start_matches(['：', ':', '】', ']', ' ', '　']).len();
                                    Maker::drop_front(&mut p.content, t.len() - end);
                                }
                            }
                        }
                        paras.append(&mut c);
                    }
                }
                if paras.is_empty() {
                    missing.push(if cn { "中文摘要" } else { "英文摘要" });
                    paras.push(look.say(MISSING));
                }
                let blank = |n: &Node| {
                    let mut b = n.clone();
                    b.attrs.remove("k");
                    b
                };
                let at = r.content().find(|i| keywords(&tb[*i].plain()).is_some());
                let gap = |to: usize| tb[r.start..to].iter().rev().take_while(|b| is_blank(b) && !has(b, &is_break)).map(blank).collect::<Vec<_>>();
                match head {
                    Some(h) => {
                        out.push(h);
                        let f = local.first().copied().unwrap_or(r.end);
                        out.extend(gap(f));
                    }
                    None => {
                        // 标签和内容在同一段：标签照抄模板
                        let n = &tb[r.start];
                        let t = n.plain();
                        let end = t.find(['：', ':', '】', ']']).map_or(0, |i| t.len() - t[i..].trim_start_matches(['：', ':', '】', ']', ' ', '　']).len());
                        let (label, value) = split_at(n, end);
                        if let Some(p) = paras.first_mut() {
                            p.attrs = look.attrs.clone();
                            p.attrs.extend(n.attrs.iter().filter(|(k, _)| !["k", "pre", "post"].contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())));
                            let v = plain_marks(&dominant(&value));
                            p.content.iter_mut().filter(|c| c.kind == "text").for_each(|c| c.marks = v.clone());
                            p.content.splice(0..0, label.content);
                        }
                    }
                }
                out.append(&mut paras);
                if let Some(k) = at {
                    out.extend(gap(k));
                    let n = &tb[k];
                    let (end, sample) = keywords(&n.plain()).unwrap_or_default();
                    let (label, value) = split_at(n, end);
                    let sep = ["；", "; ", ";", "，", ", ", ",", "　", "  "].iter().find(|s| sample.contains(**s)).copied().unwrap_or(if cn { "；" } else { "; " });
                    let text = match &words {
                        Some(w) if !w.is_empty() => {
                            let cut: &[char] = if w.contains(['；', ';']) { &['；', ';'] } else if w.contains(['，', ',', '、']) { &['，', ',', '、'] } else { &['　', '\t'] };
                            w.split(cut).map(str::trim).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(sep)
                        }
                        _ => {
                            missing.push(if cn { "关键词" } else { "英文关键词" });
                            MISSING.into()
                        }
                    };
                    let mut p = Node { content: label.content, ..n.clone() };
                    p.content.push(Node::text(text, plain_marks(&dominant(&value))));
                    for k in ["k", "pre", "post"] {
                        p.attrs.remove(k);
                    }
                    p.content.retain(|c| c.kind == "text" || is_break(c));
                    out.push(p);
                } else if let Some(w) = words {
                    out.push(look.say(&format!("{}{w}", if cn { "关键词：" } else { "Keywords: " })));
                }
            }
            Kind::Toc => {
                out.extend(head);
                for n in &tb[r.content()] {
                    if n.kind == "toc" {
                        let mut t = n.clone();
                        t.attrs.remove("k");
                        t.attrs.insert("changed".into(), json!(true));
                        out.push(t);
                    }
                }
                mine.iter().for_each(|i| used[*i] = true);
            }
            Kind::Body => {
                // 模板没留摘要的位置：放在正文前面，不丢内容
                for i in 0..sr.len() {
                    let abs = matches!(sr[i].kind, Kind::AbsCn | Kind::AbsEn);
                    if !abs || used[i] || tr.iter().any(|t| t.kind == sr[i].kind) {
                        continue;
                    }
                    used[i] = true;
                    let cn = sr[i].kind == Kind::AbsCn;
                    let look = m.looks.body.clone();
                    // 有另一种语言的摘要就跟它的标题写法一致，免得一个进目录一个不进
                    let twin = tr.iter().find(|t| t.head && matches!(t.kind, Kind::AbsCn | Kind::AbsEn));
                    let title = if cn { "摘　要" } else { "Abstract" };
                    let mut h = match twin {
                        Some(t) => {
                            let mut h = tb[t.start].clone();
                            let marks = dominant(&h);
                            h.content = vec![Node::text(title, marks)];
                            h
                        }
                        None => m.looks.back.clone().set("num", json!(0)).say(title),
                    };
                    h.attrs.insert("pbb".into(), json!(true));
                    h.attrs.insert("ol".into(), json!(9));
                    let c = m.convert(sr[i].content(), &look, shift, false);
                    let at = out.iter().position(|n| n.kind == "toc").map(|t| (0..t).rev().take_while(|i| is_blank(&out[*i]) || norm(&out[*i].plain()) == "目录").last().unwrap_or(t)).unwrap_or(out.len());
                    out.splice(at..at, std::iter::once(h).chain(c));
                    report.todo.push(format!("模板里没有{}的示例，放在了目录前面，请核对学校要求", if cn { "中文摘要" } else { "英文摘要" }));
                }
                let start = out.len();
                for i in &mine {
                    used[*i] = true;
                    let range = sr[*i].content();
                    let range = if titled { ones[0] + 1..range.end } else { range };
                    let body = m.looks.body.clone();
                    let c = m.convert(range, &body, shift, true);
                    out.extend(c);
                }
                if out.len() == start {
                    missing.push("正文");
                    out.push(m.looks.body.say(MISSING));
                }
                // 模板可能一章一节，只留第一节：页码从这里重新开始，页眉也在这里定义
                if let Some(s) = part.iter().find(|b| b.kind == "sect") {
                    let last = part.iter().rposition(|b| b.kind == "sect");
                    let ends = last == part.iter().rposition(|b| !is_blank(b));
                    tail = vec![s.clone()];
                    if !ends && inner_break {
                        tail.clear();
                        tail.push(s.clone());
                    }
                }
            }
            Kind::Refs => {
                let look = pick_refs(&ts, r).unwrap_or_else(|| prose.unwrap_or_else(|| m.looks.body.clone()));
                out.extend(head);
                let mut n = 0;
                for i in mine.iter().flat_map(|i| {
                    used[*i] = true;
                    sr[*i].content()
                }) {
                    let b = &sb[i];
                    if is_blank(b) || b.kind != "para" {
                        continue;
                    }
                    let mut items = m.inlines(&b.content, &look.marks, false);
                    Maker::trim(&mut items);
                    let t: String = items.iter().map(Node::plain).collect();
                    let cut = ref_label(&t);
                    Maker::drop_front(&mut items, cut);
                    n += 1;
                    if !look.auto {
                        let c = ref_label(&look.text);
                        let l = &look.text[..c];
                        let gap = &l[l.trim_end().len()..];
                        items.insert(0, Node::text(format!("[{n}]{}", if c == 0 { " " } else { gap }), look.marks.clone()));
                    }
                    out.push(look.para(items));
                }
                if n == 0 {
                    missing.push("参考文献");
                    out.push(look.set("num", json!(0)).say(MISSING));
                } else {
                    report.done.push(format!("参考文献 {n} 条，改成了模板的编号和缩进"));
                }
            }
            Kind::Ack | Kind::Appendix | Kind::Works | Kind::Other => {
                let own = &tb[r.start].plain();
                // 模板里的同类区域一次性放完自己的所有附录
                if mine.is_empty() || tr[..ri].iter().any(|p| p.kind == r.kind) {
                    if r.kind == Kind::Ack {
                        missing.push("致谢");
                        out.extend(head);
                        out.push(prose.unwrap_or_else(|| m.looks.body.clone()).say(MISSING));
                    } else {
                        dropped.push(own.split_whitespace().collect());
                        // 分节不能丢，否则后面几页的页眉页脚会错
                        out.extend(tail.into_iter().filter(|t| t.kind == "sect"));
                        continue;
                    }
                } else {
                    let look = prose.unwrap_or_else(|| m.looks.body.clone());
                    let mut head = head;
                    for i in mine {
                        used[i] = true;
                        match (r.kind, head.take()) {
                            (Kind::Ack, Some(h)) => out.push(h),
                            (_, h) => {
                                let l = Look::of(&ts, r.start);
                                let t = sb[sr[i].start].plain();
                                let mut n = l.say(t.trim());
                                if h.is_none() {
                                    n.attrs.insert("pbb".into(), json!(true));
                                }
                                out.push(n);
                            }
                        }
                        let c = m.convert(sr[i].content(), &look, shift, false);
                        out.extend(c);
                    }
                }
            }
        }
        if inner_break && !tail.iter().any(|t| has(t, &is_break)) && !out.last().is_some_and(|n| n.content.last().is_some_and(is_break)) && r.kind != Kind::Body {
            if let Some(l) = out.last_mut().filter(|l| l.kind == "para") {
                l.content.push(Node::new("br", json!({"page": true}), vec![]));
            }
        }
        out.extend(tail);
        // 模板没有、自己有的部分（多出来的附录、成果等）放在参考文献后面
        if r.kind == Kind::Refs || ri + 1 == tr.len() {
            for i in 0..sr.len() {
                let later = tr[ri + 1..].iter().any(|t| t.kind == sr[i].kind);
                if used[i] || later || !matches!(sr[i].kind, Kind::Refs | Kind::Ack | Kind::Appendix | Kind::Works | Kind::Other) {
                    continue;
                }
                used[i] = true;
                let t = sb[sr[i].start].plain();
                let mut h = m.looks.back.say(t.trim());
                h.attrs.insert("pbb".into(), json!(true));
                out.push(h);
                let body = m.looks.body.clone();
                let c = m.convert(sr[i].content(), &body, shift, false);
                out.extend(c);
                report.done.push(format!("“{}”模板里没有示例，用了同类标题的格式", t.trim()));
            }
        }
    }
    let figures = std::mem::take(&mut m.figures);
    let sep = m.cap_format[0].0.clone();
    out.iter_mut().filter(|n| !n.attrs.contains_key("k")).for_each(|n| renumber(n, &figures, &sep));
    if !out.last().is_some_and(|n| n.kind == "para") {
        out.push(m.looks.body.para(vec![]));
    }
    for (i, r) in sr.iter().enumerate().filter(|(i, _)| !used[*i]) {
        if matches!(r.kind, Kind::AbsCn | Kind::AbsEn) {
            let t: String = sb[sr[i].start].plain().chars().take(12).collect();
            report.todo.push(format!("模板里没有放“{t}”的地方，这部分没有搬过去"));
        }
    }
    let [heads, paras, figs, tabs, eqs, _] = m.stats;
    let mut what = vec![format!("标题 {heads} 个"), format!("正文 {paras} 段")];
    for (n, k) in [(figs, "图题"), (tabs, "表题"), (eqs, "公式")] {
        if n > 0 {
            what.push(format!("{k} {n} 个"));
        }
    }
    report.done.insert(0, format!("换成模板格式：{}", what.join("、")));
    if !m.same_number {
        report.todo.push("有重复的图号或表号，请检查正文里“图 x”“表 x”的引用".into());
    }
    let (lists, lost) = m.imp.finish();
    report.todo.extend(lost);

    let mut a = ta;
    a.nums.extend(lists);
    if out.iter().any(|n| n.kind == "toc") {
        let items: Vec<Option<Value>> = out.iter().map(|n| (n.kind == "toc").then(|| json!(toc_items(&a, &out, &spec(n), &[])))).collect();
        for (n, i) in out.iter_mut().zip(items) {
            if let Some(i) = i {
                n.attrs.insert("items".into(), i);
            }
        }
        report.done.push("目录按你的标题重新生成".into());
    }
    if !missing.is_empty() {
        report.todo.push(format!("你的文档里没找到{}，位置已留好，标着{MISSING}", missing.join("、")));
    }
    if !dropped.is_empty() {
        report.todo.push(format!("模板里的“{}”你的文档里没有，已去掉", dropped.join("”“")));
    }
    let heads: Vec<String> = out.iter().filter(|n| n.kind == "sect").filter_map(|n| serde_json::from_value::<Section>(n.attrs.get("sec")?.clone()).ok()).chain([a.page.sec.clone()]).flat_map(|s| s.hd).collect();
    if heads.iter().any(|h| h.contains("××") || h.contains("XX") || h.contains("题目") || manual(h).is_some_and(|m| matches!(m.0, Manual::Chapter { .. }))) {
        report.todo.push("页眉里有模板自带的题目或章名，请改成自己的".into());
    }
    out.iter_mut().for_each(normalize);
    tpl.doc.attrs = map(json!(a));
    tpl.doc.content = out;
    normalize(&mut tpl.doc);
    let mut pkg = Package::open(&tpl.to_docx()?)?;
    if let Some(x) = pkg.text("word/document.xml") {
        pkg.set("word/document.xml", super::write::pair_marks(&x));
    }
    Ok((pkg.write()?, report))
}

/// 按纯文字的字节位置把一段分成前后两半。
fn split_at(n: &Node, end: usize) -> (Node, Node) {
    let (mut a, mut b) = (n.clone(), n.clone());
    (a.content, b.content) = (vec![], vec![]);
    let mut used = 0;
    for c in &n.content {
        let t = c.plain();
        if c.kind == "text" && used < end && used + t.len() > end {
            a.content.push(Node::text(&t[..end - used], c.marks.clone()));
            b.content.push(Node::text(&t[end - used..], c.marks.clone()));
        } else if used < end {
            a.content.push(c.clone());
        } else {
            b.content.push(c.clone());
        }
        used += t.len();
    }
    (a, b)
}

/// 参考文献条目开头 “[1] ”“1. ” 占的字节
fn ref_label(t: &str) -> usize {
    let close = |s: &str, open: [char; 2], end: [char; 2]| -> Option<usize> {
        let r = s.strip_prefix(open)?.trim_start();
        let r = r.trim_start_matches(|c: char| c.is_ascii_digit()).trim_start().strip_prefix(end)?;
        (s.len() - r.len() > 2).then(|| s.len() - r.len())
    };
    let n = close(t, ['[', '［'], [']', '］']).or_else(|| {
        let d = t.len() - t.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        (1..=3).contains(&d).then(|| t[d..].strip_prefix(['.', '、', '．']).map(|r| t.len() - r.len()))?
    });
    n.map_or(0, |n| n + t[n..].len() - t[n..].trim_start().len())
}

fn pick_refs(s: &Scan, r: &Region) -> Option<Look> {
    let all: Vec<usize> = r.content().filter(|i| s.blocks[*i].kind == "para" && !is_blank(&s.blocks[*i])).collect();
    let listed: Vec<usize> = all.iter().copied().filter(|i| !s.labels[*i].is_empty() || ref_label(&s.blocks[*i].plain()) > 0).collect();
    choose(s, if listed.is_empty() { &all } else { &listed }, false)
}
