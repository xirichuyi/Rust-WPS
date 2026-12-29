//! 配色和小控件。想法是一张书桌：桌面有颜色，纸和工具是放在上面的白色卡片。
//! 写文档是蓝桌面，做表格是绿桌面，首页是深蓝桌面，看颜色就知道在做什么。
use cpui::{Button, ButtonVariant, Color, Container, Element, IconName, Rect, Theme, Ui};

pub const WHITE: Color = Color::hex(0xffffff);
pub const TEXT: Color = Color::hex(0x18181b);
pub const MUTED: Color = Color::hex(0x6d6d76);
pub const LINE: Color = Color::hex(0xe4e4e7);
pub const LINE_2: Color = Color::hex(0xc4c4cc);
pub const GRID: Color = Color::hex(0xe9e9eb);
pub const BG: Color = Color::hex(0xf4f4f5);
pub const BLUE: Color = Color::hex(0x2b50d8);
pub const GREEN: Color = Color::hex(0x0b7a4b);
/// 三种桌面
pub const DESK_HOME: Color = Color::hex(0x2443b8);
pub const DESK_WORD: Color = Color::hex(0xcfdbfa);
pub const DESK_SHEET: Color = Color::hex(0xc6e6d5);
const SHADE: Color = Color::hex(0x13235e);

pub fn theme() -> Theme {
    tinted(BLUE)
}
/// 同一套控件，强调色跟着桌面走
pub fn tinted(c: Color) -> Theme {
    let (hover, active) = if c == GREEN { (0x096a41, 0x075735) } else { (0x2445bd, 0x1d39a0) };
    // 工具栏的小按钮比默认的 24 高一点，好点中
    Theme { control_height_sm: 30.0, radius_sm: 8.0, radius: 10.0, radius_lg: 16.0, accent: c, accent_hover: Color::hex(hover), accent_active: Color::hex(active), ring: c, foreground: TEXT, ..Theme::light().with_font_size(14.0) }
}
/// 放在桌面上的白色卡片
pub fn card<'u, 'a>(c: Container<'u, 'a>, radius: i32) -> Container<'u, 'a> { c.bg(WHITE).rounded(radius).shadow(10, 2, SHADE.alpha(0.13)) }

/// 工具栏上的图标按钮
pub fn tool<'u, 'a>(ui: &'u mut Ui<'a>, icon: IconName, tip: &str, on: bool) -> Element<'u, 'a, Button> {
    ui.button("").icon(icon).icon_only().small().variant(if on { ButtonVariant::Secondary } else { ButtonVariant::Ghost }).aria_label(tip.split('：').next().unwrap_or(tip)).tooltip(tip)
}
/// 工具栏上的文字按钮
pub fn word<'u, 'a>(ui: &'u mut Ui<'a>, text: &str, tip: &str, on: bool) -> Element<'u, 'a, Button> {
    ui.button(text).small().variant(if on { ButtonVariant::Secondary } else { ButtonVariant::Ghost }).tooltip(tip)
}
pub fn gap(ui: &mut Ui<'_>) {
    ui.row().w(9).h(18).justify_center().children(|ui| { ui.row().w(1).h(18).bg(LINE).children(|_| {}); });
}

const SWATCHES: [u32; 20] = [
    0x000000, 0x44546a, 0x7f7f7f, 0xbfbfbf, 0xffffff, 0xc00000, 0xff0000, 0xed7d31, 0xffc000, 0xffff00,
    0x00b050, 0x1f7a55, 0x00b0f0, 0x2563eb, 0x7030a0, 0xfbe5d6, 0xfff2cc, 0xe2f0d9, 0xdeebf7, 0xe4dfec,
];
/// 颜色按钮：图标下面一条当前颜色，点开是一排常用色。返回选中的颜色，空字符串表示恢复自动
pub fn colors(ui: &mut Ui<'_>, icon: IconName, now: Option<Color>, tip: &str) -> Option<String> {
    let mut pick = None;
    let mut trigger = None;
    ui.column().items_center().children(|ui| {
        trigger = Some(tool(ui, icon, tip, false).response());
        ui.row().w(14).h(3).rounded(1).offset(0, -5).bg(now.unwrap_or(TEXT)).children(|_| {});
    });
    let trigger = trigger?;
    ui.key(tip, |ui| ui.popover(&trigger).w(188).children(|ui| {
        ui.column().w_fill().gap(6).children(|ui| {
            for (r, row) in SWATCHES.chunks(5).enumerate() {
                ui.key(r, |ui| ui.row().gap(6).children(|ui| for c in row {
                    let r = ui.key(*c, |ui| ui.canvas(28, 22).aria_label(format_args!("#{c:06x}")).paint(|p| {
                        let (w, h) = p.size();
                        p.rounded(Rect::new(0.0, 0.0, w, h), 4.0, Color::hex(0xc4c4cc));
                        p.rounded(Rect::new(1.0, 1.0, w - 2.0, h - 2.0), 3.0, Color::hex(*c));
                    }));
                    if r.clicked() { pick = Some(format!("#{c:06X}")); }
                }));
            }
            if ui.button("恢复自动").ghost().small().clicked() { pick = Some(String::new()); }
        });
        if pick.is_some() { ui.close_popover(); }
    }));
    pick
}
