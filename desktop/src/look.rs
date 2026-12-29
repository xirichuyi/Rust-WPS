//! 配色和小控件。蓝黑墨水写字，朱笔批改：朱红只用在 AI 上。
use cpui::{Button, ButtonVariant, Color, Element, IconName, Rect, Theme, Ui};

pub const WHITE: Color = Color::hex(0xffffff);
pub const INK: Color = Color::hex(0x17263c);
pub const INK_2: Color = Color::hex(0x24374f);
pub const TEXT: Color = Color::hex(0x1a2433);
pub const MUTED: Color = Color::hex(0x5d6879);
pub const LINE: Color = Color::hex(0xdde3ec);
pub const GRID: Color = Color::hex(0xe4e8ef);
pub const BG: Color = Color::hex(0xf4f6f9);
pub const DESK: Color = Color::hex(0xe1e6ee);
pub const BLUE: Color = Color::hex(0x2a54a5);
pub const TINT: Color = Color::hex(0xe8eef9);
pub const RED: Color = Color::hex(0xc8402a);
pub const RED_DOT: Color = Color::hex(0xe2563d);
pub const GREEN: Color = Color::hex(0x1f7a55);

pub fn theme() -> Theme {
    let mut t = Theme::light().with_accent(BLUE).with_radius(6).with_font_size(13.5);
    t.background = WHITE;
    t.surface = WHITE;
    t.foreground = TEXT;
    t.muted = BG;
    t.muted_foreground = MUTED;
    t.border = LINE;
    t.border_strong = Color::hex(0xc5cedb);
    t.secondary = TINT;
    t.secondary_foreground = BLUE;
    t.success = GREEN;
    t.selection = BLUE.alpha(0.2);
    t.control_height = 32.0;
    t.control_height_sm = 28.0;
    t
}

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
    0x00b050, 0x1f7a55, 0x00b0f0, 0x2a54a5, 0x7030a0, 0xfbe5d6, 0xfff2cc, 0xe2f0d9, 0xdeebf7, 0xe4dfec,
];
/// 颜色按钮：点开是一排常用色。返回选中的颜色，空字符串表示恢复自动
pub fn colors(ui: &mut Ui<'_>, text: &str, now: Option<Color>, tip: &str) -> Option<String> {
    let mut pick = None;
    let mut trigger = None;
    ui.column().items_center().children(|ui| {
        trigger = Some(word(ui, text, tip, false).aria_label(tip).response());
        ui.row().w(16).h(3).offset(0, -4).bg(now.unwrap_or(Color::hex(0xc5cedb))).children(|_| {});
    });
    let trigger = trigger?;
    ui.key(tip, |ui| ui.popover(&trigger).w(188).children(|ui| {
        ui.column().w_fill().gap(6).children(|ui| {
            for (r, row) in SWATCHES.chunks(5).enumerate() {
                ui.key(r, |ui| ui.row().gap(6).children(|ui| for c in row {
                    let r = ui.key(*c, |ui| ui.canvas(28, 22).aria_label(format_args!("#{c:06x}")).paint(|p| {
                        let (w, h) = p.size();
                        p.rounded(Rect::new(0.0, 0.0, w, h), 4.0, Color::hex(0xc5cedb));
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

/// 深色标题栏里用的主题
pub fn on_ink() -> Theme {
    let mut t = theme();
    t.background = INK;
    t.surface = INK_2;
    t.foreground = Color::hex(0xeef2f8);
    t.muted = INK_2;
    t.muted_foreground = Color::hex(0x9fb0c7);
    t.border = Color::hex(0x3a4f6b);
    t.secondary = INK_2;
    t.secondary_foreground = WHITE;
    t
}
