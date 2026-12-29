#![cfg_attr(windows, windows_subsystem = "windows")]
//! Rust WPS 桌面客户端。界面用 cpui 直接画在窗口上，不带浏览器；表格引擎、docx 读写和 AI 与网页版是同一份代码。
mod app;
mod doc;
mod edit;
mod fonts;
mod kit;
mod layout;
mod look;
mod sheet;
#[cfg(test)]
mod tests;
mod textedit;
mod thumbs;

use std::path::PathBuf;

use cpui::Options;

const USAGE: &str = "用法：wps [文件] [--dir 文件夹]\n\n  文件          直接打开这个 docx、xlsx 或 csv\n  --dir 文件夹  “我的文件”放在哪里，默认是“文档/Rust WPS”";

fn main() {
    if let Err(e) = start() {
        eprintln!("{e}");
        std::process::exit(1);
    }
}
fn start() -> Result<(), String> {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from).unwrap_or_default();
    let mut dir = home.join("Documents").join("Rust WPS");
    let mut files = vec![];
    let mut args = std::env::args_os().skip(1);
    while let Some(a) = args.next() {
        match a.to_str() {
            Some("--dir") => dir = args.next().ok_or("--dir 后面缺少文件夹")?.into(),
            Some("-h" | "--help") => { println!("{USAGE}"); return Ok(()); }
            Some(s) if s.starts_with("--") => return Err(format!("不认识的参数 {s}\n\n{USAGE}")),
            _ => files.push(PathBuf::from(a)),
        }
    }
    let app = app::Wps::new(dir, files)?;
    let options = Options::new("Rust WPS").size(1240, 820).min_size(860, 560).theme(look::theme()).fonts(fonts::set()).app_id("rust-wps").integrated_title_bar(true);
    cpui::run(options, app).map_err(|e| format!("打不开窗口：{e}"))
}
