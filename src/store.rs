//! 文档目录与已打开的文件。表格和文字文档共用同一套保存、改名、回收逻辑。
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::UNIX_EPOCH;

use anthropic::types::beta::messages::BetaMessageParam;
use serde_json::{Value, json};

use crate::word::Word;
use crate::word::template::{self, Report};
use crate::workbook::{Book, unsupported_parts};

type Res<T> = Result<T, String>;

/// 一种可以打开、编辑、保存的文件。
pub trait Content: Send + Sized + 'static {
    fn load(bytes: &[u8], tz: &str) -> Res<Self>;
    fn bytes(&self) -> Res<Vec<u8>>;
    fn dirty(&self) -> bool;
    fn mark_saved(&mut self);
    /// 打开后无法写回去的内容
    fn lost(_bytes: &[u8]) -> Vec<&'static str> {
        vec![]
    }
}

impl Content for Book {
    fn load(bytes: &[u8], tz: &str) -> Res<Self> {
        Book::from_xlsx(bytes, tz)
    }
    fn bytes(&self) -> Res<Vec<u8>> {
        self.to_xlsx()
    }
    fn dirty(&self) -> bool {
        Book::dirty(self)
    }
    fn mark_saved(&mut self) {
        self.saved_version = self.version;
    }
    fn lost(bytes: &[u8]) -> Vec<&'static str> {
        unsupported_parts(bytes)
    }
}

impl Content for Word {
    fn load(bytes: &[u8], _: &str) -> Res<Self> {
        Word::open(bytes)
    }
    fn bytes(&self) -> Res<Vec<u8>> {
        self.to_docx()
    }
    fn dirty(&self) -> bool {
        Word::dirty(self)
    }
    fn mark_saved(&mut self) {
        self.saved_version = self.version;
    }
}

pub struct Doc<T> {
    book: Mutex<T>,
    pub warnings: Vec<&'static str>,
    pub ai_busy: AtomicBool,
    pub chat: tokio::sync::Mutex<Vec<BetaMessageParam>>,
}

impl<T> Doc<T> {
    /// 某个请求处理时 panic 不应让整个文档再也打不开。
    pub fn book(&self) -> MutexGuard<'_, T> {
        self.book.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 供用户编辑使用：AI 正在改的时候拒绝。
    pub fn editable(&self) -> Res<MutexGuard<'_, T>> {
        let book = self.book();
        if self.ai_busy.load(Ordering::SeqCst) {
            return Err("AI 正在修改这个文件，请等它完成或先停止".into());
        }
        Ok(book)
    }
}

type Open<T> = Mutex<HashMap<String, Arc<Doc<T>>>>;

pub struct Store {
    pub dir: PathBuf,
    books: Open<Book>,
    words: Open<Word>,
}

fn lock<T>(m: &Open<T>) -> MutexGuard<'_, HashMap<String, Arc<Doc<T>>>> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn io(what: &str) -> impl Fn(std::io::Error) -> String + '_ {
    move |e| format!("{what}失败：{e}")
}

/// 只允许普通文件名，防止访问文档目录以外的位置。
pub fn check_name(name: &str) -> Res<()> {
    let bad = name.is_empty()
        || name.len() > 200
        || name.starts_with('.')
        || name.chars().any(|c| c.is_control() || r#"/\:*?"<>|"#.contains(c));
    if bad { Err("文件名不能为空，也不能包含 / \\ : * ? \" < > |".into()) } else { Ok(()) }
}

fn stem(name: &str) -> &str {
    match name.rsplit_once('.') {
        Some((s, e)) if ["xlsx", "csv", "docx", "txt"].contains(&e.to_lowercase().as_str()) => s,
        _ => name,
    }
}

pub fn is_word(name: &str) -> bool {
    name.to_lowercase().ends_with(".docx")
}
fn ext(name: &str) -> &'static str {
    if is_word(name) { "docx" } else { "xlsx" }
}

impl Store {
    pub fn new(dir: PathBuf) -> Res<Self> {
        std::fs::create_dir_all(&dir).map_err(io("创建文档目录"))?;
        Ok(Store { dir, books: Mutex::default(), words: Mutex::default() })
    }

    pub fn list(&self) -> Res<Vec<Value>> {
        let mut files = vec![];
        for e in std::fs::read_dir(&self.dir).map_err(io("读取文档目录"))?.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let Ok(m) = e.metadata() else { continue };
            if !m.is_file() || check_name(&name).is_err() || name.starts_with('~')
                || !(name.to_lowercase().ends_with(".xlsx") || is_word(&name))
            {
                continue;
            }
            let t = m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok());
            files.push((t.map_or(0, |t| t.as_millis() as u64), name, m.len()));
        }
        files.sort_by(|a, b| b.cmp(a));
        let (books, words) = (lock(&self.books).clone(), lock(&self.words).clone());
        Ok(files
            .into_iter()
            .map(|(t, name, size)| {
                let dirty = books.get(&name).is_some_and(|d| d.book().dirty())
                    || words.get(&name).is_some_and(|d| d.book().dirty());
                json!({"name": name, "modified": t, "size": size, "dirty": dirty})
            })
            .collect())
    }

    /// 不与已有文件重名的文件名。
    fn free_name(&self, base: &str, ext: &str) -> String {
        (1..)
            .map(|i| if i == 1 { format!("{base}.{ext}") } else { format!("{base} ({i}).{ext}") })
            .find(|n| !self.dir.join(n).exists())
            .unwrap_or_default()
    }

    /// 先写临时文件再改名，断电也不会留下半个文件。
    fn write(&self, name: &str, bytes: &[u8]) -> Res<()> {
        let tmp = self.dir.join(format!(".{name}.tmp"));
        std::fs::write(&tmp, bytes).map_err(io("写入文件"))?;
        std::fs::rename(&tmp, self.dir.join(name)).map_err(io("写入文件"))
    }

    pub fn create(&self, kind: &str) -> Res<String> {
        let (name, bytes) = if kind == "word" {
            (self.free_name("新建文档", "docx"), Word::blank())
        } else {
            (self.free_name("新建表格", "xlsx"), Book::new("UTC")?.to_xlsx()?)
        };
        self.write(&name, &bytes)?;
        Ok(name)
    }

    /// 套用模板，结果另存成新文件，原文件不动。
    pub fn apply_template(&self, name: &str, bytes: &[u8]) -> Res<(String, Report)> {
        let doc = self.word(name)?;
        let (out, report) = template::apply(&doc.book(), bytes)?;
        Word::open(&out)?;
        let to = self.free_name(&format!("{}（套用模板）", stem(name)), "docx");
        self.write(&to, &out)?;
        Ok((to, report))
    }

    pub fn import(&self, name: &str, bytes: &[u8], tz: &str) -> Res<String> {
        check_name(name)?;
        let kind = name.rsplit_once('.').map(|(_, e)| e.to_lowercase()).unwrap_or_default();
        // 能识别的格式保留原始字节，不经过转换
        let (ext, converted) = match kind.as_str() {
            "xlsx" => {
                Book::from_xlsx(bytes, tz)?;
                ("xlsx", None)
            }
            "docx" => {
                Word::open(bytes)?;
                ("docx", None)
            }
            "csv" => ("xlsx", Some(Book::from_csv(bytes, tz)?.to_xlsx()?)),
            "txt" => ("docx", Some(Word::from_text(bytes)?)),
            _ => return Err("只支持 .docx、.xlsx、.csv 和 .txt。旧版 .doc/.wps/.xls/.et 请先另存为新格式".into()),
        };
        let target = self.free_name(stem(name), ext);
        self.write(&target, converted.as_deref().unwrap_or(bytes))?;
        Ok(target)
    }

    pub fn get(&self, name: &str, tz: &str) -> Res<Arc<Doc<Book>>> {
        self.open(&self.books, name, tz)
    }
    pub fn word(&self, name: &str) -> Res<Arc<Doc<Word>>> {
        self.open(&self.words, name, "")
    }

    fn open<T: Content>(&self, open: &Open<T>, name: &str, tz: &str) -> Res<Arc<Doc<T>>> {
        check_name(name)?;
        let mut open = lock(open);
        if let Some(d) = open.get(name) {
            return Ok(d.clone());
        }
        let bytes = std::fs::read(self.dir.join(name)).map_err(io("打开文件"))?;
        let doc = Arc::new(Doc {
            book: Mutex::new(T::load(&bytes, tz)?),
            warnings: T::lost(&bytes),
            ai_busy: AtomicBool::new(false),
            chat: Default::default(),
        });
        open.insert(name.into(), doc.clone());
        Ok(doc)
    }

    pub fn save<T: Content>(&self, name: &str, doc: &Doc<T>) -> Res<()> {
        let mut book = doc.editable()?;
        let bytes = book.bytes()?;
        // 原文件含有我们写不回去的内容时，第一次保存前留一份原件
        if !doc.warnings.is_empty() {
            let backup = self.dir.join("原始备份");
            let to = backup.join(name);
            if !to.exists() && self.dir.join(name).exists() {
                std::fs::create_dir_all(&backup).map_err(io("备份原文件"))?;
                std::fs::copy(self.dir.join(name), to).map_err(io("备份原文件"))?;
            }
        }
        self.write(name, &bytes)?;
        book.mark_saved();
        Ok(())
    }

    pub fn rename(&self, name: &str, to: &str) -> Res<String> {
        check_name(name)?;
        let to = format!("{}.{}", stem(to.trim()), ext(name));
        check_name(&to)?;
        check_name(stem(&to))?;
        if to == name {
            return Ok(to);
        }
        let (mut books, mut words) = (lock(&self.books), lock(&self.words));
        if self.dir.join(&to).exists() {
            return Err(format!("已经有一个叫“{}”的文件", stem(&to)));
        }
        std::fs::rename(self.dir.join(name), self.dir.join(&to)).map_err(io("重命名"))?;
        if let Some(d) = books.remove(name) {
            books.insert(to.clone(), d);
        }
        if let Some(d) = words.remove(name) {
            words.insert(to.clone(), d);
        }
        Ok(to)
    }

    /// 移到文档目录下的“回收站”文件夹，不直接删除。
    pub fn trash(&self, name: &str) -> Res<()> {
        check_name(name)?;
        let (mut books, mut words) = (lock(&self.books), lock(&self.words));
        let bin = self.dir.join("回收站");
        std::fs::create_dir_all(&bin).map_err(io("删除"))?;
        let target = (1..)
            .map(|i| if i == 1 { name.to_string() } else { format!("{} ({i}).{}", stem(name), ext(name)) })
            .map(|n| bin.join(n))
            .find(|p| !p.exists())
            .unwrap_or_default();
        std::fs::rename(self.dir.join(name), target).map_err(io("删除"))?;
        books.remove(name);
        words.remove(name);
        Ok(())
    }

    /// 关掉文件：放掉内存里的内容，没保存的修改不再保留。
    pub fn forget(&self, name: &str) {
        lock(&self.books).remove(name);
        lock(&self.words).remove(name);
    }

    /// 退出时把没保存的内容另存一份。
    pub fn rescue(&self) {
        self.rescue_all(&self.books);
        self.rescue_all(&self.words);
    }
    fn rescue_all<T: Content>(&self, open: &Open<T>) {
        for (name, doc) in lock(open).iter() {
            let book = doc.book();
            if !book.dirty() {
                continue;
            }
            let to = self.free_name(&format!("{} (退出时自动保存)", stem(name)), ext(name));
            match book.bytes().and_then(|b| self.write(&to, &b)) {
                Ok(()) => println!("“{name}”有未保存的修改，已另存为“{to}”"),
                Err(e) => eprintln!("“{name}”有未保存的修改，另存失败：{e}"),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_paths_outside_dir() {
        for bad in ["", "../a.xlsx", "/etc/passwd", ".hidden", "a\\b", "a\0b"] {
            assert!(check_name(bad).is_err(), "{bad:?}");
        }
        assert!(check_name("销售 2026.xlsx").is_ok());
    }
}
