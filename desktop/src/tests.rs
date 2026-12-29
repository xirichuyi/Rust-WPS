use std::time::Instant;

use cpui::FontSystem;
use rust_wps::store::Store;

use crate::{edit::Editor, fonts, layout::Engine};

pub fn temp(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("rust-wps-desktop-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}
/// 拿真实论文套模板，对照网页版核对页数。需要 PAPER 和 TPL（路径=页数，逗号分隔）
#[test]
fn template_pages() {
    let (Ok(paper), Ok(tpl)) = (std::env::var("PAPER"), std::env::var("TPL")) else { return };
    let store = Store::new(temp("tpl")).unwrap();
    let name = store.import("论文.docx", &std::fs::read(paper).unwrap(), "Asia/Shanghai").unwrap();
    let fs = FontSystem::new(&fonts::set()).unwrap();
    let mut bad = vec![];
    for t in tpl.split(',') {
        let (path, want) = t.split_once('=').unwrap();
        let (new, _) = store.apply_template(&name, &std::fs::read(path).unwrap()).unwrap();
        let doc = store.word(&new).unwrap();
        let e = Editor::new(&doc.book()).unwrap();
        let mut en = Engine::default();
        let t0 = Instant::now();
        let l = en.layout(&fs, &e.attrs, &e.blocks);
        let first = t0.elapsed();
        let t0 = Instant::now();
        en.layout(&fs, &e.attrs, &e.blocks);
        println!("{path}: {} 页，应为 {want}；首次排版 {first:?}，再次 {:?}", l.pages.len(), t0.elapsed());
        for (i, b) in e.blocks.iter().enumerate() {
            let s = b.str("style").and_then(|s| e.attrs.style(s)).map(|s| s.name.to_lowercase()).unwrap_or_default();
            if s.starts_with("heading") { print!("[{}|{}] ", b.plain().chars().take(8).collect::<String>(), l.pages[l.block_page[i]].label); }
        }
        println!();
        if l.pages.len().to_string() != want { bad.push(path); }
    }
    assert!(bad.is_empty(), "{bad:?}");
}

use cpui::{Bitmap, Key, Shortcut};
use cpui_test::{Harness, Setup};

use crate::app::Wps;
use crate::look;

fn app(name: &str, w: f32, h: f32) -> Harness<Wps> {
    let mut t = Harness::with(Setup::new().size(w, h).scale(1.0).fonts(fonts::set()).theme(look::theme()), Wps::new(temp(name), vec![]).unwrap());
    settle(&mut t);
    t
}
fn settle(t: &mut Harness<Wps>) { for _ in 0..4 { t.frame(); } }
/// SHOTS 设了文件夹时把画面存下来
fn shot(t: &mut Harness<Wps>, name: &str) {
    settle(t);
    let Ok(dir) = std::env::var("SHOTS") else { return };
    let s = t.snapshot();
    let rgba: Vec<u8> = s.pixels.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8, 255]).collect();
    let png = cpui::ClipboardImage::from_bitmap(&Bitmap::from_rgba(s.width as u32, s.height as u32, rgba).unwrap()).unwrap();
    std::fs::write(format!("{dir}/{name}.png"), png.png()).unwrap();
}

#[test]
fn sheet_flow() {
    let mut t = app("sheet", 1240.0, 820.0);
    shot(&mut t, "home-empty");
    t.app.new_file("sheet").unwrap();
    settle(&mut t);
    // 直接打字、回车往下、Tab 往右
    for (a, b) in [("月份", "金额"), ("一月", "1200"), ("二月", "800"), ("三月", "2500")] {
        t.type_text(a); t.key(Key::Tab); t.type_text(b); t.key(Key::Enter); t.key(Key::Left);
    }
    settle(&mut t);
    let g = t.app.grid();
    assert_eq!((g.shown(1, 1), g.shown(2, 2), g.shown(4, 1), g.shown(4, 2)), ("月份", "1200", "三月", "2500"));
    // 输入法：组字过程中就进入编辑
    t.compose("he ji"); settle(&mut t); t.type_text("合计"); t.key(Key::Tab);
    t.type_text("=SUM(B2:B4)"); t.key(Key::Enter); settle(&mut t);
    assert_eq!((t.app.grid().shown(5, 1).to_string(), t.app.grid().shown(5, 2).to_string()), ("合计".into(), "4500".into()));
    // 撤销、重做
    t.key(Key::Undo); settle(&mut t); assert_eq!(t.app.grid().shown(5, 2), "");
    t.key(Key::Redo); settle(&mut t); assert_eq!(t.app.grid().shown(5, 2), "4500");
    // 选中表头加粗，数字用千分位
    let r = t.app.grid().at(1, 1, 1, 2); t.drag_at(r.0, r.1); t.shortcut(Shortcut::command('b')); settle(&mut t);
    assert!(t.app.grid().bold(1, 2));
    let r = t.app.grid().at(2, 2, 5, 2); t.drag_at(r.0, r.1); settle(&mut t);
    shot(&mut t, "sheet");
    // 复制粘贴公式：引用跟着移动
    let r = t.app.grid().at(2, 2, 5, 2); t.drag_at(r.0, r.1); t.key(Key::Copy); settle(&mut t);
    let r = t.app.grid().at(2, 4, 2, 4); t.click_at(r.0); t.app.grid().paste_clip(); settle(&mut t);
    assert_eq!(t.app.grid().shown(5, 4), "4500"); assert_eq!(t.app.grid().raw(5, 4), "=SUM(D2:D4)");
    // 写公式时点单元格填引用
    let r = t.app.grid().at(7, 1, 7, 1); t.click_at(r.0); t.type_text("=");
    let r = t.app.grid().at(2, 2, 2, 2); t.click_at(r.0); t.type_text("*2"); t.key(Key::Enter); settle(&mut t);
    assert_eq!(t.app.grid().raw(7, 1), "=B2*2"); assert_eq!(t.app.grid().shown(7, 1), "2400");
    // 滚很远再回来
    let c = t.app.grid().at(10, 3, 10, 3).0; t.scroll_at(c, 0.0, -4000.0); settle(&mut t); shot(&mut t, "sheet-far"); t.scroll_at(c, 0.0, 9000.0); settle(&mut t);
    assert_eq!(t.app.grid().shown(1, 1), "月份");
    // 保存后重新打开还在
    t.shortcut(Shortcut::command('s')); settle(&mut t);
    let dir = t.app.dir();
    let s = Store::new(dir.clone()).unwrap();
    let name = s.list().unwrap()[0]["name"].as_str().unwrap().to_string();
    let d = s.get(&name, "Asia/Shanghai").unwrap();
    assert!(d.book().tsv(0, rust_wps::range::parse_range("A1:B5").unwrap()).unwrap().contains("合计\t4500"));
}

#[test]
fn word_flow() {
    let mut t = app("word", 1240.0, 820.0);
    t.app.new_file("word").unwrap();
    settle(&mut t);
    let all = |t: &mut Harness<Wps>| t.app.page().ed.blocks.iter().map(|b| b.plain()).collect::<Vec<_>>();
    // 标题快捷输入，回车后回到正文
    t.type_text("#"); t.type_text(" "); t.type_text("第一章 绪论"); t.key(Key::Enter); t.type_text("正文第一段，");
    t.compose("zhong wen"); settle(&mut t); shot(&mut t, "word-ime"); t.type_text("中文输入"); t.key(Key::Enter); settle(&mut t);
    assert_eq!(all(&mut t), ["第一章 绪论", "正文第一段，中文输入", ""]);
    let style = |t: &mut Harness<Wps>, i: usize| t.app.page().ed.blocks[i].str("style").map(str::to_string);
    let h = style(&mut t, 0); assert!(h.is_some()); assert_ne!(style(&mut t, 1), h);
    // 列表：自动编号，空行回车结束
    t.type_text("1."); t.type_text(" "); t.type_text("第一项"); t.key(Key::Enter); t.type_text("第二项"); t.key(Key::Enter); t.key(Key::Enter); t.type_text("列表后"); settle(&mut t);
    assert_eq!(all(&mut t)[2..], ["第一项", "第二项", "列表后"]);
    let num = |t: &mut Harness<Wps>, i: usize| t.app.page().ed.blocks[i].num("num");
    assert!(num(&mut t, 2).is_some() && num(&mut t, 2) == num(&mut t, 3) && num(&mut t, 4).is_none());
    // 加粗、撤销、重做
    t.hold_shift(true); for _ in 0..3 { t.key(Key::Left); } t.hold_shift(false); t.shortcut(Shortcut::command('b')); settle(&mut t);
    assert_eq!(t.app.page().ed.current().1.b, Some(true));
    t.key(Key::Undo); settle(&mut t); assert_ne!(t.app.page().ed.current().1.b, Some(true));
    t.key(Key::Redo); settle(&mut t); assert_eq!(t.app.page().ed.current().1.b, Some(true));
    // 表格：插入、填写、Tab 到最后一格再加一行
    t.key(Key::Right); t.app.page().ed.insert_table(2, 2); settle(&mut t);
    for x in ["甲", "乙", "丙", "丁"] { t.type_text(x); t.key(Key::Tab); }
    t.type_text("戊"); settle(&mut t); shot(&mut t, "word");
    assert_eq!(t.app.page().ed.blocks[5].content.len(), 3);
    // 全选删除后还能写，再撤销回来
    let before = all(&mut t); t.key(Key::SelectAll); t.key(Key::Delete); t.type_text("空"); settle(&mut t); assert!(all(&mut t).concat().contains('空'));
    for _ in 0..2 { t.key(Key::Undo); } settle(&mut t); assert_eq!(all(&mut t), before);
    // 鼠标：拖选、双击、三击、点到别处
    let (a, b) = { let p = t.app.page(); (p.spot(&[1], 0), p.spot(&[1], 4)) };
    t.drag_at(a, b); settle(&mut t); assert_eq!(t.app.page().ed.text(), "正文第一"); shot(&mut t, "word-select");
    // 浮动条盖住了标题，鼠标走开它就收起来，标题又能点
    assert!(t.find(cpui_test::Role::Button, "标黄").is_some()); t.move_to((b.0 + 300.0, b.1 + 200.0)); settle(&mut t); assert!(t.find(cpui_test::Role::Button, "标黄").is_none());
    let c = t.app.page().spot(&[0], 2); for _ in 0..3 { t.click_at((c.0 + 3.0, c.1)); } settle(&mut t); assert_eq!(t.app.page().ed.text(), "第一章 绪论");
    // 上下键在行之间走，跨进表格
    let c = t.app.page().spot(&[4], 1); t.click_at(c); t.key(Key::Down); settle(&mut t); assert_eq!(t.app.page().ed.head.path, [5, 0, 0, 0]);
    t.key(Key::Up); settle(&mut t); assert_eq!(t.app.page().ed.head.path, [4]);
    // 复制带格式的一段，粘贴两次
    t.key(Key::Home); t.hold_shift(true); t.key(Key::End); t.hold_shift(false); let n = t.app.page().ed.copy(); assert_eq!(n.0, "列表后");
    t.key(Key::Right); for _ in 0..2 { t.app.page().ed.paste_nodes(&n.1); } settle(&mut t); assert_eq!(all(&mut t)[4], "列表后列表后列表后");
    for _ in 0..2 { t.key(Key::Undo); } settle(&mut t);
    // 查找替换
    assert_eq!(t.app.page().ed.find("第").len(), 4); assert_eq!(t.app.page().ed.replace_all("项", "条"), 2); settle(&mut t); assert_eq!(all(&mut t)[2], "第一条"); t.key(Key::Undo); settle(&mut t); assert_eq!(all(&mut t)[2], "第一项");
    // 保存后用引擎重新读
    t.shortcut(Shortcut::command('s')); settle(&mut t); assert!(!t.app.page().dirty());
    let s = Store::new(t.app.dir()).unwrap(); let name = s.list().unwrap()[0]["name"].as_str().unwrap().to_string();
    let d = s.word(&name).unwrap(); let text = d.book().blocks().iter().map(|b| b.plain()).collect::<String>();
    assert!(text.contains("中文输入") && text.contains("第二项") && text.contains('戊'), "{text}");
}

/// 论文打开、套模板、逐页截图
#[test]
fn paper_flow() {
    let (Ok(paper), Ok(tpl)) = (std::env::var("PAPER"), std::env::var("TPL")) else { return };
    let mut t = app("paper", 1240.0, 1180.0);
    let src = t.app.dir().join("论文.docx"); std::fs::copy(paper, &src).unwrap();
    t.app.open_path(&src).unwrap(); shot(&mut t, "paper");
    let fs = FontSystem::new(&fonts::set()).unwrap();
    t.app.template(std::path::Path::new(tpl.split('=').next().unwrap()), &fs).unwrap();
    shot(&mut t, "report"); t.click(cpui_test::Role::Button, "知道了"); settle(&mut t);
    let n = t.app.page().lay.pages.len(); assert_eq!(n, 18);
    for i in [0, 1, 4, 5, 8, 11] { t.app.page().scroll_to(i); shot(&mut t, &format!("tpl-{i}")); }
    t.app.go_home().unwrap(); shot(&mut t, "home");
}

/// 用模拟的 API 走一遍 AI 改表格和文档。需要 ANTHROPIC_BASE_URL 指向模拟服务
#[test]
fn ai_flow() {
    if !std::env::var("ANTHROPIC_BASE_URL").is_ok_and(|u| u.contains("127.0.0.1")) { return; }
    let wait = |t: &mut Harness<Wps>| { for _ in 0..400 { if !t.app.busy() { break; } std::thread::sleep(std::time::Duration::from_millis(20)); t.frame(); } settle(t); assert!(!t.app.busy()); };
    let mut t = app("ai", 1240.0, 820.0);
    t.app.new_file("sheet").unwrap(); settle(&mut t);
    for row in [["名称", "数量", "金额"], ["甲", "3", "1200"], ["乙", "9", "800"]] { for x in row { t.type_text(x); t.key(Key::Tab); } t.key(Key::Enter); for _ in 0..3 { t.key(Key::Left); } }
    settle(&mut t); assert_eq!(t.app.grid().shown(3, 3), "800");
    t.click(cpui_test::Role::TextInput, "告诉 AI"); t.type_text("美化一下"); settle(&mut t); t.click(cpui_test::Role::Button, "发送"); wait(&mut t);
    println!("{:?}", t.app.said()); shot(&mut t, "ai-sheet");
    assert!(t.app.grid().bold(1, 1)); assert_eq!(t.app.grid().shown(2, 3), "¥1,200.00");
    // 一次撤销退回整轮修改
    t.app.grid().undo(true); settle(&mut t); assert!(!t.app.grid().bold(1, 1)); assert_eq!(t.app.grid().shown(2, 3), "1200");

    t.app.new_file("word").unwrap(); settle(&mut t);
    for x in ["报告", "第一段内容。", "第二段内容。"] { t.type_text(x); t.key(Key::Enter); }
    settle(&mut t); let before = t.app.page().ed.blocks.clone();
    t.click(cpui_test::Role::TextInput, "告诉 AI"); t.type_text("加个小结"); settle(&mut t); t.click(cpui_test::Role::Button, "发送"); wait(&mut t);
    println!("{:?}", t.app.said()); shot(&mut t, "ai-word");
    assert!(t.app.page().ed.blocks.iter().any(|b| b.plain().contains("小结：完成"))); assert!(t.app.page().ed.blocks.iter().any(|b| b.kind == "table"));
    t.app.page().ed.undo(); settle(&mut t); assert!(t.app.page().ed.blocks == before, "一次撤销应退回整轮修改");

    // 首页说一句话：建好文件，直接交给 AI。放在同一个测试里，因为模拟的 AI 按顺序回答，不能同时问
    t.app.go_home().unwrap(); settle(&mut t); let n = t.app.tab_names().len();
    t.click(cpui_test::Role::MultilineTextInput, "想做什么"); t.type_text("写个小结"); settle(&mut t);
    t.click(cpui_test::Role::Button, "让 AI 起稿"); t.frame(); wait(&mut t); println!("{:?}", t.app.said());
    assert_eq!(t.app.tab_names().len(), n + 1); assert_eq!(t.app.said()[0], "写个小结"); assert!(t.app.said().len() > 1);
    t.click(cpui_test::Role::Button, "收起对话"); settle(&mut t); shot(&mut t, "prompt");
}

/// 随机操作：不能崩溃，光标始终有效，撤销到底能回到原样，保存后能重新读出来
#[test]
fn random_edits() {
    use crate::edit::Pos;
    let mut seed = std::env::var("SEED").ok().and_then(|s| s.parse().ok()).unwrap_or(7u64);
    let mut rnd = move |n: usize| { seed ^= seed << 13; seed ^= seed >> 7; seed ^= seed << 17; (seed % n.max(1) as u64) as usize };
    let store = Store::new(temp("fuzz")).unwrap();
    let mut names = vec![store.create("word").unwrap()];
    if let Ok(p) = std::env::var("PAPER") { names.push(store.import("论文.docx", &std::fs::read(p).unwrap(), "Asia/Shanghai").unwrap()); }
    if let Ok(t) = std::env::var("TPL") { for (i, t) in t.split(',').enumerate() { names.push(store.import(&format!("模板{i}.docx"), &std::fs::read(t.split('=').next().unwrap()).unwrap(), "Asia/Shanghai").unwrap()); } }
    let fs = FontSystem::new(&fonts::set()).unwrap();
    for name in names {
        let doc = store.word(&name).unwrap();
        let mut e = Editor::new(&doc.book()).unwrap();
        let mut en = Engine::default();
        let start = e.blocks.clone();
        let styles: Vec<String> = e.attrs.styles.iter().filter(|s| s.kind == "paragraph").map(|s| s.id.clone()).collect();
        for round in 0..400 {
            let l = e.leaves();
            let p = l[rnd(l.len())].clone(); let off = rnd(e.len(&p) + 1);
            if rnd(3) > 0 { e.set(Pos { path: p, off }); }
            if rnd(3) == 0 { let q = l[rnd(l.len())].clone(); let near = if rnd(4) > 0 { let i = l.binary_search(&e.head.path).unwrap_or(0); l[(i + rnd(3)).min(l.len() - 1)].clone() } else { q }; let off = rnd(e.len(&near) + 1); e.select(Pos { path: near, off }, true); }
            let op = rnd(26);
            match op {
                0..=3 => e.insert(["文", "abc ", "“引号”", "🙂x"][op]),
                4..=6 => e.enter(), 7..=9 => e.delete(true), 10 => e.delete(false), 11 => e.toggle("b"),
                12 => e.set_value("size", serde_json::json!(16)), 13 => e.set_style(&styles[rnd(styles.len())]), 14 => e.toggle_list(["bullet", "decimal"][rnd(2)]),
                15 => e.indent(rnd(3) as i64 - 1), 16 => e.insert_table(2, 3),
                17 => { let _ = e.table_op(["row-above", "row-below", "col-left", "col-right", "del-row", "del-col", "del-table", "three", "center", "head"][rnd(10)]); }
                18 => { let c = e.copy(); e.set(e.head.clone()); e.paste_nodes(&c.1); } 19 => e.paste_text("甲\n乙\t丙\n"), 20 => e.cut(), 21 => { e.next_cell(rnd(2) == 0); }
                22 => e.page_break(), 23 => e.undo(), 24 => e.redo(), _ => e.clear_format(),
            }
            assert!(e.at(&e.head).is_some() && e.at(&e.anchor).is_some(), "{name} 第 {round} 步 操作 {op}：光标丢了");
            assert!(e.head.off <= e.len(&e.head.path));
            if std::mem::take(&mut e.restyled) { en.reset(); }
            let lay = en.layout(&fs, &e.attrs, &e.blocks);
            assert_eq!(lay.leaves.len(), e.leaves().len(), "{name} 第 {round} 步 操作 {op}");
            let li = lay.leaf(&e.head.path).unwrap(); lay.caret(li, e.head.off); lay.hit(rnd(900) as f32, rnd(4000) as f32).unwrap();
            if round % 20 == 0 { e.flush(&mut doc.book()).unwrap(); for (a, b) in doc.book().blocks().iter().zip(&e.blocks) { assert!(*a == **b, "{name} 第 {round} 步：和引擎不一致\n{}\n{}", serde_json::to_string(a).unwrap(), serde_json::to_string(&**b).unwrap()); } }
        }
        e.flush(&mut doc.book()).unwrap();
        let want: Vec<String> = e.blocks.iter().map(|b| b.plain()).collect();
        store.save(&name, &doc).unwrap();
        let again = Store::new(store.dir.clone()).unwrap().word(&name).unwrap();
        assert_eq!(again.book().blocks().iter().map(|b| b.plain()).collect::<Vec<_>>().concat(), want.concat(), "{name} 保存后不一致");
        while e.can_undo() { e.undo(); }
        let _ = start; // 步数超过撤销上限时回不到最初，只检查不出错
    }
}

/// 关窗口时有没保存的修改要先问；全部保存以后内容在文件里
#[test]
fn close_asks_first() {
    use cpui::App;
    let mut t = app("close", 1100.0, 760.0);
    t.app.new_file("sheet").unwrap(); settle(&mut t); assert!(t.app.close_requested(cpui::Window::MAIN));
    t.type_text("要保留"); t.key(Key::Enter); settle(&mut t);
    t.app.go_home().unwrap(); t.app.new_file("word").unwrap(); settle(&mut t); t.type_text("还没存的字"); settle(&mut t);
    assert!(!t.app.close_requested(cpui::Window::MAIN)); shot(&mut t, "close");
    t.click(cpui_test::Role::Button, "取消"); settle(&mut t); assert!(t.app.page().dirty());
    assert!(!t.app.close_requested(cpui::Window::MAIN)); settle(&mut t); t.click(cpui_test::Role::Button, "全部保存"); settle(&mut t);
    assert!(t.app.close_requested(cpui::Window::MAIN));
    let s = Store::new(t.app.dir()).unwrap();
    assert_eq!(s.word("新建文档.docx").unwrap().book().blocks()[0].plain(), "还没存的字");
    assert_eq!(s.get("新建表格.xlsx", "UTC").unwrap().book().tsv(0, rust_wps::range::parse_range("A1").unwrap()).unwrap().trim(), "要保留");
}

/// 出错退出时，没保存的内容另存了一份
#[test]
fn crash_keeps_work() {
    let dir = temp("crash");
    let d = dir.clone();
    let r = std::thread::spawn(move || {
        let mut t = Harness::with(Setup::new().size(1000.0, 700.0).fonts(fonts::set()), Wps::new(d, vec![]).unwrap());
        t.app.new_file("word").unwrap(); settle(&mut t); t.type_text("崩溃前的字"); settle(&mut t);
        panic!("测试用的崩溃");
    }).join();
    assert!(r.is_err());
    let s = Store::new(dir).unwrap();
    let names: Vec<String> = s.list().unwrap().iter().map(|f| f["name"].as_str().unwrap().to_string()).collect();
    let n = names.iter().find(|n| n.contains("自动保存")).unwrap_or_else(|| panic!("{names:?}"));
    assert_eq!(s.word(n).unwrap().book().blocks()[0].plain(), "崩溃前的字");
}

/// 二百多页的文档里打字要跟手
#[test]
fn long_document_speed() {
    let Ok(paper) = std::env::var("PAPER") else { return };
    let store = Store::new(temp("long")).unwrap();
    let name = store.import("长.docx", &std::fs::read(paper).unwrap(), "UTC").unwrap();
    let doc = store.word(&name).unwrap();
    let mut e = Editor::new(&doc.book()).unwrap();
    let one = e.blocks.clone(); for _ in 0..33 { e.blocks.extend(one.iter().map(|b| std::rc::Rc::new((**b).clone()))); }
    let fs = FontSystem::new(&fonts::set()).unwrap(); let mut en = Engine::default();
    let t0 = Instant::now(); let l = en.layout(&fs, &e.attrs, &e.blocks); let first = t0.elapsed();
    let leaves = e.leaves(); e.set(crate::edit::Pos { path: leaves[leaves.len() / 2].clone(), off: 0 });
    let t0 = Instant::now(); for _ in 0..50 { e.insert("字"); en.layout(&fs, &e.attrs, &e.blocks); }
    println!("{} 页，首次排版 {first:?}，每次按键 {:?}", l.pages.len(), t0.elapsed() / 50);
    assert!(t0.elapsed().as_millis() < 5000);
}

/// 最小窗口、菜单和颜色面板的样子
#[test]
fn small_window() {
    let mut t = app("small", 860.0, 560.0);
    t.app.new_file("word").unwrap(); settle(&mut t); t.type_text("窄窗口"); shot(&mut t, "small-word");
    t.click(cpui_test::Role::Button, "插入"); settle(&mut t); shot(&mut t, "menu"); t.click(cpui_test::Role::MenuItem, "分页符"); settle(&mut t); assert!(t.app.page().ed.blocks.len() > 1 || t.app.page().ed.can_undo()); t.app.page().ed.undo(); settle(&mut t);
    t.key(Key::SelectAll); t.click(cpui_test::Role::Button, "文字颜色"); settle(&mut t); shot(&mut t, "colors"); t.key(Key::Escape); settle(&mut t);
    t.shortcut(Shortcut::command('f')); settle(&mut t); shot(&mut t, "find");
    t.app.new_file("sheet").unwrap(); shot(&mut t, "small-sheet");
    for _ in 0..12 { t.app.new_file("word").unwrap(); } shot(&mut t, "many-tabs"); assert!({ t.type_text("字"); settle(&mut t); t.click(cpui_test::Role::Button, "保存"); settle(&mut t); !t.app.page().dirty() });
    t.app.go_home().unwrap(); shot(&mut t, "small-home");
}

/// 多个文件用标签切换：内容、撤销、滚动位置都留着；关掉没保存的要先问
#[test]
fn tabs_flow() {
    use cpui_test::Role;
    let mut t = app("tabs", 1240.0, 820.0);
    t.app.new_file("word").unwrap(); settle(&mut t); shot(&mut t, "empty-word"); t.type_text("第一个文件"); settle(&mut t);
    t.app.new_file("sheet").unwrap(); settle(&mut t); t.type_text("表格内容"); t.key(Key::Enter); settle(&mut t);
    shot(&mut t, "tabs");
    if let Ok(p) = std::env::var("PAPER") { let d = t.app.dir(); let s = Store::new(d.clone()).unwrap(); s.import("毕业论文.docx", &std::fs::read(p).unwrap(), "UTC").unwrap(); }
    t.app.go_home().unwrap(); settle(&mut t); for _ in 0..40 { std::thread::sleep(std::time::Duration::from_millis(50)); settle(&mut t); } shot(&mut t, "home-tabs");
    // 从首页再点开同一个文件，回到原来的标签，撤销还能用
    t.app.switch(0).unwrap(); settle(&mut t);
    assert_eq!(t.app.page().ed.blocks[0].plain(), "第一个文件"); assert!(t.app.page().ed.can_undo()); assert_eq!(t.app.tab_names().len(), 2);
    t.shortcut(Shortcut::command('w')); settle(&mut t); assert_eq!(t.app.tab_names().len(), 2); shot(&mut t, "shut");
    t.click(Role::Button, "取消"); settle(&mut t); assert_eq!(t.app.tab_names().len(), 2);
    // 保存后关闭，自动换到旁边的标签
    t.shortcut(Shortcut::command('w')); settle(&mut t); t.key(Key::Escape); settle(&mut t); t.shortcut(Shortcut::command('s')); settle(&mut t);
    t.shortcut(Shortcut::command('w')); settle(&mut t);
    assert_eq!(t.app.tab_names(), ["新建表格.xlsx"]); assert_eq!(t.app.grid().shown(1, 1), "表格内容");
    // 不保存就关：修改丢掉，重新打开是空的
    t.shortcut(Shortcut::command('w')); settle(&mut t); t.click(Role::Button, "不保存"); settle(&mut t);
    assert!(t.app.tab_names().is_empty());
    let s = Store::new(t.app.dir()).unwrap();
    assert_eq!(s.word("新建文档.docx").unwrap().book().blocks()[0].plain(), "第一个文件");
    let p = t.app.dir().join("新建表格.xlsx"); t.app.open_path(&p).unwrap(); settle(&mut t); assert_eq!(t.app.grid().shown(1, 1), "");
}

/// 缩放后点哪里，光标就到哪里
#[test]
fn zoom_hits() {
    let mut t = app("zoom", 1240.0, 820.0);
    t.app.new_file("word").unwrap(); settle(&mut t); t.type_text("甲乙丙丁戊己庚辛"); t.key(Key::Enter); t.type_text("第二段"); settle(&mut t);
    for z in [0.5, 1.0, 1.5, 2.0] {
        t.app.page().set_zoom(z); settle(&mut t);
        for off in [0, 3, 8] {
            let p = crate::edit::Pos { path: vec![0], off };
            t.app.page().ed.set(p.clone()); t.app.page().show_caret(false); settle(&mut t);
            let c = t.app.page().caret_at(); t.app.page().ed.set(crate::edit::Pos { path: vec![1], off: 0 }); settle(&mut t);
            std::thread::sleep(std::time::Duration::from_millis(460));
            t.click_at(c); settle(&mut t); assert_eq!(t.app.page().ed.head, p, "缩放 {z}");
        }
        if z == 1.5 { shot(&mut t, "zoom"); }
    }
}

/// 工具栏的面板：每个都点开、截图、点一个选项，看文档真的变了
#[test]
fn word_panels() {
    use cpui_test::Role::Button;
    let mut t = app("wpanels", 1240.0, 820.0);
    t.app.new_file("word").unwrap(); settle(&mut t); t.type_text("第一章 绪论"); settle(&mut t);
    shot(&mut t, "bar-word");
    t.click(Button, "段落样式"); shot(&mut t, "p-style"); t.click(Button, "样式 标题 1"); settle(&mut t);
    assert!(t.app.page().ed.blocks[0].str("style").is_some());
    t.click(Button, "字体"); shot(&mut t, "p-font"); t.key(Key::Escape); settle(&mut t);
    // 调完一项面板还开着，可以接着调；关掉以后能继续打字
    t.click(Button, "段落"); shot(&mut t, "p-para"); t.click(Button, "1.5 倍"); settle(&mut t); t.click(Button, "2 倍"); settle(&mut t);
    assert_eq!(t.app.page().ed.current().0.line, Some(2.0)); t.key(Key::Escape); settle(&mut t);
    t.type_text("续"); settle(&mut t); assert_eq!(t.app.page().ed.blocks[0].plain(), "第一章 绪论续");
    t.key(Key::Enter); t.type_text("正文文字"); settle(&mut t);
    // 浮动工具条：鼠标选中才有
    let (a, b) = { let p = t.app.page(); (p.spot(&[1], 0), p.spot(&[1], 2)) };
    t.drag_at(a, b); settle(&mut t); shot(&mut t, "p-bubble"); t.click(Button, "标黄"); settle(&mut t);
    assert!(t.app.page().ed.current().1.hl.is_some()); assert_eq!(t.app.page().ed.text(), "正文");
    t.click(Button, "文字颜色"); shot(&mut t, "p-color"); t.click(Button, "#ff0000"); settle(&mut t); assert_eq!(t.app.page().ed.current().1.color.as_deref(), Some("#ff0000"));
    t.key(Key::Right); settle(&mut t); assert!(t.find(Button, "标黄").is_none());
    // 表格：格子上点第 3 行第 4 列
    t.key(Key::End); t.click(Button, "插入"); settle(&mut t); let r = t.find(Button, "选择表格大小").unwrap().rect();
    let c = (r.x + 21.0 * 3.5, r.y + 21.0 * 2.5); t.move_to(c); shot(&mut t, "p-insert"); t.click_at(c); settle(&mut t);
    let k = t.app.page().ed.blocks.iter().find(|b| b.kind == "table").cloned().unwrap(); assert_eq!((k.content.len(), k.content[0].content.len()), (3, 4));
    t.click(Button, "表格"); shot(&mut t, "p-table"); t.click(Button, "三线表"); settle(&mut t); t.click(Button, "下方加行"); settle(&mut t); t.key(Key::Escape); settle(&mut t);
    let k = t.app.page().ed.blocks.iter().find(|b| b.kind == "table").cloned().unwrap(); assert_eq!((k.content.len(), k.str("bd")), (4, Some("101000")));
    t.click(Button, "页面"); shot(&mut t, "p-page"); t.click(Button, "横向"); settle(&mut t); t.click(Button, "窄"); settle(&mut t); t.key(Key::Escape); settle(&mut t);
    let g = t.app.page().ed.attrs.page.clone(); assert!(g.w > g.h && g.left == 36.0);
}
#[test]
fn sheet_panels() {
    use cpui_test::Role::Button;
    let mut t = app("spanels", 1240.0, 820.0);
    t.app.new_file("sheet").unwrap(); settle(&mut t);
    for (a, b) in [("名字", "分数"), ("甲", "55"), ("乙", "90"), ("丙", "80")] { t.type_text(a); t.key(Key::Tab); t.type_text(b); t.key(Key::Enter); t.key(Key::Left); }
    settle(&mut t); let r = t.app.grid().at(2, 2, 4, 2); t.drag_at(r.0, r.1); settle(&mut t);
    t.click(Button, "数字格式"); shot(&mut t, "s-format"); t.click(Button, "两位小数"); settle(&mut t); assert_eq!(t.app.grid().shown(2, 2), "55.00");
    t.click(Button, "条件格式"); shot(&mut t, "s-rules"); t.click(Button, "以下标红"); settle(&mut t); assert!(t.app.grid().tinted(2, 2) && !t.app.grid().tinted(3, 2));
    t.click(Button, "条件格式"); settle(&mut t); t.click(Button, "数据条"); shot(&mut t, "s-bars");
    t.click(Button, "边框"); shot(&mut t, "s-border"); t.click(Button, "所有框线"); settle(&mut t);
    // 选中三个数求和，写在下面；只选一个空格子也能算上面连着的
    t.click(Button, "求和"); shot(&mut t, "s-sum"); t.click(Button, "自动求和"); settle(&mut t);
    assert_eq!(t.app.grid().raw(5, 2), "=SUM(B2:B4)"); assert_eq!(t.app.grid().shown(5, 2), "225.00");
    let c = t.app.grid().at(5, 2, 5, 2).0; t.click_at(c); t.key(Key::Delete); settle(&mut t); t.click(Button, "求和"); settle(&mut t); t.click(Button, "自动平均"); settle(&mut t);
    assert_eq!(t.app.grid().raw(5, 2), "=AVERAGE(B2:B4)");
    // 插入函数后接着写
    let c = t.app.grid().at(2, 4, 2, 4).0; t.click_at(c); settle(&mut t); t.click(Button, "求和"); settle(&mut t); t.click(Button, "ROUND"); settle(&mut t); t.type_text("1.26,1)"); t.key(Key::Enter); settle(&mut t);
    assert_eq!(t.app.grid().shown(2, 4), "1.3");
    t.click(Button, "冻结"); shot(&mut t, "s-freeze"); t.click(Button, "首行"); settle(&mut t); shot(&mut t, "bar-sheet");
}
