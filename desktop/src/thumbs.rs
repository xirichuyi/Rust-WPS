//! 首页的缩略图。在后台线程里用同一套排版和绘制代码，把每个文件的第一页画成小图。
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};

use cpui::{App, Bitmap, Context, Frame, Offscreen, Rect, Sizing, Ui};
use rust_wps::store::{Store, is_word};

use crate::{doc::Page, fonts, look, sheet::Sheet};

/// 纸和表格在首页上的大小
pub const WORD: (f32, f32) = (142.0, 188.0);
pub const SHEET: (f32, f32) = (168.0, 126.0);
/// 太大的文件不画，免得占着后台半天
const LIMIT: u64 = 8 * 1024 * 1024;
const COUNT: usize = 24;

type Key = (PathBuf, u64);
#[derive(Default)]
pub struct Thumbs {
    done: HashMap<Key, Bitmap>,
    asked: HashSet<Key>,
    rx: Option<Receiver<(Key, Bitmap)>>,
}
impl Thumbs {
    pub fn get(&self, path: &std::path::Path, modified: u64) -> Option<&Bitmap> { self.done.get(&(path.to_path_buf(), modified)) }
    /// 补画还没有的，丢掉已经过时的。files 是（路径，修改时间，大小），新的在前
    pub fn want(&mut self, files: Vec<(PathBuf, u64, u64)>, ui: &Ui<'_>) {
        if let Some(rx) = &self.rx {
            loop {
                match rx.try_recv() {
                    Ok((k, b)) => { self.done.insert(k, b); }
                    Err(std::sync::mpsc::TryRecvError::Empty) => return,
                    Err(_) => break,
                }
            }
        }
        self.rx = None;
        let keys: Vec<Key> = files.into_iter().filter(|f| f.2 < LIMIT).take(COUNT).map(|f| (f.0, f.1)).collect();
        self.done.retain(|k, _| keys.contains(k));
        self.asked.retain(|k| keys.contains(k));
        let todo: Vec<Key> = keys.into_iter().filter(|k| self.asked.insert(k.clone())).collect();
        if todo.is_empty() { return; }
        let (tx, rx) = channel();
        let (waker, scale) = (ui.waker(), ui.scale_factor());
        self.rx = Some(rx);
        std::thread::spawn(move || {
            for k in todo {
                // 打不开的文件没有缩略图，点开时会说明原因
                let Ok(b) = draw(&k.0, scale) else { continue };
                if tx.send((k, b)).is_err() { return; }
                waker.wake();
            }
            drop(tx);
            waker.wake();
        });
    }
}

enum View { Word(Box<Page>), Sheet(Box<Sheet>) }
struct Pic(View);
impl App for Pic {
    fn ui(&mut self, ui: &mut Ui<'_>) { ui.custom_area(1, Sizing::FILL, Sizing::FILL); }
    fn paint(&mut self, _: u32, f: &mut Frame<'_>, _: Rect) { match &self.0 { View::Word(p) => p.mini(f), View::Sheet(s) => s.mini(f) } }
}
fn draw(path: &std::path::Path, scale: f32) -> Result<Bitmap, String> {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    // 单独的 Store，不碰正在编辑的那一份
    let store = Store::new(path.parent().ok_or("没有目录")?.to_path_buf())?;
    let set = fonts::set();
    let ((w, h), full, view) = if is_word(&name) {
        let mut p = Page::new(store.word(&name)?)?;
        let fs = cpui::FontSystem::new(&set).map_err(|e| e.to_string())?;
        let full = p.pose(&fs);
        (WORD, full, View::Word(Box::new(p)))
    } else {
        let mut s = Sheet::new(store.get(&name, "Asia/Shanghai")?);
        s.pose(SHEET.0 * 2.6, SHEET.1 * 2.6)?;
        (SHEET, SHEET.0 * 2.6, View::Sheet(Box::new(s)))
    };
    let k = full / w;
    let mut out = Offscreen::with_fonts(w * k, h * k, scale / k, &set).map_err(|e| e.to_string())?;
    let mut ctx = Context::new(look::theme());
    ctx.frame(&mut out, &mut Pic(view));
    let s = out.snapshot();
    let rgba: Vec<u8> = s.pixels.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8, 255]).collect();
    Bitmap::from_rgba(s.width, s.height, rgba).ok_or("画不出来".into())
}
