//! 自动编号的文字和目录条目。规则与前端 word-schema.js 的 labelText 一致。
use std::collections::HashMap;

use serde_json::{Value, json};

use super::model::*;

const CN: [char; 10] = ['〇', '一', '二', '三', '四', '五', '六', '七', '八', '九'];

pub fn chinese(n: i64) -> String {
    let d = |i: i64| CN[(i % 10) as usize];
    match n {
        0..=9 => d(n).into(),
        10..=99 => {
            let tens = if n < 20 { String::new() } else { d(n / 10).to_string() };
            let ones = if n % 10 == 0 { String::new() } else { d(n % 10).to_string() };
            format!("{tens}十{ones}")
        }
        _ => n.to_string().chars().map(|c| CN[c as usize - '0' as usize]).collect(),
    }
}

fn roman(mut n: i64) -> String {
    const T: [(i64, &str); 13] = [
        (1000, "M"), (900, "CM"), (500, "D"), (400, "CD"), (100, "C"), (90, "XC"), (50, "L"), (40, "XL"),
        (10, "X"), (9, "IX"), (5, "V"), (4, "IV"), (1, "I"),
    ];
    let mut s = String::new();
    for (v, t) in T {
        while n >= v && s.len() < 60 {
            s += t;
            n -= v;
        }
    }
    s
}

pub fn number(n: i64, fmt: &str) -> String {
    let n = n.max(0);
    let letter = || {
        let i = n.max(1) - 1;
        ((b'A' + (i % 26) as u8) as char).to_string().repeat(1 + (i as usize / 26).min(9))
    };
    match fmt {
        "none" => String::new(),
        "upperLetter" => letter(),
        "lowerLetter" => letter().to_lowercase(),
        "upperRoman" => roman(n),
        "lowerRoman" => roman(n).to_lowercase(),
        "chineseCounting" | "chineseCountingThousand" | "japaneseCounting" | "ideographDigital" | "taiwaneseCountingThousand" => chinese(n),
        "decimalEnclosedCircle" | "decimalEnclosedCircleChinese" if (1..=20).contains(&n) => {
            char::from_u32(0x245f + n as u32).unwrap_or(' ').to_string()
        }
        "decimalZero" => format!("{n:02}"),
        _ => n.to_string(),
    }
}

/// 顶层每个段落的自动编号文字，没有编号的是空串。项目符号记作 "•"。
pub fn labels(a: &DocAttrs, blocks: &[Node]) -> Vec<String> {
    let nums: HashMap<i64, &Num> = a.nums.iter().map(|n| (n.id, n)).collect();
    let mut counts: HashMap<&str, Vec<i64>> = HashMap::new();
    let mut styles: HashMap<Option<String>, Para> = HashMap::new();
    let mut one = |n: &Node| -> String {
        let p = n.para();
        let st = styles.entry(p.style.clone()).or_insert_with(|| a.effective(p.style.as_deref()).0);
        let lvl = p.lvl.or(st.lvl).unwrap_or(0).clamp(0, 8) as usize;
        let Some(num) = p.num.or(st.num).and_then(|i| nums.get(&i)) else { return String::new() };
        let Some(l) = num.levels.get(lvl) else { return String::new() };
        let c = counts.entry(&num.group).or_default();
        while c.len() <= lvl {
            let s = num.levels.get(c.len()).map_or(1, |l| l.start);
            c.push(if c.len() == lvl { s - 1 } else { s });
        }
        c[lvl] += 1;
        c.truncate(lvl + 1);
        if l.fmt == "bullet" {
            return "•".into();
        }
        let mut out = String::new();
        let mut it = l.text.chars().peekable();
        while let Some(ch) = it.next() {
            match it.peek().and_then(|d| d.to_digit(10)).filter(|_| ch == '%') {
                Some(d) => {
                    it.next();
                    let i = (d as usize).saturating_sub(1);
                    if let Some(u) = num.levels.get(i) {
                        let f = if l.lgl && u.fmt != "decimalZero" { "decimal" } else { &u.fmt };
                        out += &number(c.get(i).copied().unwrap_or(u.start), f);
                    }
                }
                None => out.push(ch),
            }
        }
        out
    };
    blocks
        .iter()
        .map(|n| match n.kind.as_str() {
            "para" => one(n),
            _ => {
                // 表格、控件里的编号也占号
                n.walk(&mut |c| {
                    if c.kind == "para" {
                        one(c);
                    }
                });
                String::new()
            }
        })
        .collect()
}

/// 目录域代码的含义：哪些样式、哪些大纲级别进目录。
pub struct TocSpec {
    heading: std::ops::RangeInclusive<i64>,
    outline: std::ops::RangeInclusive<i64>,
    styles: Vec<(String, i64)>,
}

const NONE: std::ops::RangeInclusive<i64> = 1..=0;

impl TocSpec {
    pub fn new(code: &str) -> Self {
        let mut s = TocSpec { heading: NONE, outline: NONE, styles: vec![] };
        let arg = |k: &str| -> Option<String> {
            let rest = &code[code.find(k)? + k.len()..];
            let rest = rest.trim_start();
            if let Some(r) = rest.strip_prefix(['"', '“']) {
                return r.split(['"', '”']).next().map(str::to_string);
            }
            Some(String::new())
        };
        let range = |t: &str| -> std::ops::RangeInclusive<i64> {
            match t.split_once('-').and_then(|(a, b)| Some((a.trim().parse().ok()?, b.trim().parse().ok()?))) {
                Some((a, b)) => a..=b,
                None => 1..=9,
            }
        };
        if let Some(t) = arg("\\o") {
            s.heading = range(&t);
        }
        if let Some(t) = arg("\\t") {
            let p: Vec<&str> = t.split([',', ';', '，', '；']).map(str::trim).collect();
            s.styles = p.chunks(2).filter_map(|c| Some((c[0].to_lowercase(), c.get(1)?.parse().ok()?))).collect();
        }
        if code.contains("\\u") {
            s.outline = if s.heading.is_empty() { 1..=9 } else { s.heading.clone() };
        }
        if s.heading.is_empty() && s.outline.is_empty() && s.styles.is_empty() {
            s.heading = 1..=3;
        }
        s
    }

    /// 段落在目录里的级别，从 1 开始。
    pub fn level(&self, a: &DocAttrs, n: &Node) -> Option<i64> {
        if n.kind != "para" || n.plain().trim().is_empty() {
            return None;
        }
        let p = n.para();
        let name = p.style.as_deref().and_then(|s| a.style(s)).map(|s| s.name.to_lowercase()).unwrap_or_default();
        // 域代码里写的是本地化名字：“标题 1”就是 heading 1
        let local = name.replace("heading ", "标题 ");
        if let Some((_, l)) = self.styles.iter().find(|(s, _)| *s == name || *s == local) {
            return Some(*l);
        }
        if let Some(l) = name.strip_prefix("heading ").and_then(|l| l.parse().ok()).filter(|l| self.heading.contains(l)) {
            return Some(l);
        }
        let ol = p.ol.or_else(|| a.effective(p.style.as_deref()).0.ol)?;
        Some(ol + 1).filter(|l| *l < 10 && self.outline.contains(l))
    }
}

pub fn spec(n: &Node) -> TocSpec {
    TocSpec::new(n.str("code").unwrap_or(DEFAULT_TOC))
}
pub const DEFAULT_TOC: &str = "TOC \\o \"1-3\" \\h \\z \\u";

/// 目录条目：[级别, 文字, 页码]
pub fn toc_items(a: &DocAttrs, blocks: &[Node], spec: &TocSpec, pages: &[String]) -> Vec<Value> {
    let labels = labels(a, blocks);
    blocks
        .iter()
        .enumerate()
        .filter_map(|(i, n)| {
            let l = spec.level(a, n)?;
            let text = n.plain().replace(['\n', '\t'], " ");
            let label = if labels[i].is_empty() || labels[i] == "•" { String::new() } else { format!("{} ", labels[i].trim()) };
            Some(json!([l, format!("{label}{}", text.trim()), pages.get(i).map_or("", String::as_str)]))
        })
        .collect()
}
