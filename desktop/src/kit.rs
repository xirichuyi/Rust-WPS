//! 办公软件专用的控件。cpui 只有通用控件，这里补上能看见效果的那些：
//! 样式和字体按真实样子显示，表格拖格子选大小，边框、页边距、行距、条件格式都画成小图。
use cpui::accesskit::Role;
use cpui::{Color, Font, FontWeight, IconName, Key, Painter, Rect, Response, Ui};
use rust_wps::word::model::{DocAttrs, Run};

use crate::fonts::{self, FAMILIES};
use crate::look::*;

/// cpui 图标库里没有的图标
#[derive(Clone, Copy, PartialEq)]
pub enum Glyph { Merge, Wrap, Borders, Spacing, Asc, Desc, Rules }

fn glyph(p: &mut Painter<'_>, g: Glyph, x: f32, y: f32, c: Color) {
    let mut l = |a: (f32, f32), b: (f32, f32)| p.line((x + a.0, y + a.1), (x + b.0, y + b.1), 1.4, c);
    let frame = [((1.5, 2.5), (14.5, 2.5)), ((14.5, 2.5), (14.5, 13.5)), ((14.5, 13.5), (1.5, 13.5)), ((1.5, 13.5), (1.5, 2.5))];
    match g {
        Glyph::Merge => {
            for (a, b) in frame { l(a, b); }
            for (a, b) in [((4.0, 8.0), (7.0, 8.0)), ((12.0, 8.0), (9.0, 8.0)), ((5.2, 6.2), (7.0, 8.0)), ((5.2, 9.8), (7.0, 8.0)), ((10.8, 6.2), (9.0, 8.0)), ((10.8, 9.8), (9.0, 8.0))] { l(a, b); }
        }
        Glyph::Wrap => for (a, b) in [((2.0, 3.5), (14.0, 3.5)), ((2.0, 8.0), (12.0, 8.0)), ((12.0, 8.0), (13.8, 9.4)), ((13.8, 9.4), (13.8, 11.0)), ((13.8, 11.0), (12.0, 12.4)), ((12.0, 12.4), (8.5, 12.4)), ((10.3, 10.6), (8.5, 12.4)), ((10.3, 14.2), (8.5, 12.4)), ((2.0, 12.4), (5.5, 12.4))] { l(a, b); },
        Glyph::Borders => { for (a, b) in frame { l(a, b); } l((8.0, 2.5), (8.0, 13.5)); l((1.5, 8.0), (14.5, 8.0)); }
        Glyph::Spacing => for (a, b) in [((3.5, 2.5), (3.5, 13.5)), ((1.7, 4.3), (3.5, 2.5)), ((5.3, 4.3), (3.5, 2.5)), ((1.7, 11.7), (3.5, 13.5)), ((5.3, 11.7), (3.5, 13.5)), ((8.0, 3.5), (14.5, 3.5)), ((8.0, 8.0), (14.5, 8.0)), ((8.0, 12.5), (14.5, 12.5))] { l(a, b); },
        Glyph::Asc | Glyph::Desc => {
            for (a, b) in [((3.5, 2.5), (3.5, 13.5)), ((1.5, 11.5), (3.5, 13.5)), ((5.5, 11.5), (3.5, 13.5))] { l(a, b); }
            for i in 0..4 { let w = if g == Glyph::Asc { 2.0 + i as f32 * 1.7 } else { 7.1 - i as f32 * 1.7 }; l((8.0, 3.2 + i as f32 * 3.3), (8.0 + w, 3.2 + i as f32 * 3.3)); }
        }
        Glyph::Rules => {
            for (a, b) in frame { l(a, b); }
            for (i, w) in [8.0, 4.5, 10.0].into_iter().enumerate() { p.rect(Rect::new(x + 3.0, y + 4.4 + i as f32 * 2.9, w, 1.7), c); }
        }
    }
}

/// 所有画出来的按钮共用的底：点击、键盘、朗读名字
fn plate(ui: &mut Ui<'_>, name: &str, (w, h): (f32, f32), draw: impl FnOnce(&mut Painter<'_>)) -> (Response, bool) {
    let r = ui.canvas(w, h).keys(&[Key::Enter, Key::Space]).aria_role(Role::Button).aria_label(name).rounded(8).paint(draw);
    if r.hovered() { ui.set_cursor(cpui::CursorIcon::Pointer); }
    let go = r.clicked() || ui.key_pressed_on(&r, Key::Enter) || ui.key_pressed_on(&r, Key::Space);
    (r, go)
}
/// 工具栏图标按钮，图标是自己画的。menu 表示点开有东西，右边带小箭头
pub fn pad(ui: &mut Ui<'_>, g: Glyph, tip: &str, on: bool, menu: bool) -> (Response, bool) {
    let w = if menu { 42.0 } else { 30.0 };
    let r = plate(ui, tip.split('：').next().unwrap_or(tip), (w, 30.0), |p| {
        if on || p.response().hovered() { let c = p.theme().secondary; p.rounded(Rect::new(0.0, 0.0, w, 30.0), 8.0, c); }
        glyph(p, g, 7.0, 7.0, TEXT);
        if menu { p.icon(IconName::ChevronDown, Rect::new(26.0, 9.0, 12.0, 12.0), MUTED); }
    });
    ui.tooltip_with(&r.0, tip);
    r
}
/// 面板里的小图：上面画效果，下面写名字。返回有没有点
pub fn tile(ui: &mut Ui<'_>, name: &str, (w, h): (f32, f32), on: bool, draw: impl FnOnce(&mut Painter<'_>, Rect)) -> bool {
    let full = h + 20.0;
    plate(ui, name, (w, full), |p| {
        let (accent, hover) = (p.theme().accent, p.response().hovered());
        let edge = if on { accent } else if hover { MUTED } else { LINE };
        p.rounded(Rect::new(0.0, 0.0, w, h), 8.0, edge);
        let k = if on { 2.0 } else { 1.0 };
        p.rounded(Rect::new(k, k, w - k * 2.0, h - k * 2.0), 8.0 - k, if hover && !on { BG } else { WHITE });
        draw(p, Rect::new(0.0, 0.0, w, h));
        let f = Font::ui(12.0);
        let x = (w - p.measure(f, name)) / 2.0;
        p.text(f, (x.max(0.0), h + 3.0), name, if on { accent } else { MUTED });
    }).1
}
pub fn caption(ui: &mut Ui<'_>, t: &str) { ui.text(t).text_sm().muted(); }

fn ink(c: Option<&str>) -> Color { crate::layout::color(c).unwrap_or(TEXT) }
fn face(r: &Run, text: &str, max: f32) -> Font {
    let cjk = text.chars().any(crate::layout::is_cjk);
    let name = if cjk { r.ea.as_deref().unwrap_or("宋体") } else { r.ascii.as_deref().or(r.ea.as_deref()).unwrap_or("Times New Roman") };
    let f = Font::new(fonts::kind(fonts::index(name, cjk)), (r.size.unwrap_or(10.5) as f32 * 1.25).clamp(12.0, max));
    let f = if r.b == Some(true) { f.weight(FontWeight::BOLD) } else { f };
    if r.i == Some(true) { f.italic() } else { f }
}
/// 宋体和 Times 的字身比黑体靠上，往下挪一点才居中
fn drop_of(f: Font) -> f32 { if [0, 2, 3, 7].iter().any(|i| f.kind == fonts::kind(*i)) { f.size * 0.16 } else { 0.0 } }
/// 放不下就截短
fn fit(p: &Painter<'_>, f: Font, t: &str, w: f32) -> String {
    if p.measure(f, t) <= w { return t.into(); }
    let mut s: String = t.into();
    while !s.is_empty() && p.measure(f, &s) + 12.0 > w { s.pop(); }
    s + "…"
}

/// 段落样式：每个名字就用那个样式的字体、字号、颜色写出来
pub fn styles(ui: &mut Ui<'_>, attrs: &DocAttrs, now: &str, list: &[(String, String)]) -> Option<String> {
    let name = list.iter().find(|s| s.0 == now).map_or("正文", |s| s.1.as_str());
    let t = drop(ui, name, "段落样式", 108.0);
    let mut pick = None;
    ui.popover(&t).w(352).children(|ui| {
        ui.scroll().w_fill().max_h(356).children(|ui| {
            ui.row().w_fill().flex_wrap().gap(8).children(|ui| for (id, name) in list { ui.key(id, |ui| {
                let (_, r) = attrs.effective(Some(id));
                let on = id == now;
                let (_, go) = plate(ui, &format!("样式 {name}"), (152.0, 52.0), |p| {
                    let (accent, hover) = (p.theme().accent, p.response().hovered());
                    p.rounded(Rect::new(0.0, 0.0, 152.0, 52.0), 8.0, if on { accent } else if hover { MUTED } else { LINE });
                    let k = if on { 2.0 } else { 1.0 };
                    p.rounded(Rect::new(k, k, 152.0 - k * 2.0, 52.0 - k * 2.0), 8.0 - k, WHITE);
                    let f = face(&r, name, 23.0);
                    let s = fit(p, f, name, 130.0);
                    p.text(f, (11.0, 26.0 - f.size * 0.72 + drop_of(f)), s, ink(r.color.as_deref()));
                });
                if go { pick = Some(id.clone()); }
            }); });
        });
        if pick.is_some() { ui.close_popover(); }
    });
    pick
}
/// 带小箭头的下拉按钮，显示现在的值
pub fn drop(ui: &mut Ui<'_>, text: &str, name: &str, w: f32) -> Response {
    let (r, _) = plate(ui, name, (w, 30.0), |p| {
        let hover = p.response().hovered();
        p.rounded(Rect::new(0.0, 0.0, w, 30.0), 8.0, if hover { LINE_2 } else { LINE });
        p.rounded(Rect::new(1.0, 1.0, w - 2.0, 28.0), 7.0, WHITE);
        let f = Font::ui(13.0);
        let s = fit(p, f, text, w - 34.0);
        p.text(f, (10.0, 5.0), s, TEXT);
        p.icon(IconName::ChevronDown, Rect::new(w - 21.0, 8.5, 13.0, 13.0), MUTED);
    });
    ui.tooltip_with(&r, name);
    r
}
/// 一行选项，左边是名字，右边是例子
fn line(ui: &mut Ui<'_>, name: &str, w: f32, on: bool, f: Font, sample: &str) -> bool {
    plate(ui, name, (w, 32.0), |p| {
        let (accent, soft) = (p.theme().accent, p.theme().secondary);
        if on || p.response().hovered() { p.rounded(Rect::new(0.0, 0.0, w, 32.0), 8.0, if on { accent.alpha(0.1) } else { soft }); }
        p.text(f, (10.0, 16.0 - f.size * 0.7 + drop_of(f)), name, if on { accent } else { TEXT });
        if sample.is_empty() { return; }
        let s = Font::ui(12.5);
        let x = w - 10.0 - p.measure(s, sample);
        p.text(s, (x, 7.5), sample, MUTED);
    }).1
}
/// 字体：名字用自己的字体写。返回名字和是不是中文字体
pub fn families(ui: &mut Ui<'_>, now: &str) -> Option<(&'static str, bool)> {
    let t = drop(ui, now, "字体", 112.0);
    let mut pick = None;
    ui.popover(&t).w(270).children(|ui| {
        ui.scroll().w_fill().max_h(400).children(|ui| for cjk in [true, false] {
            ui.row().px(10).py(4).children(|ui| caption(ui, if cjk { "中文" } else { "西文" }));
            for (i, f) in FAMILIES.iter().enumerate().filter(|f| f.1.1 == cjk) {
                ui.key(f.0, |ui| if line(ui, f.0, 236.0, f.0 == now, Font::new(fonts::kind(i as u8), 15.5), "") { pick = Some((f.0, cjk)); });
            }
        });
        if pick.is_some() { ui.close_popover(); }
    });
    pick
}

/// 拖格子选表格大小。返回点下去时的行数和列数
pub fn table_size(ui: &mut Ui<'_>) -> Option<(usize, usize)> {
    const N: (usize, usize) = (8, 10);
    const S: f32 = 21.0;
    let (r, c) = ui.local("table-size", || (0usize, 0usize));
    caption(ui, &if r == 0 { "表格：移到格子上选大小".to_string() } else { format!("表格：{r} 行 {c} 列") });
    let area = ui.canvas(N.1 as f32 * S, N.0 as f32 * S).track_pointer().aria_role(Role::Button).aria_label("选择表格大小").paint(|p| {
        let accent = p.theme().accent;
        for i in 0..N.0 { for j in 0..N.1 {
            let on = i < r && j < c;
            let (x, y) = (j as f32 * S, i as f32 * S);
            p.rounded(Rect::new(x, y, S - 3.0, S - 3.0), 4.0, if on { accent } else { LINE_2 });
            p.rounded(Rect::new(x + 1.0, y + 1.0, S - 5.0, S - 5.0), 3.0, if on { mix(accent) } else { WHITE });
        } }
    });
    let b = area.rect();
    let at = ui.pointer().filter(|_| area.hovered()).map(|(x, y)| ((((y - b.y) / S) as usize).min(N.0 - 1) + 1, (((x - b.x) / S) as usize).min(N.1 - 1) + 1));
    let new = at.unwrap_or((0, 0));
    if new != (r, c) { ui.local_mut("table-size", || (0, 0), |v| *v = new); ui.request_repaint(); }
    area.clicked().then_some(at).flatten()
}
/// 强调色的浅底
fn mix(c: Color) -> Color { if c == GREEN { Color::hex(0xd5ede0) } else { Color::hex(0xdbe4fc) } }

/// 边框的小图：哪几条线是实的。上 下 左 右 横内 竖内
pub fn border(p: &mut Painter<'_>, r: Rect, on: [bool; 6]) {
    let (w, h) = (30.0, 24.0);
    let (x, y) = (r.x + (r.w - w) / 2.0, r.y + (r.h - h) / 2.0);
    let lines = [((0.0, 0.0), (w, 0.0)), ((0.0, h), (w, h)), ((0.0, 0.0), (0.0, h)), ((w, 0.0), (w, h)), ((0.0, h / 2.0), (w, h / 2.0)), ((w / 2.0, 0.0), (w / 2.0, h))];
    // 先画虚的，实线盖在上面
    for solid in [false, true] { for (i, (a, b)) in lines.iter().enumerate() { if on[i] == solid { p.line((x + a.0, y + a.1), (x + b.0, y + b.1), if solid { 2.0 } else { 1.0 }, if solid { TEXT } else { LINE_2 }); } } }
}
/// 行距的小图：几条线隔多远
pub fn leading(p: &mut Painter<'_>, r: Rect, v: f32) {
    let step = 4.2 * v + 0.6;
    let n = ((r.h - 12.0) / step) as i32 + 1;
    let y = r.y + (r.h - (n - 1) as f32 * step) / 2.0;
    for i in 0..n { p.rect(Rect::new(r.x + 10.0, y + i as f32 * step - 0.8, r.w - 20.0 - if i == n - 1 { 10.0 } else { 0.0 }, 1.6), MUTED); }
}
/// 一张小纸。m 是上下、左右边距占纸的比例
pub fn paper(p: &mut Painter<'_>, r: Rect, (w, h): (f32, f32), m: (f32, f32)) {
    let (x, y) = (r.x + (r.w - w) / 2.0, r.y + (r.h - h) / 2.0);
    p.rect(Rect::new(x, y, w, h), LINE_2);
    p.rect(Rect::new(x + 1.0, y + 1.0, w - 2.0, h - 2.0), WHITE);
    let (a, b) = (h * m.0, w * m.1);
    let (accent, mut t) = (p.theme().accent, y + a);
    while t + 1.5 < y + h - a { p.rect(Rect::new(x + b, t, w - b * 2.0, 1.5), accent.alpha(0.55)); t += 4.0; }
}
/// 冻结的小图：前几行、前几列有底色
pub fn frozen(p: &mut Painter<'_>, r: Rect, rows: i32, cols: i32) {
    let (w, h) = (36.0, 28.0);
    let (x, y) = (r.x + (r.w - w) / 2.0, r.y + (r.h - h) / 2.0);
    let accent = p.theme().accent;
    if rows > 0 { p.rect(Rect::new(x, y, w, rows as f32 * 7.0), mix(accent)); }
    if cols > 0 { p.rect(Rect::new(x, y, cols as f32 * 9.0, h), mix(accent)); }
    for i in 0..5 { p.line((x, y + i as f32 * 7.0), (x + w, y + i as f32 * 7.0), 1.0, LINE_2); p.line((x + i as f32 * 9.0, y), (x + i as f32 * 9.0, y + h), 1.0, LINE_2); }
    if rows > 0 { let t = y + rows as f32 * 7.0; p.line((x, t), (x + w, t), 2.0, accent); }
    if cols > 0 { let t = x + cols as f32 * 9.0; p.line((t, y), (t, y + h), 2.0, accent); }
}
/// 条件格式的小图：四行数字上有什么效果。每行是（条长，底色）
pub fn rule(p: &mut Painter<'_>, r: Rect, rows: [(f32, Option<u32>); 4]) {
    let (w, h) = (r.w - 24.0, 9.0);
    let y = r.y + (r.h - h * 4.0 - 3.0) / 2.0;
    for (i, (len, bg)) in rows.into_iter().enumerate() {
        let t = y + i as f32 * (h + 1.0);
        if let Some(c) = bg { p.rounded(Rect::new(r.x + 12.0, t, w * len, h), 2.0, Color::hex(c)); }
        p.rect(Rect::new(r.x + r.w - 12.0 - 14.0, t + 3.7, 11.0, 1.6), MUTED);
    }
}

/// 数字格式：（代码，名字，例子）
pub const FORMATS: [(&str, &str, &str); 12] = [
    ("general", "常规", "1234.5"), ("0", "整数", "1235"), ("0.00", "两位小数", "1234.50"), ("#,##0", "千分位", "1,235"), ("#,##0.00", "千分位两位小数", "1,234.50"), ("¥#,##0.00", "人民币", "¥1,234.50"),
    ("0%", "百分比", "12%"), ("0.0%", "百分比一位小数", "12.3%"), ("yyyy-mm-dd", "日期", "2026-01-31"), ("yyyy\"年\"m\"月\"d\"日\"", "中文日期", "2026年1月31日"), ("h:mm", "时间", "9:30"), ("@", "文本", "原样显示"),
];
pub fn number_format(ui: &mut Ui<'_>, now: &str) -> Option<&'static str> {
    let t = drop(ui, FORMATS.iter().find(|f| f.0 == now).map_or("自定义", |f| f.1), "数字格式", 116.0);
    let mut pick = None;
    ui.popover(&t).w(284).children(|ui| {
        ui.column().w_fill().children(|ui| for (k, name, eg) in FORMATS { ui.key(k, |ui| if line(ui, name, 250.0, k == now, Font::ui(13.5), eg) { pick = Some(k); }); });
        if pick.is_some() { ui.close_popover(); }
    });
    pick
}
/// 常用函数：（开头，做什么）
pub const FUNCTIONS: [(&str, &str); 9] = [
    ("IF", "按条件给两种结果"), ("SUMIF", "只加符合条件的"), ("COUNTIF", "数符合条件的有几个"), ("VLOOKUP", "到另一张表里查"), ("ROUND", "四舍五入"),
    ("RANK", "排第几名"), ("TODAY", "今天的日期"), ("LEFT", "取前几个字"), ("CONCATENATE", "把几段文字连起来"),
];
/// 自动计算。返回 (函数名, 是不是直接算出来)
pub fn sums(ui: &mut Ui<'_>) -> Option<(&'static str, bool)> {
    let t = ui.button("求和").small().ghost().icon(IconName::Sigma).icon_end(IconName::ChevronDown).tooltip("自动计算和常用函数").response();
    let mut pick = None;
    ui.popover(&t).w(306).children(|ui| {
        caption(ui, "算选中的数，结果写在旁边");
        ui.row().gap(6).py(6).children(|ui| for (n, f) in [("求和", "SUM"), ("平均", "AVERAGE"), ("计数", "COUNT"), ("最大", "MAX"), ("最小", "MIN")] {
            if ui.button(n).small().outline().aria_label(format_args!("自动{n}")).clicked() { pick = Some((f, true)); }
        });
        ui.row().pt(4).pb(2).children(|ui| caption(ui, "常用函数"));
        ui.column().children(|ui| for (f, d) in FUNCTIONS { ui.key(f, |ui| if line(ui, f, 272.0, false, Font::ui(13.0).weight(FontWeight::MEDIUM), d) { pick = Some((f, false)); }); });
        if pick.is_some() { ui.close_popover(); }
    });
    pick
}

const BASE: [u32; 10] = [0x000000, 0x44546a, 0x2b50d8, 0x0b7a4b, 0xc00000, 0xed7d31, 0xffc000, 0x00a3a3, 0x7030a0, 0xd6336c];
const PURE: [u32; 10] = [0xc00000, 0xff0000, 0xffc000, 0xffff00, 0x92d050, 0x00b050, 0x00b0f0, 0x0070c0, 0x002060, 0x7030a0];
/// 往白色或黑色靠。k 为正变浅，为负变深
fn shade(c: u32, k: f32) -> u32 {
    [16, 8, 0].into_iter().fold(0, |o, s| {
        let v = (c >> s & 255) as f32;
        let v = if k >= 0.0 { v + (255.0 - v) * k } else { v * (1.0 + k) };
        o | (v.round() as u32) << s
    })
}
/// 颜色按钮：图标下面一条是现在的颜色，点开是一整块色板。返回选中的颜色，空字符串表示恢复自动
pub fn colors(ui: &mut Ui<'_>, icon: IconName, now: Option<Color>, tip: &str) -> Option<String> {
    let mut pick = None;
    let mut trigger = None;
    ui.column().items_center().children(|ui| {
        trigger = Some(tool(ui, icon, tip, false).response());
        ui.row().w(14).h(3).rounded(1).offset(0, -5).bg(now.unwrap_or(TEXT)).children(|_| {});
    });
    let trigger = trigger?;
    ui.key(tip, |ui| ui.popover(&trigger).w(278).children(|ui| {
        ui.column().w_fill().gap(6).children(|ui| {
            if ui.button("自动").small().w_fill().outline().aria_label("恢复自动").clicked() { pick = Some(String::new()); }
            let mut swatch = |ui: &mut Ui<'_>, c: u32| {
                let on = now == Some(Color::hex(c));
                let (_, go) = plate(ui, &format!("#{c:06x}"), (21.0, 21.0), |p| {
                    let ring = on || p.response().hovered();
                    let k = if ring { 0.0 } else { 1.0 };
                    if ring { p.rounded(Rect::new(0.0, 0.0, 21.0, 21.0), 6.0, TEXT); p.rounded(Rect::new(1.5, 1.5, 18.0, 18.0), 5.0, WHITE); }
                    else { p.rounded(Rect::new(k, k, 19.0, 19.0), 5.0, LINE_2); }
                    let k = k + if ring { 3.0 } else { 0.8 };
                    p.rounded(Rect::new(k, k, 21.0 - k * 2.0, 21.0 - k * 2.0), 4.0, Color::hex(c));
                });
                if go { pick = Some(format!("#{c:06X}")); }
            };
            ui.column().gap(3).children(|ui| for (r, k) in [0.0, 0.85, 0.65, 0.4, -0.3].into_iter().enumerate() {
                ui.key(r, |ui| ui.row().gap(3).children(|ui| for (i, c) in BASE.into_iter().enumerate() {
                    // 黑色这一列是灰阶，最后一格是白
                    let c = if i == 0 { [0x000000, 0xffffff, 0xd9d9d9, 0xa6a6a6, 0x595959][r] } else { shade(c, k) };
                    ui.key(i, |ui| swatch(ui, c));
                }));
            });
            caption(ui, "标准色");
            ui.row().gap(3).children(|ui| for c in PURE { ui.key(c, |ui| swatch(ui, c)); });
        });
        if pick.is_some() { ui.close_popover(); }
    }));
    pick
}
