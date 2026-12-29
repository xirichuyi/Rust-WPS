//! 文档里用到的字体。cpui 的字体表在启动时定好，这里把常见中文字体和各系统上的替代字体排好。
use cpui::{FontKind, FontSet, FontSpec, FontStack};

/// (名字, 是不是中文字体, 依次尝试的字体)
pub const FAMILIES: [(&str, bool, &[&str]); 14] = [
    ("宋体", true, &["SimSun", "Songti SC", "STSong", "Noto Serif CJK SC", "Source Han Serif SC"]),
    ("黑体", true, &["SimHei", "Heiti SC", "STHeiti", "Noto Sans CJK SC", "Source Han Sans SC"]),
    ("楷体", true, &["KaiTi", "STKaiti", "Kaiti SC", "AR PL UKai CN", "Noto Serif CJK SC"]),
    ("仿宋", true, &["FangSong", "STFangsong", "Noto Serif CJK SC"]),
    ("微软雅黑", true, &["Microsoft YaHei", "PingFang SC", "Noto Sans CJK SC"]),
    ("等线", true, &["DengXian", "PingFang SC", "Noto Sans CJK SC"]),
    ("方正小标宋简体", true, &["方正小标宋简体", "FZXiaoBiaoSong-B05S", "SimSun", "Songti SC", "Noto Serif CJK SC"]),
    ("Times New Roman", false, &["Times New Roman", "Liberation Serif", "Nimbus Roman", "SimSun", "Songti SC", "Noto Serif CJK SC"]),
    ("Arial", false, &["Arial", "Liberation Sans", "Helvetica", "SimHei", "Heiti SC", "Noto Sans CJK SC"]),
    ("Calibri", false, &["Calibri", "Carlito", "Arial", "Liberation Sans", "Noto Sans CJK SC"]),
    ("Cambria", false, &["Cambria", "Caladea", "Times New Roman", "Liberation Serif", "Noto Serif CJK SC"]),
    ("Courier New", false, &["Courier New", "Liberation Mono", "Menlo", "Noto Sans Mono CJK SC"]),
    ("Georgia", false, &["Georgia", "DejaVu Serif", "Times New Roman", "Noto Serif CJK SC"]),
    ("Verdana", false, &["Verdana", "DejaVu Sans", "Arial", "Noto Sans CJK SC"]),
];
pub const SONG: u8 = 0;
const TIMES: u8 = 7;
/// cpui 最多认 8 组字体（FontSet::MAX_STACKS），超出的会变成界面字体，所以相近的字体共用一组
const STACKS: [u8; 8] = [0, 1, 2, 3, 4, 7, 8, 11];
const USES: [u8; 14] = [0, 1, 2, 3, 4, 4, 0, 5, 6, 6, 5, 7, 5, 6];

pub fn set() -> FontSet {
    let names = |l: &[&str]| l.iter().map(|n| FontSpec::Name((*n).into())).collect::<Vec<_>>();
    let mut set = FontSet::default();
    // Linux 上找不到的名字会被系统换成别的字体，所以只列本系统有的
    let mut ui = names(if cfg!(target_os = "macos") { &["PingFang SC"] } else if cfg!(windows) { &["Microsoft YaHei UI", "Microsoft YaHei"] } else { &["Noto Sans CJK SC", "Source Han Sans SC"] });
    ui.append(&mut set.ui);
    set.ui = ui;
    set.stacks = STACKS.iter().map(|i| FontStack::proportional(names(FAMILIES[*i as usize].2))).collect();
    set.cjk_language = Some("zh-CN".into());
    set
}

pub fn kind(i: u8) -> FontKind {
    FontKind::Custom(USES.get(i as usize).copied().unwrap_or(0))
}

/// 文档写的字体名对应到表里的哪一个；不认识的按宋体或 Times 显示，保存时名字不变。
pub fn index(name: &str, cjk: bool) -> u8 {
    let n = name.trim_end_matches("_GB2312");
    let alias = match n {
        "SimSun" | "NSimSun" | "新宋体" | "华文宋体" | "STSong" | "Songti SC" => "宋体",
        "SimHei" | "华文黑体" | "STHeiti" | "Heiti SC" => "黑体",
        "KaiTi" | "华文楷体" | "STKaiti" | "Kaiti SC" => "楷体",
        "FangSong" | "华文仿宋" | "STFangsong" => "仿宋",
        "Microsoft YaHei" | "微软雅黑 Light" => "微软雅黑",
        "DengXian" | "等线 Light" => "等线",
        "Helvetica" => "Arial",
        _ => n,
    };
    FAMILIES.iter().position(|f| f.0.eq_ignore_ascii_case(alias)).map_or(if cjk { SONG } else { TIMES }, |i| i as u8)
}
