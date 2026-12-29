//! 文档的编辑状态：光标、选区、修改命令、撤销。不涉及界面。
use std::rc::Rc;

use rust_wps::word::model::*;
use rust_wps::word::{Patch, Word};
use serde_json::{Map, Value, json};

use crate::layout::{Ut, Unit, content, paras, units};

/// 光标：段落在文档树里的路径，和段内第几个单位。
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug, Default)]
pub struct Pos {
    pub path: Vec<usize>,
    pub off: usize,
}
#[derive(Clone)]
struct Snap {
    blocks: Vec<Rc<Node>>,
    attrs: Rc<Map<String, Value>>,
    anchor: Pos,
    head: Pos,
}
pub struct Editor {
    pub blocks: Vec<Rc<Node>>,
    raw: Rc<Map<String, Value>>,
    pub attrs: Rc<DocAttrs>,
    pub anchor: Pos,
    pub head: Pos,
    /// 没有选区时点了加粗等，接下来输入的文字使用
    pub stored: Option<Vec<Mark>>,
    undo: Vec<Snap>,
    redo: Vec<Snap>,
    /// 连续输入合并成一步撤销：上一次修改的类别和结束位置
    last: Option<(&'static str, Pos)>,
    /// 每次修改加一
    pub rev: u64,
    /// 样式或页面设置变了，排版要全部重来
    pub restyled: bool,
    /// 引擎里那一份：内容、属性、版本
    synced: (Vec<Rc<Node>>, Rc<Map<String, Value>>, u64),
}

const EMPTY: &str = "para";

pub fn node<'a>(blocks: &'a [Rc<Node>], path: &[usize]) -> Option<&'a Node> {
    let (first, rest) = path.split_first()?;
    rest.iter().try_fold(&**blocks.get(*first)?, |n, i| n.content.get(*i))
}
fn text_attrs(n: &Node) -> Map<String, Value> {
    let mut a = n.attrs.clone();
    a.remove("pre");
    a.remove("pbb");
    a
}

impl Editor {
    pub fn new(w: &Word) -> Result<Editor, String> {
        let blocks: Vec<Rc<Node>> = w.blocks().iter().cloned().map(Rc::new).collect();
        let raw = Rc::new(w.raw_attrs().clone());
        let mut e = Editor {
            synced: (blocks.clone(), raw.clone(), w.version),
            attrs: Rc::new(w.attrs()?),
            blocks, raw, anchor: Pos::default(), head: Pos::default(), stored: None,
            undo: vec![], redo: vec![], last: None, rev: 1, restyled: true,
        };
        let at = e.leaves().into_iter().next().unwrap_or_default();
        e.set(Pos { path: at, off: 0 });
        Ok(e)
    }

    // ---- 与引擎同步 ----
    /// 把改过的那一段交给引擎，保存、AI、套模板之前都要做。
    pub fn flush(&mut self, w: &mut Word) -> Result<(), String> {
        let (old, raw, version) = &self.synced;
        let attrs = !Rc::ptr_eq(raw, &self.raw);
        let same = |a: &Rc<Node>, b: &Rc<Node>| Rc::ptr_eq(a, b);
        let from = old.iter().zip(&self.blocks).take_while(|(a, b)| same(a, b)).count();
        if from == old.len() && from == self.blocks.len() && !attrs {
            return Ok(());
        }
        let max = old.len().min(self.blocks.len()) - from;
        let end = old.iter().rev().zip(self.blocks.iter().rev()).take(max).take_while(|(a, b)| same(a, b)).count();
        // 数字的写法与引擎统一，之后才能认出哪些内容没变
        let to = self.blocks.len() - end;
        for b in &mut self.blocks[from..to] {
            let mut n = (**b).clone();
            normalize(&mut n);
            if n != **b { *b = Rc::new(n); }
        }
        let version = w.patch(Patch {
            version: *version,
            force: false,
            from,
            to: old.len() - end,
            nodes: self.blocks[from..self.blocks.len() - end].iter().map(|n| (**n).clone()).collect(),
            attrs: attrs.then(|| (*self.raw).clone()),
        })?;
        self.synced = (self.blocks.clone(), self.raw.clone(), version);
        Ok(())
    }
    /// 有没有还没交给引擎的修改
    pub fn pending(&self) -> bool {
        !Rc::ptr_eq(&self.synced.1, &self.raw) || self.synced.0.len() != self.blocks.len() || self.synced.0.iter().zip(&self.blocks).any(|(a, b)| !Rc::ptr_eq(a, b))
    }
    /// 载入引擎里被 AI 或目录改过的内容，算作一步修改。merge：并入上一步
    pub fn pull(&mut self, w: &Word, merge: bool) -> Result<bool, String> {
        if w.version == self.synced.2 {
            return Ok(false);
        }
        if !merge {
            self.checkpoint("");
        }
        // 没变的内容沿用原来的，不用重新排版
        let mut spare = self.blocks.iter();
        self.blocks = w.blocks().iter().map(|n| {
            let mut ahead = spare.clone();
            match ahead.by_ref().take(40).find(|o| ***o == *n) {
                Some(o) => { let o = o.clone(); spare = ahead; o }
                None => Rc::new(n.clone()),
            }
        }).collect();
        if *self.raw != *w.raw_attrs() {
            self.set_raw(w.raw_attrs().clone())?;
        }
        self.synced = (self.blocks.clone(), self.raw.clone(), w.version);
        self.rev += 1;
        self.fix();
        Ok(true)
    }
    fn set_raw(&mut self, raw: Map<String, Value>) -> Result<(), String> {
        self.attrs = Rc::new(doc_attrs(&Node { attrs: raw.clone(), ..Default::default() })?);
        self.raw = Rc::new(raw);
        self.restyled = true;
        Ok(())
    }

    // ---- 撤销 ----
    fn snap(&self) -> Snap {
        Snap { blocks: self.blocks.clone(), attrs: self.raw.clone(), anchor: self.anchor.clone(), head: self.head.clone() }
    }
    /// 每次修改之前调用。kind 相同且位置相连的修改合并成一步。
    fn checkpoint(&mut self, kind: &'static str) {
        let joined = !kind.is_empty() && self.last.as_ref().is_some_and(|l| l.0 == kind && l.1 == self.head) && self.anchor == self.head;
        if !joined {
            self.undo.push(self.snap());
            if self.undo.len() > 500 { self.undo.remove(0); }
        }
        self.redo.clear();
        self.last = None;
        self.rev += 1;
    }
    fn step(&mut self, back: bool) {
        let Some(s) = (if back { self.undo.pop() } else { self.redo.pop() }) else { return };
        let now = self.snap();
        if back { self.redo.push(now) } else { self.undo.push(now) }
        if !Rc::ptr_eq(&s.attrs, &self.raw) {
            // 以前就是合法的，不会失败
            let _ = self.set_raw((*s.attrs).clone());
        }
        (self.blocks, self.anchor, self.head, self.stored, self.last) = (s.blocks, s.anchor, s.head, None, None);
        self.rev += 1;
        self.fix();
    }
    pub fn undo(&mut self) { self.step(true) }
    pub fn redo(&mut self) { self.step(false) }
    pub fn can_undo(&self) -> bool { !self.undo.is_empty() }
    pub fn can_redo(&self) -> bool { !self.redo.is_empty() }

    // ---- 光标 ----
    pub fn set(&mut self, p: Pos) {
        (self.anchor, self.head) = (p.clone(), p);
        self.stored = None;
    }
    pub fn select(&mut self, p: Pos, extend: bool) {
        self.head = p;
        if !extend { self.anchor = self.head.clone(); }
        self.stored = None;
    }
    pub fn empty(&self) -> bool { self.anchor == self.head }
    pub fn range(&self) -> (Pos, Pos) {
        if self.anchor <= self.head { (self.anchor.clone(), self.head.clone()) } else { (self.head.clone(), self.anchor.clone()) }
    }
    /// 所有能放光标的段落
    pub fn leaves(&self) -> Vec<Vec<usize>> {
        fn go(n: &Node, path: &mut Vec<usize>, out: &mut Vec<Vec<usize>>) {
            match n.kind.as_str() {
                "para" => out.push(path.clone()),
                "group" | "table" | "row" | "cell" => for (i, c) in n.content.iter().enumerate() {
                    path.push(i);
                    go(c, path, out);
                    path.pop();
                },
                _ => {}
            }
        }
        let mut out = vec![];
        for (i, n) in self.blocks.iter().enumerate() { go(n, &mut vec![i], &mut out); }
        out
    }
    pub fn at(&self, p: &Pos) -> Option<&Node> {
        node(&self.blocks, &p.path).filter(|n| n.kind == "para")
    }
    pub fn len(&self, path: &[usize]) -> usize {
        node(&self.blocks, path).map_or(0, |n| units(n).len())
    }
    /// 内容变了以后，保证光标还在有效的位置
    fn fix(&mut self) {
        if self.leaves().is_empty() {
            self.blocks.push(Rc::new(Node::new(EMPTY, json!({}), vec![])));
        }
        let leaves = self.leaves();
        for p in [&mut self.anchor, &mut self.head] {
            let i = leaves.partition_point(|l| *l < p.path).min(leaves.len() - 1);
            if leaves[i] != p.path { *p = Pos { path: leaves[i].clone(), off: 0 }; }
            p.off = p.off.min(node(&self.blocks, &p.path).map_or(0, |n| units(n).len()));
        }
    }
    /// 选中的段落。选区刚好停在下一段开头时，不算那一段
    pub fn selected(&self) -> Vec<Vec<usize>> {
        let (a, b) = self.range();
        let mut v: Vec<_> = self.leaves().into_iter().filter(|l| *l >= a.path && *l <= b.path).collect();
        if v.len() > 1 && b.off == 0 { v.pop(); }
        v
    }
    pub fn text(&self) -> String {
        let (a, b) = self.range();
        let v: Vec<String> = self.leaves().iter().filter(|l| **l >= a.path && **l <= b.path).map(|l| {
            let us = node(&self.blocks, l).map(units).unwrap_or_default();
            let (x, y) = (if *l == a.path { a.off } else { 0 }, if *l == b.path { b.off } else { us.len() });
            plain(&us[x.min(us.len())..y.min(us.len())])
        }).collect();
        v.join("\n")
    }

    // ---- 修改 ----
    fn edit(&mut self, path: &[usize], f: impl FnOnce(&mut Node)) {
        let Some((first, rest)) = path.split_first() else { return };
        let Some(top) = self.blocks.get_mut(*first) else { return };
        if let Some(n) = rest.iter().try_fold(Rc::make_mut(top), |n, i| n.content.get_mut(*i)) { f(n); }
    }
    /// 同一层里把第 i 到 j 个换成 new
    fn splice(&mut self, parent: &[usize], range: std::ops::Range<usize>, new: Vec<Node>) {
        if parent.is_empty() {
            self.blocks.splice(range, new.into_iter().map(Rc::new));
        } else {
            self.edit(parent, |n| { n.content.splice(range, new); });
        }
    }
    fn remove_selection(&mut self) {
        let (a, b) = self.range();
        if a == b { return; }
        let last = a.path.len() - 1;
        if a.path == b.path {
            self.edit(&a.path, |n| { let mut u = units(n); u.drain(a.off..b.off.min(u.len())); n.content = content(&u); });
        } else if a.path[..last] == b.path[..b.path.len() - 1] {
            // 同一层：首尾两段接起来，中间的全部删掉
            let tail = node(&self.blocks, &b.path).map(units).unwrap_or_default();
            let Some(mut first) = node(&self.blocks, &a.path).cloned() else { return };
            let mut u = units(&first);
            u.truncate(a.off);
            u.extend(tail.into_iter().skip(b.off));
            first.content = content(&u);
            self.splice(&a.path[..last], a.path[last]..b.path[last] + 1, vec![first]);
        } else {
            // 跨表格：保留结构，只清掉选中的文字
            for l in self.leaves().into_iter().filter(|l| *l >= a.path && *l <= b.path) {
                let (x, y) = (if l == a.path { a.off } else { 0 }, if l == b.path { b.off } else { usize::MAX });
                self.edit(&l, |n| { let mut u = units(n); let y = y.min(u.len()); u.drain(x.min(y)..y); n.content = content(&u); });
            }
        }
        self.set(a);
        self.fix();
    }
    /// 光标处输入文字时用的格式
    pub fn marks(&self) -> Vec<Mark> {
        if let Some(m) = &self.stored { return m.clone(); }
        let (a, b) = self.range();
        let us = self.at(&a).map(units).unwrap_or_default();
        // 有选区时看选中的第一个字，否则看光标前面那个字
        let i = if a == b { a.off.saturating_sub(1) } else { a.off };
        let m = us.get(i).or(us.last()).map(|u| u.marks.to_vec()).unwrap_or_default();
        m.into_iter().filter(|m| a != b || m.kind != "link").collect()
    }
    pub fn insert(&mut self, text: &str) {
        if text.is_empty() { return; }
        self.checkpoint("type");
        let marks = self.marks();
        self.remove_selection();
        let marks = Rc::new(marks);
        let us: Vec<Unit> = text.chars().filter(|c| !c.is_control() || *c == '\t').map(|c| Unit { t: Ut::Ch(c), marks: marks.clone() }).collect();
        self.put(us);
        self.last = Some(("type", self.head.clone()));
        self.auto_format();
    }
    fn put(&mut self, us: Vec<Unit>) {
        let (at, n) = (self.head.clone(), us.len());
        self.edit(&at.path, |p| { let mut u = units(p); let i = at.off.min(u.len()); u.splice(i..i, us); p.content = content(&u); });
        self.set(Pos { off: at.off + n, ..at });
    }
    pub fn insert_atom(&mut self, n: Node) {
        self.checkpoint("");
        self.remove_selection();
        self.put(vec![Unit { t: Ut::Atom(Box::new(n)), marks: Rc::default() }]);
    }
    pub fn line_break(&mut self) { self.insert_atom(Node::new("br", json!({}), vec![])); }
    pub fn page_break(&mut self) {
        self.insert_atom(Node::new("br", json!({"page": true}), vec![]));
        self.split();
    }
    fn is_heading(&self, n: &Node) -> bool {
        n.str("style").and_then(|s| self.attrs.style(s)).is_some_and(|s| {
            let n = s.name.to_lowercase();
            ["heading", "title", "subtitle"].iter().any(|p| n.starts_with(p))
        })
    }
    pub fn style_of(&self, n: &Node) -> (Para, Run) { self.attrs.effective(n.str("style")) }

    pub fn enter(&mut self) {
        let Some(p) = self.at(&self.head).cloned() else { return };
        let st = self.style_of(&p).0;
        if self.empty() && p.content.is_empty() && p.num("num").map(|n| n as i64).or(st.num).is_some_and(|n| n != 0) {
            // 空的列表项：退一级或结束列表
            self.checkpoint("");
            let lvl = p.num("lvl").unwrap_or(0.0) as i64;
            let set = if lvl > 0 { json!({"lvl": lvl - 1}) } else { json!({"num": st.num.map(|_| 0), "lvl": null}) };
            let at = self.head.path.clone();
            return self.edit(&at, |n| patch(n, set));
        }
        self.checkpoint("");
        self.remove_selection();
        self.split();
    }
    fn split(&mut self) {
        let marks = self.marks();
        let at = self.head.clone();
        let Some(p) = self.at(&at).cloned() else { return };
        let mut u = units(&p);
        let tail = u.split_off(at.off.min(u.len()));
        let (mut a, mut b) = (p.clone(), Node::new(EMPTY, json!({}), content(&tail)));
        a.content = content(&u);
        a.attrs.remove("post");
        // 标题后面回车，接着写正文
        let plain_next = self.is_heading(&p) && tail.is_empty() && !u.is_empty();
        if !plain_next { b.attrs = text_attrs(&p); }
        let (i, parent) = at.path.split_last().map(|(i, p)| (*i, p.to_vec())).unwrap_or_default();
        self.splice(&parent, i..i + 1, vec![a, b]);
        let mut path = parent;
        path.push(i + 1);
        self.set(Pos { path, off: 0 });
        if !plain_next && !marks.is_empty() { self.stored = Some(marks); }
    }
    pub fn delete(&mut self, back: bool) {
        if !self.empty() {
            self.checkpoint("");
            return self.remove_selection();
        }
        let at = self.head.clone();
        let Some(p) = self.at(&at).cloned() else { return };
        let len = units(&p).len();
        if back && at.off > 0 || !back && at.off < len {
            self.checkpoint(if back { "back" } else { "del" });
            let i = if back { at.off - 1 } else { at.off };
            self.edit(&at.path, |n| { let mut u = units(n); u.remove(i); n.content = content(&u); });
            self.set(Pos { path: at.path, off: i });
            self.last = Some((if back { "back" } else { "del" }, self.head.clone()));
            return;
        }
        if back {
            // 段首退格：先去掉编号，再去掉缩进，最后与上一段合并
            let (st, q) = (self.style_of(&p).0, p.para());
            let set = if q.num.or(st.num).is_some_and(|n| n != 0) {
                Some(json!({"num": st.num.map(|_| 0), "lvl": null}))
            } else if q.first_ch.unwrap_or(0.0) > 0.0 || q.first.unwrap_or(0.0) > 0.0 {
                Some(json!({"firstCh": null, "first": (st.first_ch.is_some() || st.first.is_some()).then_some(0)}))
            } else if q.left.unwrap_or(0.0) > 0.0 {
                Some(json!({"left": st.left.map(|_| 0)}))
            } else { None };
            if let Some(s) = set {
                self.checkpoint("");
                return self.edit(&at.path, |n| patch(n, s));
            }
        }
        // 与相邻的段落合并；旁边是表格、目录时不动
        let Some((&i, parent)) = at.path.split_last() else { return };
        let j = if back { i.checked_sub(1) } else { Some(i + 1) };
        let Some(j) = j else { return };
        let sibling = |k: usize| { let mut p = parent.to_vec(); p.push(k); p };
        let Some(other) = node(&self.blocks, &sibling(j)).cloned() else { return };
        if other.kind != "para" {
            if units(&p).is_empty() && self.leaves().len() > 1 && !parent_is_cell(&self.blocks, parent) {
                // 表格旁边的空段落可以删掉
                self.checkpoint("");
                self.splice(parent, i..i + 1, vec![]);
                self.fix();
            } else if matches!(other.kind.as_str(), "toc" | "rawblock") {
                self.checkpoint("");
                self.splice(parent, j..j + 1, vec![]);
                self.set(Pos { path: sibling(if back { i - 1 } else { i }), off: at.off });
                self.fix();
            }
            return;
        }
        self.checkpoint("");
        let (a, b, k) = if back { (other, p, j) } else { (p, other, i) };
        let mut u = units(&a);
        let off = u.len();
        u.extend(units(&b));
        // 前一段是空的，就保留后一段的格式
        let mut m = if off == 0 { b.clone() } else { a };
        m.content = content(&u);
        self.splice(parent, k..k + 2, vec![m]);
        self.set(Pos { path: sibling(k), off });
    }

    /// 改选中段落的属性；值是 null 表示去掉
    pub fn set_para(&mut self, f: impl Fn(&Node, &Para) -> Value) {
        self.checkpoint("");
        for l in self.selected() {
            let Some(n) = node(&self.blocks, &l) else { continue };
            let set = f(n, &self.style_of(n).0);
            self.edit(&l, |n| patch(n, set));
        }
    }
    /// 改选中文字的格式；没有选区时记下来，给接下来输入的文字用
    pub fn set_run(&mut self, kind: &str, f: impl Fn(Option<&Mark>, &Run) -> Option<Mark>) {
        let change = |marks: &[Mark], st: &Run| -> Vec<Mark> {
            let new = f(marks.iter().find(|m| m.kind == kind), st);
            let mut v: Vec<Mark> = marks.iter().filter(|m| m.kind != kind).cloned().collect();
            v.extend(new);
            v.sort_by_key(|m| ORDER.iter().position(|k| *k == m.kind).unwrap_or(99));
            v
        };
        if self.empty() {
            let st = self.at(&self.head).map(|n| self.style_of(n).1).unwrap_or_default();
            self.stored = Some(change(&self.marks(), &st));
            return;
        }
        self.checkpoint("");
        let (a, b) = self.range();
        for l in self.leaves().into_iter().filter(|l| *l >= a.path && *l <= b.path) {
            let st = node(&self.blocks, &l).map(|n| self.style_of(n).1).unwrap_or_default();
            let (x, y) = (if l == a.path { a.off } else { 0 }, if l == b.path { b.off } else { usize::MAX });
            self.edit(&l, |n| {
                let mut u = units(n);
                let y = y.min(u.len());
                for u in &mut u[x.min(y)..y] { u.marks = Rc::new(change(&u.marks, &st)); }
                n.content = content(&u);
            });
        }
    }
    /// 光标处实际生效的格式
    pub fn current(&self) -> (Para, Run) {
        let Some(n) = self.at(&self.range().0) else { return Default::default() };
        let (mut p, mut r) = self.style_of(n);
        p.merge(&n.para());
        r.merge(&Run::from_marks(&self.marks()));
        (p, r)
    }
    pub fn toggle(&mut self, kind: &str) {
        let get = |r: &Run| match kind { "b" => r.b, "i" => r.i, "u" => r.u, _ => r.s } == Some(true);
        let on = !get(&self.current().1);
        self.set_run(kind, |_, st| (get(st) != on).then(|| Mark::new(kind, json!({"v": on}))));
    }
    pub fn set_value(&mut self, kind: &str, v: Value) {
        self.set_run(kind, |_, st| {
            let same = json!(st).get(kind).is_some_and(|s| *s == v || s.as_f64().is_some() && s.as_f64() == v.as_f64());
            (!v.is_null() && !same).then(|| Mark::new(kind, json!({"v": v})))
        });
    }
    pub fn set_font(&mut self, name: &str, cjk: bool) {
        self.set_run("font", |old, _| {
            let ea = old.and_then(|m| m.attrs.get("ea")).cloned();
            Some(Mark::new("font", if cjk { json!({"ascii": name, "ea": name}) } else { json!({"ascii": name, "ea": ea}) }))
        });
    }
    pub fn set_style(&mut self, id: &str) {
        let def = self.attrs.styles.iter().find(|s| s.default && s.kind == "paragraph").map(|s| s.id.clone());
        self.checkpoint("");
        for l in self.selected() {
            self.edit(&l, |n| {
                for k in Para::KEYS { if !matches!(k, "num" | "lvl") { n.attrs.remove(k); } }
                if def.as_deref() != Some(id) { n.attrs.insert("style".into(), json!(id)); }
                // 整段统一的字号、字体、颜色会挡住新样式，去掉
                for k in ["size", "font", "color"] {
                    let v: Vec<_> = n.content.iter().filter(|c| c.text.is_some()).map(|c| c.marks.iter().find(|m| m.kind == k)).collect();
                    if v.windows(2).all(|w| w[0] == w[1]) { n.content.iter_mut().for_each(|c| c.marks.retain(|m| m.kind != k)); }
                }
            });
        }
    }
    pub fn clear_format(&mut self) {
        self.checkpoint("");
        for l in self.selected() {
            self.edit(&l, |n| {
                for k in Para::KEYS { if !matches!(k, "style" | "num" | "lvl") { n.attrs.remove(k); } }
                n.attrs.remove("x");
                n.content.iter_mut().for_each(|c| c.marks.retain(|m| matches!(m.kind.as_str(), "link" | "wrap")));
            });
        }
    }
    fn list_kind(&self, id: Option<i64>) -> Option<&'static str> {
        let n = self.attrs.nums.iter().find(|n| Some(n.id) == id)?;
        Some(if n.levels.first()?.fmt == "bullet" { "bullet" } else { "decimal" })
    }
    pub fn in_list(&self, kind: &str) -> bool { self.list_kind(self.current().0.num) == Some(kind) }
    fn new_num(&mut self, kind: &str) -> i64 {
        let id = self.attrs.nums.iter().map(|n| n.id).max().unwrap_or(0) + 1;
        let mut raw = (*self.raw).clone();
        let mut nums = self.attrs.nums.clone();
        nums.push(Num::create(id, kind));
        raw.insert("nums".into(), json!(nums));
        let restyled = self.restyled;
        // 只多了一个编号，不影响已有的排版
        if self.set_raw(raw).is_ok() { self.restyled = restyled; }
        id
    }
    pub fn toggle_list(&mut self, kind: &str) {
        let sel = self.selected();
        let num_of = |e: &Editor, l: &[usize]| node(&e.blocks, l).and_then(|n| n.para().num.or(e.style_of(n).0.num));
        if sel.iter().all(|l| self.list_kind(num_of(self, l)) == Some(kind)) {
            return self.set_para(|_, st| json!({"num": st.num.map(|_| 0), "lvl": null}));
        }
        self.checkpoint("");
        // 紧接在同类列表后面时延续编号
        let prev = sel.first().and_then(|l| {
            let mut p = l.clone();
            *p.last_mut()? = l.last()?.checked_sub(1)?;
            node(&self.blocks, &p)?.para().num
        }).filter(|n| self.list_kind(Some(*n)) == Some(kind));
        let id = prev.unwrap_or_else(|| self.new_num(kind));
        for l in sel { self.edit(&l, |n| patch(n, json!({"num": id, "lvl": 0, "left": null, "first": null, "firstCh": null}))); }
    }
    pub fn indent(&mut self, d: i64) {
        self.set_para(|n, st| {
            let p = n.para();
            if p.num.or(st.num).is_some_and(|n| n != 0) { return json!({"lvl": (p.lvl.or(st.lvl).unwrap_or(0) + d).clamp(0, 8)}); }
            let left = (p.left.or(st.left).unwrap_or(0.0) + d as f64 * 21.0).max(0.0);
            json!({"left": (left > 0.0 || st.left.is_some()).then_some(left)})
        });
    }
    /// 行首输入 "1. " "- " "# " 自动变成列表和标题
    fn auto_format(&mut self) {
        let at = self.head.clone();
        let Some(p) = self.at(&at) else { return };
        if at.off > 5 || p.num("num").is_some() { return; }
        let head = plain(&units(p)[..at.off]);
        let list = match head.as_str() { "- " | "* " | "• " => Some("bullet"), "1. " | "1、 " | "1． " => Some("decimal"), _ => None };
        let level = head.strip_suffix(' ').filter(|h| (1..=4).contains(&h.len()) && h.chars().all(|c| c == '#')).map(str::len);
        let style = level.and_then(|l| self.attrs.styles.iter().find(|s| s.kind == "paragraph" && s.name.eq_ignore_ascii_case(&format!("heading {l}")))).map(|s| s.id.clone());
        if list.is_none() && style.is_none() { return; }
        self.checkpoint("");
        self.edit(&at.path, |n| n.content = content(&units(n)[at.off..]));
        self.set(Pos { path: at.path, off: 0 });
        if let Some(k) = list { self.toggle_list(k); }
        if let Some(s) = style { self.set_style(&s); }
    }

    // ---- 复制粘贴 ----
    pub fn copy(&self) -> (String, Vec<Node>) {
        let (a, b) = self.range();
        let nodes = self.leaves().iter().filter(|l| **l >= a.path && **l <= b.path).filter_map(|l| {
            let mut n = node(&self.blocks, l)?.clone();
            let us = units(&n);
            let (x, y) = (if *l == a.path { a.off } else { 0 }, if *l == b.path { b.off } else { us.len() });
            n.content = content(&us[x.min(us.len())..y.min(us.len())]);
            for k in ["k", "pre", "post"] { n.attrs.remove(k); }
            Some(n)
        }).collect();
        (self.text(), nodes)
    }
    pub fn cut(&mut self) {
        self.checkpoint("");
        self.remove_selection();
    }
    pub fn paste_text(&mut self, text: &str) {
        let marks = Rc::new(self.marks());
        let lines = text.replace("\r\n", "\n").trim_end_matches('\n').split('\n').map(|l| {
            let us: Vec<Unit> = l.chars().filter(|c| !c.is_control() || *c == '\t').map(|c| Unit { t: Ut::Ch(c), marks: marks.clone() }).collect();
            (None, us)
        }).collect();
        self.paste(lines);
    }
    pub fn paste_nodes(&mut self, nodes: &[Node]) {
        self.paste(nodes.iter().map(|n| (Some(n.attrs.clone()), units(n))).collect());
    }
    fn paste(&mut self, mut lines: Vec<(Option<Map<String, Value>>, Vec<Unit>)>) {
        self.checkpoint("");
        self.remove_selection();
        if lines.len() == 1 { return self.put(lines.remove(0).1); }
        let at = self.head.clone();
        let Some(p) = self.at(&at).cloned() else { return };
        let mut head = units(&p);
        let tail = head.split_off(at.off.min(head.len()));
        let n = lines.len();
        let (bare, mut off) = (head.is_empty(), 0);
        let mut base = p.clone();
        base.attrs = text_attrs(&p);
        let mut tail = Some(tail);
        let new: Vec<Node> = lines.into_iter().enumerate().map(|(i, (attrs, us))| {
            let mut q = if i == 0 { p.clone() } else { base.clone() };
            if let Some(a) = attrs.filter(|_| i > 0 || bare) { q.attrs = a; }
            let mut u = if i == 0 { std::mem::take(&mut head) } else { vec![] };
            u.extend(us);
            if i == n - 1 { off = u.len(); u.extend(tail.take().unwrap_or_default()); }
            q.content = content(&u);
            q
        }).collect();
        let (i, parent) = at.path.split_last().map(|(i, p)| (*i, p.to_vec())).unwrap_or_default();
        self.splice(&parent, i..i + 1, new);
        let mut path = parent;
        path.push(i + n - 1);
        self.set(Pos { path, off });
    }

    // ---- 表格 ----
    pub fn insert_table(&mut self, rows: usize, cols: usize) {
        let g = &self.attrs.page;
        let w = ((g.w - g.left - g.right - g.gutter) * 96.0 / 72.0 / cols as f64).floor();
        let cell = || Node::new("cell", json!({"colspan": 1, "rowspan": 1, "colwidth": [w], "va": "center"}), vec![Node::new(EMPTY, json!({}), vec![])]);
        let row = || Node::new("row", json!({}), (0..cols).map(|_| cell()).collect());
        let t = Node::new("table", json!({"bd": "111111"}), (0..rows).map(|_| row()).collect());
        self.checkpoint("");
        let at = self.head.clone();
        let empty = self.len(&at.path) == 0;
        let Some((&i, parent)) = at.path.split_last() else { return };
        let mut new = vec![t];
        let k = if empty { i } else { i + 1 };
        // 表格后面总留一个能继续写的段落
        if !empty && node(&self.blocks, &[parent, &[i + 1]].concat()).is_none_or(|n| n.kind != "para") { new.push(Node::new(EMPTY, json!({}), vec![])); }
        self.splice(parent, k..k, new);
        self.set(Pos { path: [parent, &[k, 0, 0, 0]].concat(), off: 0 });
    }
    /// 光标所在的表格：表格的路径、行、这一行里第几格
    pub fn table(&self) -> Option<(Vec<usize>, usize, usize)> {
        let p = &self.head.path;
        (1..p.len()).rev().find(|n| node(&self.blocks, &p[..*n]).is_some_and(|n| n.kind == "table")).map(|n| (p[..n].to_vec(), p[n], p[n + 1]))
    }
    fn merged(t: &Node) -> bool {
        t.content.iter().flat_map(|r| &r.content).any(|c| c.num("colspan").unwrap_or(1.0) > 1.0 || c.num("rowspan").unwrap_or(1.0) > 1.0)
            || t.content.windows(2).any(|w| w[0].content.len() != w[1].content.len())
    }
    /// what：row-above row-below col-left col-right del-row del-col del-table all three none center head
    pub fn table_op(&mut self, what: &str) -> Result<(), String> {
        let (path, r, c) = self.table().ok_or("先把光标放进表格里")?;
        let t = node(&self.blocks, &path).ok_or("表格不见了")?;
        let structural = what.starts_with("row") || what.starts_with("col") || matches!(what, "del-row" | "del-col");
        if structural && Self::merged(t) {
            return Err("这个表格里有合并的单元格，暂时不能增删行列".into());
        }
        let what = match what {
            "del-row" if t.content.len() == 1 => "del-table",
            "del-col" if t.content[0].content.len() == 1 => "del-table",
            w => w,
        };
        self.checkpoint("");
        let blank = |c: &Node| {
            let mut c = c.clone();
            c.content = vec![c.content.iter().find(|p| p.kind == "para").map_or(Node::new(EMPTY, json!({}), vec![]), |p| { let mut p = p.clone(); p.content.clear(); ["k", "pre", "post"].iter().for_each(|k| { p.attrs.remove(*k); }); p })];
            c
        };
        if what == "del-table" {
            let (i, parent) = path.split_last().map(|(i, p)| (*i, p.to_vec())).unwrap_or_default();
            self.splice(&parent, i..i + 1, if parent.is_empty() { vec![] } else { vec![Node::new(EMPTY, json!({}), vec![])] });
        } else {
            self.edit(&path, |t| match what {
                "row-above" | "row-below" => {
                    let mut row = t.content[r].clone();
                    row.content = row.content.iter().map(blank).collect();
                    row.attrs.remove("head");
                    t.content.insert(r + (what == "row-below") as usize, row);
                }
                "col-left" | "col-right" => {
                    for row in &mut t.content {
                        let n = blank(&row.content[c]);
                        row.content.insert(c + (what == "col-right") as usize, n);
                        // 总宽度不变，各列按比例让出位置
                        let k = (row.content.len() - 1) as f64 / row.content.len() as f64;
                        for cell in &mut row.content {
                            if let Some(w) = cell.attrs.get_mut("colwidth").and_then(Value::as_array_mut) { w.iter_mut().for_each(|w| *w = json!((w.as_f64().unwrap_or(60.0) * k).round())); }
                        }
                    }
                }
                "del-row" => { t.content.remove(r); }
                "del-col" => t.content.iter_mut().for_each(|row| { row.content.remove(c); }),
                "all" | "three" | "none" => {
                    t.attrs.insert("bd".into(), json!(match what { "all" => "111111", "three" => "101000", _ => "000000" }));
                    for (i, row) in t.content.iter_mut().enumerate() {
                        for cell in &mut row.content {
                            if what == "three" && i == 0 { cell.attrs.insert("bd".into(), json!("--1-")); } else { cell.attrs.remove("bd"); }
                        }
                    }
                }
                "center" => if t.str("align") == Some("center") { t.attrs.remove("align"); } else { t.attrs.insert("align".into(), json!("center")); },
                _ => {
                    let on = t.content[0].attrs.get("head").and_then(Value::as_bool) == Some(true);
                    if on { t.content[0].attrs.remove("head"); } else { t.content[0].attrs.insert("head".into(), json!(true)); }
                }
            });
            if structural { self.enter_cell(&path, r + (what == "row-below") as usize, c + (what == "col-right") as usize); }
        }
        self.fix();
        Ok(())
    }
    /// 光标放到某个单元格的第一段；行列超出时用最后一个
    fn enter_cell(&mut self, t: &[usize], r: usize, c: usize) {
        let Some(n) = node(&self.blocks, t) else { return };
        let r = r.min(n.content.len().saturating_sub(1));
        let c = c.min(n.content.get(r).map_or(0, |r| r.content.len().saturating_sub(1)));
        let cell = [t, &[r, c]].concat();
        if let Some(p) = self.leaves().into_iter().find(|l| l.starts_with(&cell)) { self.set(Pos { path: p, off: 0 }); }
    }
    /// Tab 在单元格之间移动；最后一格再按就加一行
    pub fn next_cell(&mut self, back: bool) -> bool {
        let Some((t, r, c)) = self.table() else { return false };
        let here = [t.as_slice(), &[r, c]].concat();
        let leaves = self.leaves();
        let to = if back { leaves.iter().rev().find(|l| **l < here && l.starts_with(&t)).map(|l| [t.as_slice(), &l[t.len()..t.len() + 2], &[0]].concat()) } else { leaves.iter().find(|l| l.starts_with(&t) && l[..here.len()] > here[..]).cloned() };
        match to {
            Some(p) => { self.set(Pos { path: p, off: 0 }); self.fix(); }
            None if !back => if self.table_op("row-below").is_ok() { self.enter_cell(&t, r + 1, 0); },
            None => {}
        }
        true
    }

    pub fn set_page(&mut self, f: impl FnOnce(&mut Page)) -> Result<(), String> {
        let mut page = self.attrs.page.clone();
        f(&mut page);
        self.checkpoint("");
        let mut raw = (*self.raw).clone();
        raw.insert("page".into(), json!(page));
        self.set_raw(raw)
    }

    // ---- 查找 ----
    /// 所有匹配的位置
    pub fn find(&self, q: &str) -> Vec<(Pos, Pos)> {
        let q: Vec<char> = q.to_lowercase().chars().collect();
        let mut out = vec![];
        if q.is_empty() { return out; }
        for l in self.leaves() {
            let us = node(&self.blocks, &l).map(units).unwrap_or_default();
            let t: Vec<char> = us.iter().map(|u| match u.t { Ut::Ch(c) => c.to_lowercase().next().unwrap_or(c), _ => '\u{fffc}' }).collect();
            let mut i = 0;
            while i + q.len() <= t.len() {
                if t[i..i + q.len()] == q[..] {
                    out.push((Pos { path: l.clone(), off: i }, Pos { path: l.clone(), off: i + q.len() }));
                    i += q.len();
                } else { i += 1; }
            }
        }
        out
    }
    pub fn replace_all(&mut self, q: &str, to: &str) -> usize {
        let hits = self.find(q);
        if hits.is_empty() { return 0; }
        self.checkpoint("");
        for (a, b) in hits.iter().rev() {
            self.edit(&a.path, |n| {
                let mut u = units(n);
                let marks = u[a.off].marks.clone();
                u.splice(a.off..b.off, to.chars().map(|c| Unit { t: Ut::Ch(c), marks: marks.clone() }));
                n.content = content(&u);
            });
        }
        self.fix();
        hits.len()
    }
    pub fn words(&self) -> usize {
        let mut n = 0;
        for b in &self.blocks {
            paras(b, &mut |p| {
                let mut word = false;
                for c in p.plain().chars() {
                    let cjk = matches!(c, '\u{3400}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' | '\u{3001}'..='\u{303f}' | '\u{ff00}'..='\u{ffef}');
                    let w = !cjk && !c.is_whitespace();
                    n += (cjk || w && !word) as usize;
                    word = w;
                }
            });
        }
        n
    }
}

/// 标记的固定顺序，与引擎一致
const ORDER: [&str; 13] = ["link", "wrap", "b", "i", "u", "s", "color", "hl", "size", "font", "va", "cs", "rpr"];

fn parent_is_cell(blocks: &[Rc<Node>], parent: &[usize]) -> bool {
    node(blocks, parent).is_some_and(|p| p.kind == "cell" && p.content.len() == 1)
}
fn patch(n: &mut Node, set: Value) {
    if let Value::Object(m) = set {
        for (k, v) in m { if v.is_null() { n.attrs.remove(&k); } else { n.attrs.insert(k, v); } }
        // 倍数行距和固定行距只能有一个
    }
}
pub fn plain(us: &[Unit]) -> String {
    us.iter().map(|u| match &u.t {
        Ut::Ch(c) => c.to_string(),
        Ut::Atom(n) if n.kind == "br" => "\n".into(),
        Ut::Atom(n) => n.str("text").unwrap_or("").into(),
    }).collect()
}
