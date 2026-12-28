//! 工作簿：在 IronCalc 引擎外包一层，负责执行操作、成组撤销和生成界面视图。
use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::Cursor;
use std::panic::{AssertUnwindSafe, catch_unwind};

use ironcalc::base::cell::CellValue;
use ironcalc::base::cf_types::{
    Cfvo, CfRuleInput, ColorScaleThreshold, Icon, TextOperator, ValueOperator,
};
use ironcalc::base::types::{BorderItem, BorderStyle, CellType, Color, Dxf, DxfFont, Fill};
use ironcalc::base::{BorderArea, ClipboardData, Model, UserModel};
use serde_json::{Value, json};

use crate::ops::*;
use crate::range::*;

type Res<T> = Result<T, String>;

const MAX_CELLS: i64 = 500_000;

pub struct Book {
    model: UserModel<'static>,
    /// 每个元素是一次用户操作（或一整轮 AI 操作）对应的引擎历史条数。
    undo: Vec<usize>,
    redo: Vec<usize>,
    group: Option<usize>,
    empty_queue: usize,
    needs_eval: bool,
    pub version: u64,
    pub saved_version: u64,
}

impl Book {
    fn wrap(mut model: UserModel<'static>) -> Self {
        model.pause_evaluation();
        model.flush_send_queue();
        let empty_queue = model.flush_send_queue().len();
        model.evaluate();
        Book {
            model,
            undo: vec![],
            redo: vec![],
            group: None,
            empty_queue,
            needs_eval: false,
            version: 1,
            saved_version: 1,
        }
    }

    pub fn new(tz: &str) -> Res<Self> {
        let mut m = Model::new_empty("Book", "en", "UTC", "en")?;
        // 时区来自浏览器，认不出时保持 UTC
        let _ = m.set_timezone(tz);
        Ok(Self::wrap(UserModel::from_model(m)))
    }

    pub fn from_xlsx(bytes: &[u8], tz: &str) -> Res<Self> {
        // 第三方解析器遇到畸形文件可能 panic，不能让它拖垮服务。
        let load = |tz: &str| {
            catch_unwind(AssertUnwindSafe(|| {
                let wb = ironcalc::import::load_from_xlsx_bytes(bytes, "Book", "en", tz)
                    .map_err(|e| e.to_string())?;
                let mut model = Model::from_workbook(wb, "en")?;
                keep_text(&mut model)?;
                Ok::<_, String>(Self::wrap(UserModel::from_model(model)))
            }))
            .unwrap_or_else(|_| Err("文件内容无法解析".into()))
        };
        load(tz).or_else(|_| load("UTC")).map_err(|e| format!("打不开这个文件：{e}"))
    }

    pub fn from_csv(bytes: &[u8], tz: &str) -> Res<Self> {
        let text = match std::str::from_utf8(bytes) {
            Ok(s) => s.trim_start_matches('\u{feff}').to_string(),
            // 国内 Excel 导出的 CSV 多为 GBK
            Err(_) => encoding_rs::GB18030.decode(bytes).0.into_owned(),
        };
        let mut rows = vec![];
        for rec in csv::ReaderBuilder::new()
            .has_headers(false)
            .flexible(true)
            .from_reader(text.as_bytes())
            .records()
        {
            let rec = rec.map_err(|e| format!("CSV 解析失败：{e}"))?;
            rows.push(rec.iter().map(|s| Scalar::Text(csv_input(s))).collect());
        }
        let mut book = Self::new(tz)?;
        if !rows.is_empty() {
            let sheet = book.sheet_name(0)?;
            book.apply(&Op::SetCells { sheet, start: "A1".into(), values: rows })?;
            (book.undo, book.redo) = (vec![], vec![]);
        }
        Ok(book)
    }

    pub fn to_xlsx(&self) -> Res<Vec<u8>> {
        ironcalc::export::save_xlsx_to_writer(self.model.get_model(), Cursor::new(Vec::new()))
            .map(Cursor::into_inner)
            .map_err(|e| format!("导出失败：{e}"))
    }

    pub fn to_csv(&self, sheet: u32) -> Res<Vec<u8>> {
        let (rows, cols) = self.used(sheet)?;
        let mut w = csv::Writer::from_writer(b"\xef\xbb\xbf".to_vec());
        for r in 1..=rows {
            let rec: Vec<String> = (1..=cols).map(|c| self.text(sheet, r, c)).collect::<Res<_>>()?;
            w.write_record(rec).map_err(|e| e.to_string())?;
        }
        w.into_inner().map_err(|e| e.to_string())
    }

    pub fn dirty(&self) -> bool {
        self.version != self.saved_version
    }

    // ---- 历史 ----

    /// 统计刚才那次引擎调用有没有产生历史记录。引擎每次调用最多压入一条。
    fn track<T>(&mut self, res: Res<T>) -> Res<T> {
        if self.model.flush_send_queue().len() > self.empty_queue {
            *self.group.get_or_insert(0) += 1;
            self.redo.clear();
        }
        res
    }

    pub fn begin_group(&mut self) {
        self.group = Some(0);
    }

    pub fn end_group(&mut self) {
        self.evaluate();
        if let Some(n) = self.group.take()
            && n > 0
        {
            self.undo.push(n);
        }
    }

    fn step(&mut self, back: bool) -> Res<()> {
        if self.group.is_some() {
            return Err("还有操作在进行中".into());
        }
        let Some(n) = (if back { self.undo.pop() } else { self.redo.pop() }) else {
            return Ok(());
        };
        for _ in 0..n {
            if back { self.model.undo()? } else { self.model.redo()? }
        }
        if back { self.redo.push(n) } else { self.undo.push(n) }
        self.model.flush_send_queue();
        self.model.evaluate();
        self.version += 1;
        Ok(())
    }

    pub fn undo(&mut self) -> Res<()> {
        self.step(true)
    }

    pub fn redo(&mut self) -> Res<()> {
        self.step(false)
    }

    pub fn evaluate(&mut self) {
        if self.needs_eval {
            self.model.evaluate();
            self.needs_eval = false;
        }
    }

    // ---- 查询 ----

    pub fn sheet_index(&self, name: &str) -> Res<u32> {
        let sheets = self.model.get_worksheets_properties();
        sheets
            .iter()
            .position(|s| s.name == name)
            .or_else(|| sheets.iter().position(|s| s.name.to_lowercase() == name.to_lowercase()))
            .map(|i| i as u32)
            .ok_or_else(|| {
                let names: Vec<_> = sheets.iter().map(|s| s.name.as_str()).collect();
                format!("没有名为“{name}”的工作表，现有：{}", names.join("、"))
            })
    }

    pub fn sheet_name(&self, i: u32) -> Res<String> {
        let sheets = self.model.get_worksheets_properties();
        sheets.get(i as usize).map(|s| s.name.clone()).ok_or("工作表不存在".into())
    }

    /// 已用区域的最后一行和最后一列。
    pub fn used(&self, sheet: u32) -> Res<(i32, i32)> {
        let d = self.model.get_model().workbook.worksheet(sheet)?.dimension();
        Ok((d.max_row, d.max_column))
    }

    fn text(&self, s: u32, r: i32, c: i32) -> Res<String> {
        self.model.get_formatted_cell_value(s, r, c)
    }

    fn color(&self, c: &Color) -> String {
        self.model.resolve_color(c)
    }

    fn style_json(&self, sheet: u32, r: i32, c: i32) -> Res<Value> {
        let ext = self.model.get_extended_cell_style(sheet, r, c)?;
        let st = &ext.style;
        let mut m = serde_json::Map::new();
        for (k, on) in [("b", st.font.b), ("i", st.font.i), ("u", st.font.u), ("s", st.font.strike)] {
            if on {
                m.insert(k.into(), json!(1));
            }
        }
        m.insert("sz".into(), json!(st.font.sz));
        for (k, col) in [("fc", &st.font.color), ("bg", &st.fill.color)] {
            let v = self.color(col);
            if !v.is_empty() {
                m.insert(k.into(), json!(v));
            }
        }
        if !st.num_fmt.eq_ignore_ascii_case("general") {
            m.insert("nf".into(), json!(st.num_fmt));
        }
        if let Some(a) = &st.alignment {
            m.insert("ha".into(), json!(a.horizontal.to_string()));
            m.insert("va".into(), json!(a.vertical.to_string()));
            if a.wrap_text {
                m.insert("w".into(), json!(1));
            }
        }
        let b = &st.border;
        for (k, item) in [("bt", &b.top), ("br", &b.right), ("bb", &b.bottom), ("bl", &b.left)] {
            if let Some(i) = item {
                let color = self.color(&i.color);
                m.insert(k.into(), json!([i.style.to_string(), color]));
            }
        }
        if let Some(d) = &ext.data_bar {
            m.insert(
                "bar".into(),
                json!({"v": d.value, "axis": d.axis_position, "pos": self.color(&d.positive_color),
                       "neg": self.color(&d.negative_color), "show": d.show_value}),
            );
        }
        if let Some(i) = &ext.icon {
            m.insert(
                "icon".into(),
                json!({"t": glyph(&i.icon), "c": self.color(&i.color), "show": i.show_value}),
            );
        }
        if let Some(i) = &ext.rating {
            m.insert(
                "icon".into(),
                json!({"t": glyph(&i.icon).repeat(i.count as usize), "c": self.color(&i.color), "show": i.show_value}),
            );
        }
        Ok(Value::Object(m))
    }

    pub fn meta(&self, sheet: u32) -> Res<Value> {
        let ws = self.model.get_model().workbook.worksheet(sheet)?;
        let mut cols = vec![];
        for c in &ws.cols {
            cols.push(json!([c.min, c.max, ws.get_column_width(c.min)?, c.hidden]));
        }
        let rows: Vec<_> = ws
            .rows
            .iter()
            .map(|r| json!([r.r, r.height * ironcalc::base::ROW_HEIGHT_FACTOR, r.hidden]))
            .collect();
        let merges: Vec<_> = ws
            .merged_cells
            .iter()
            .map(|m| json!([m.row, m.column, m.last_row(), m.last_column()]))
            .collect();
        let sheets: Vec<_> = self
            .model
            .get_worksheets_properties()
            .iter()
            .map(|s| json!({"name": s.name, "hidden": s.state != "visible", "color": self.color(&s.color)}))
            .collect();
        Ok(json!({
            "version": self.version, "dirty": self.dirty(),
            "can_undo": !self.undo.is_empty(), "can_redo": !self.redo.is_empty(),
            "sheets": sheets, "sheet": sheet, "cols": cols, "rows": rows, "merges": merges,
            "frozen": [ws.frozen_rows, ws.frozen_columns], "grid": ws.show_grid_lines,
            "used": self.used(sheet)?,
        }))
    }

    /// 可见区域的单元格。样式去重后单独返回，单元格只带样式序号。
    pub fn view(&self, sheet: u32, areas: &[Rect]) -> Res<Value> {
        let mut styles: Vec<String> = vec![];
        let mut index: HashMap<String, usize> = HashMap::new();
        let mut cells: HashMap<(i32, i32), Value> = HashMap::new();
        let blank = r#"{"sz":12}"#;
        let mut todo: Vec<Rect> = areas.to_vec();
        for m in self.model.get_merged_cells(sheet)? {
            let r = Rect { r1: m.row, c1: m.column, r2: m.last_row(), c2: m.last_column() };
            if areas.iter().any(|a| a.intersects(r)) {
                todo.push(Rect { r2: r.r1, c2: r.c1, ..r });
            }
        }
        if todo.iter().map(|r| r.cells()).sum::<i64>() > 40_000 {
            return Err("请求的区域太大".into());
        }
        for a in todo {
            for r in a.r1..=a.r2 {
                for c in a.c1..=a.c2 {
                    if cells.contains_key(&(r, c)) {
                        continue;
                    }
                    let text = self.text(sheet, r, c)?;
                    let content = self.model.get_cell_content(sheet, r, c)?;
                    let style = self.style_json(sheet, r, c)?.to_string();
                    if text.is_empty() && content.is_empty() && style == blank {
                        continue;
                    }
                    let si = *index.entry(style).or_insert_with_key(|k| {
                        styles.push(k.clone());
                        styles.len() - 1
                    });
                    let kind = match self.model.get_cell_type(sheet, r, c)? {
                        CellType::Number => "n",
                        CellType::LogicalValue | CellType::ErrorValue => "c",
                        _ => "t",
                    };
                    let v = if content == text {
                        json!([r, c, si, kind, text])
                    } else {
                        json!([r, c, si, kind, text, content])
                    };
                    cells.insert((r, c), v);
                }
            }
        }
        let styles: Vec<Value> =
            styles.iter().map(|s| serde_json::from_str(s).unwrap_or_default()).collect();
        Ok(json!({"styles": styles, "cells": cells.into_values().collect::<Vec<_>>()}))
    }

    pub fn stats(&self, sheet: u32, rect: Rect) -> Res<Value> {
        let (count, mut n, mut sum) = (&mut 0u64, 0u64, 0.0);
        let (mut min, mut max) = (f64::MAX, f64::MIN);
        let (ur, uc) = self.used(sheet)?;
        for r in rect.r1..=rect.r2.min(ur) {
            for c in rect.c1..=rect.c2.min(uc) {
                match self.model.get_model().get_cell_value_by_index(sheet, r, c)? {
                    CellValue::None => continue,
                    CellValue::Number(v) => {
                        n += 1;
                        sum += v;
                        min = min.min(v);
                        max = max.max(v);
                    }
                    _ => {}
                }
                *count += 1;
            }
        }
        Ok(if n == 0 {
            json!({"count": *count, "numbers": 0})
        } else {
            json!({"count": *count, "numbers": n, "sum": sum, "avg": sum / n as f64, "min": min, "max": max})
        })
    }

    /// 选区的 TSV 文本，供系统剪贴板使用。
    pub fn tsv(&self, sheet: u32, rect: Rect) -> Res<String> {
        let (ur, uc) = self.used(sheet)?;
        let mut w = csv::WriterBuilder::new().delimiter(b'\t').from_writer(vec![]);
        for r in rect.r1..=rect.r2.min(ur.max(rect.r1)) {
            let rec: Vec<_> = (rect.c1..=rect.c2.min(uc.max(rect.c1)))
                .map(|c| self.text(sheet, r, c))
                .collect::<Res<_>>()?;
            w.write_record(rec).map_err(|e| e.to_string())?;
        }
        let out = w.into_inner().map_err(|e| e.to_string())?;
        String::from_utf8(out).map_err(|e| e.to_string())
    }

    // ---- 给 AI 看的文字描述 ----

    pub fn overview(&self) -> Res<String> {
        let mut s = String::new();
        for (i, p) in self.model.get_worksheets_properties().iter().enumerate() {
            let i = i as u32;
            let ws = self.model.get_model().workbook.worksheet(i)?;
            if ws.sheet_data.is_empty() {
                let _ = writeln!(s, "- {:?}: empty", p.name);
                continue;
            }
            let (r, c) = self.used(i)?;
            let _ = write!(s, "- {:?}: used range A1:{}", p.name, cell_name(r, c));
            if ws.frozen_rows + ws.frozen_columns > 0 {
                let _ = write!(s, ", frozen {} rows/{} columns", ws.frozen_rows, ws.frozen_columns);
            }
            if !ws.merged_cells.is_empty() {
                let v: Vec<_> = ws
                    .merged_cells
                    .iter()
                    .take(20)
                    .map(|m| {
                        rect_name(Rect { r1: m.row, c1: m.column, r2: m.last_row(), c2: m.last_column() })
                    })
                    .collect();
                let more = if ws.merged_cells.len() > 20 { " ..." } else { "" };
                let _ = write!(s, ", {} merged: {}{more}", ws.merged_cells.len(), v.join(" "));
            }
            if !ws.conditional_formatting.is_empty() {
                let v: Vec<_> =
                    ws.conditional_formatting.iter().take(20).map(|f| f.range.as_str()).collect();
                let _ = write!(s, ", conditional formats on {}", v.join(" "));
            }
            s.push('\n');
        }
        Ok(s)
    }

    pub fn describe(&self, sheet: u32, rect: Rect, formats: bool) -> Res<String> {
        const LIMIT: i64 = 4000;
        let (ur, uc) = self.used(sheet)?;
        let mut a = rect;
        a.r2 = a.r2.min(ur);
        a.c2 = a.c2.min(uc);
        if a.r1 > a.r2 || a.c1 > a.c2 {
            return Ok("(empty)".into());
        }
        let mut note = String::new();
        if a.width() as i64 > LIMIT {
            a.c2 = a.c1 + LIMIT as i32 - 1;
            note = format!("(cut at column {}; read the rest separately)\n", col_name(a.c2));
        }
        let max_rows = (LIMIT / a.width() as i64).max(1) as i32;
        if a.height() > max_rows {
            let last = a.r2;
            a.r2 = a.r1 + max_rows - 1;
            let _ = writeln!(note, "(cut at row {}; the data goes on to row {last}. Read more only if needed)", a.r2);
        }
        let mut s = String::from("row");
        for c in a.c1..=a.c2 {
            let _ = write!(s, "\t{}", col_name(c));
        }
        s.push('\n');
        for r in a.r1..=a.r2 {
            let _ = write!(s, "{r}");
            for c in a.c1..=a.c2 {
                let text = self.text(sheet, r, c)?.replace(['\t', '\n', '\r'], " ");
                let content = self.model.get_cell_content(sheet, r, c)?;
                s.push('\t');
                if content.starts_with('=') {
                    let _ = write!(s, "{text} {{{content}}}");
                } else {
                    s.push_str(&text);
                }
            }
            s.push('\n');
        }
        s.push_str(&note);
        if formats {
            s.push_str("\nFormats (default: 12pt, no fill, general):\n");
            let mut prev: Option<(i32, i32, String)> = None;
            for r in a.r1..=a.r2 {
                let mut runs: Vec<(i32, i32, String)> = vec![];
                for c in a.c1..=a.c2 {
                    let st = self.style_json(sheet, r, c)?.to_string();
                    match runs.last_mut() {
                        Some((_, e, p)) if *p == st => *e = c,
                        _ => runs.push((c, c, st)),
                    }
                }
                let line: Vec<_> = runs
                    .iter()
                    .filter(|x| x.2 != r#"{"sz":12}"#)
                    .map(|(x, y, st)| format!("{}:{} {st}", col_name(*x), col_name(*y)))
                    .collect();
                let line = line.join("  ");
                match &mut prev {
                    Some((_, e, l)) if *l == line => *e = r,
                    _ => {
                        flush_rows(&mut s, prev.take());
                        prev = Some((r, r, line));
                    }
                }
            }
            flush_rows(&mut s, prev);
            s.push_str("Column widths (px):");
            for c in a.c1..=a.c2 {
                let _ = write!(s, " {}={:.0}", col_name(c), self.model.get_column_width(sheet, c)?);
            }
            s.push_str("\n(keys: b/i/u/s bold/italic/underline/strike, sz size, fc font color, bg fill, nf number format, ha/va alignment, w wrap, bt/br/bb/bl borders)\n");
        }
        Ok(s)
    }

    // ---- 执行 ----

    /// 执行一个操作。失败时撤回该操作已经做了的部分。
    pub fn apply(&mut self, op: &Op) -> Res<()> {
        let own_group = self.group.is_none();
        let before = *self.group.get_or_insert(0);
        let res = self.run(op);
        // 必须在执行之后标记：有些操作中途会先重算一次
        self.needs_eval |= !matches!(
            op,
            Op::Format { .. }
                | Op::Border { .. }
                | Op::ColumnWidth { .. }
                | Op::RowHeight { .. }
                | Op::AutofitColumns { .. }
                | Op::Freeze { .. }
                | Op::GridLines { .. }
        );
        self.version += 1;
        if res.is_err() {
            let done = self.group.unwrap_or(0) - before;
            for _ in 0..done {
                self.model.undo()?;
            }
            self.model.flush_send_queue();
            self.group = Some(before);
            self.needs_eval |= done > 0;
        }
        if own_group {
            self.end_group();
        }
        res
    }

    /// 作为一次用户操作执行多个指令，任何一个失败就全部撤回。
    pub fn apply_all(&mut self, ops: &[Op]) -> Res<()> {
        self.begin_group();
        let res = ops.iter().try_for_each(|op| self.apply(op));
        let changed = self.group.unwrap_or(0) > 0;
        self.end_group();
        if res.is_err() && changed {
            self.undo()?;
            self.redo.clear();
        }
        res
    }

    /// 解析区域并确认大小合理。
    fn rect(&self, range: &str) -> Res<Rect> {
        let r = parse_range(range)?;
        if r.full_columns() && r.full_rows() {
            return Err("不能一次操作整张表的全部单元格，请指定列范围，例如 A:Z".into());
        }
        if !r.full_columns() && !r.full_rows() && r.cells() > MAX_CELLS {
            return Err(format!("区域 {range} 太大（超过 {MAX_CELLS} 个单元格）"));
        }
        if (r.full_columns() && r.width() > 1000) || (r.full_rows() && r.height() > 10_000) {
            return Err(format!("区域 {range} 太大"));
        }
        Ok(r)
    }

    fn select(&mut self, sheet: u32, r: Rect) -> Res<()> {
        self.model.set_selected_sheet(sheet)?;
        self.model.set_selected_cell(r.r1, r.c1)?;
        self.model.set_selected_range(r.r1, r.c1, r.r2, r.c2)
    }

    fn style(&mut self, sheet: u32, r: Rect, path: &str, value: &str) -> Res<()> {
        let res = self.model.update_range_style(&r.area(sheet), path, value);
        self.track(res)
    }

    fn run(&mut self, op: &Op) -> Res<()> {
        match op {
            Op::SetCells { sheet, start, values } => {
                let s = self.sheet_index(sheet)?;
                let (r, c) = parse_cell(start)?;
                self.write(s, r, c, values.iter().map(|v| v.iter().map(Scalar::input).collect()).collect())
            }
            Op::FillFormula { sheet, range, formula } => {
                let s = self.sheet_index(sheet)?;
                let (ur, uc) = self.used(s)?;
                let a = self.rect(range)?.clamp(ur, uc);
                if !formula.starts_with('=') {
                    return Err("公式要以 = 开头".into());
                }
                let res = self.model.set_user_input(s, a.r1, a.c1, formula);
                self.track(res)?;
                let mut rows = vec![];
                for r in a.r1..=a.r2 {
                    let mut row = vec![];
                    for c in a.c1..=a.c2 {
                        row.push(self.model.get_model().extend_to(s, a.r1, a.c1, r, c)?);
                    }
                    rows.push(row);
                }
                if a.cells() > 1 { self.write(s, a.r1, a.c1, rows) } else { Ok(()) }
            }
            Op::AutoFill { sheet, source, target } => {
                let s = self.sheet_index(sheet)?;
                let (a, t) = (self.rect(source)?, self.rect(target)?);
                self.evaluate();
                self.select(s, a)?;
                for row in [t.r2, t.r1] {
                    if row > a.r2 || row < a.r1 {
                        let res = self.model.auto_fill_rows(&a.area(s), row);
                        self.track(res)?;
                    }
                }
                let a = Rect { r1: a.r1.min(t.r1), r2: a.r2.max(t.r2), ..a };
                for col in [t.c2, t.c1] {
                    if col > a.c2 || col < a.c1 {
                        let res = self.model.auto_fill_columns(&a.area(s), col);
                        self.track(res)?;
                    }
                }
                Ok(())
            }
            Op::Clear { sheet, range, what } => {
                let s = self.sheet_index(sheet)?;
                let area = self.rect(range)?.area(s);
                let res = match what {
                    ClearWhat::Contents => self.model.range_clear_contents(&area),
                    ClearWhat::Formats => self.model.range_clear_formatting(&area),
                    ClearWhat::All => self.model.range_clear_all(&area),
                };
                self.track(res)
            }
            Op::Format { sheet, ranges, props } => {
                let s = self.sheet_index(sheet)?;
                let edits = format_edits(props)?;
                if edits.is_empty() {
                    return Err("没有指定要改的格式".into());
                }
                for range in ranges {
                    let r = self.rect(range)?;
                    for (path, value) in &edits {
                        self.style(s, r, path, value)?;
                    }
                }
                Ok(())
            }
            Op::Border { sheet, ranges, kind, line, color } => {
                let s = self.sheet_index(sheet)?;
                let style = match line {
                    LineStyle::Thin => BorderStyle::Thin,
                    LineStyle::Medium => BorderStyle::Medium,
                    LineStyle::Thick => BorderStyle::Thick,
                    LineStyle::Double => BorderStyle::Double,
                    LineStyle::Dotted => BorderStyle::Dotted,
                };
                let color = Color::from_param(color.as_deref().unwrap_or("#000000"))?;
                let kind = format!("{kind:?}");
                let border: BorderArea =
                    serde_json::from_value(json!({"item": BorderItem { style, color }, "type": kind}))
                        .map_err(|e| e.to_string())?;
                for range in ranges {
                    let r = self.rect(range)?;
                    let res = self.model.set_area_with_border(&r.area(s), &border);
                    self.track(res)?;
                }
                Ok(())
            }
            Op::ColumnWidth { sheet, columns, width } => {
                let s = self.sheet_index(sheet)?;
                let (a, b) = columns_of(columns)?;
                if !(5.0..=2000.0).contains(width) {
                    return Err("列宽要在 5 到 2000 之间".into());
                }
                let res = self.model.set_columns_width(s, a, b, *width);
                self.track(res)
            }
            Op::AutofitColumns { sheet, columns } => {
                let s = self.sheet_index(sheet)?;
                let (a, b) = columns_of(columns)?;
                self.evaluate();
                self.autofit(s, a, b)
            }
            Op::RowHeight { sheet, rows, height } => {
                let s = self.sheet_index(sheet)?;
                let r = parse_range(rows)?;
                if !(5.0..=1000.0).contains(height) {
                    return Err("行高要在 5 到 1000 之间".into());
                }
                let last = if r.full_columns() { self.used(s)?.0 } else { r.r2 };
                if last - r.r1 > 100_000 {
                    return Err("一次调整的行太多".into());
                }
                let res = self.model.set_rows_height(s, r.r1, last, *height);
                self.track(res)
            }
            Op::Merge { sheet, range } => {
                let s = self.sheet_index(sheet)?;
                let r = self.rect(range)?;
                if r.full_columns() || r.full_rows() {
                    return Err("不支持合并整行或整列".into());
                }
                let mut filled = 0;
                for row in r.r1..=r.r2 {
                    for c in r.c1..=r.c2 {
                        filled += !self.model.get_cell_content(s, row, c)?.is_empty() as i32;
                    }
                }
                if filled > 1 {
                    return Err(format!(
                        "{range} 里有 {filled} 个单元格有内容，合并会丢数据。请先清空多余的单元格"
                    ));
                }
                let res = self.model.merge_cells_center(&r.area(s));
                self.track(res)
            }
            Op::Unmerge { sheet, range } => {
                let s = self.sheet_index(sheet)?;
                let res = self.model.unmerge_cells(&parse_range(range)?.area(s));
                self.track(res)
            }
            Op::InsertRows { sheet, at, count } => {
                let s = self.sheet_index(sheet)?;
                let res = self.model.insert_rows(s, *at, count_ok(*count)?);
                self.track(res)
            }
            Op::DeleteRows { sheet, at, count } => {
                let s = self.sheet_index(sheet)?;
                let res = self.model.delete_rows(s, *at, count_ok(*count)?);
                self.track(res)
            }
            Op::InsertColumns { sheet, at, count } => {
                let s = self.sheet_index(sheet)?;
                let res = self.model.insert_columns(s, parse_col(at)?, count_ok(*count)?);
                self.track(res)
            }
            Op::DeleteColumns { sheet, at, count } => {
                let s = self.sheet_index(sheet)?;
                let res = self.model.delete_columns(s, parse_col(at)?, count_ok(*count)?);
                self.track(res)
            }
            Op::Freeze { sheet, rows, columns } => {
                let s = self.sheet_index(sheet)?;
                if !(0..=100).contains(rows) || !(0..=50).contains(columns) {
                    return Err("最多冻结 100 行、50 列".into());
                }
                let res = self.model.set_frozen_rows_count(s, *rows);
                self.track(res)?;
                let res = self.model.set_frozen_columns_count(s, *columns);
                self.track(res)
            }
            Op::Sort { sheet, range, by, descending, has_header } => {
                let s = self.sheet_index(sheet)?;
                let (ur, uc) = self.used(s)?;
                let mut a = self.rect(range)?.clamp(ur, uc);
                a.r1 += *has_header as i32;
                self.evaluate();
                self.sort(s, a, parse_col(by)?, *descending)
            }
            Op::Copy { sheet, range, to_sheet, to, cut } => {
                let s = self.sheet_index(sheet)?;
                let t = self.sheet_index(to_sheet)?;
                let (r, c) = parse_cell(to)?;
                let (ur, uc) = self.used(s)?;
                let a = self.rect(range)?.clamp(ur, uc);
                if r + a.height() - 1 > MAX_ROW || c + a.width() - 1 > MAX_COL {
                    return Err("目标位置放不下".into());
                }
                self.select(s, a)?;
                let clip = serde_json::to_value(self.model.copy_to_clipboard()?)
                    .map_err(|e| e.to_string())?;
                let data: ClipboardData =
                    serde_json::from_value(clip["data"].clone()).map_err(|e| e.to_string())?;
                let src: (i32, i32, i32, i32) =
                    serde_json::from_value(clip["range"].clone()).map_err(|e| e.to_string())?;
                self.select(t, Rect { r1: r, c1: c, r2: r, c2: c })?;
                let res = self.model.paste_from_clipboard(s, src, &data, *cut);
                self.track(res)
            }
            Op::AddSheet { name } => {
                let res = self.model.new_sheet();
                self.track(res)?;
                if let Some(name) = name {
                    let last = self.model.get_worksheets_properties().len() as u32 - 1;
                    let res = self.model.rename_sheet(last, name);
                    self.track(res)?;
                }
                Ok(())
            }
            Op::RenameSheet { sheet, name } => {
                let s = self.sheet_index(sheet)?;
                let res = self.model.rename_sheet(s, name.trim());
                self.track(res)
            }
            Op::DuplicateSheet { sheet } => {
                let s = self.sheet_index(sheet)?;
                let res = self.model.duplicate_sheet(s);
                self.track(res)
            }
            Op::DeleteSheet { sheet } => {
                let s = self.sheet_index(sheet)?;
                if self.model.get_worksheets_properties().len() < 2 {
                    return Err("至少要保留一张工作表".into());
                }
                let res = self.model.delete_sheet(s);
                self.track(res)
            }
            Op::ConditionalFormat { sheet, range, rule } => {
                let s = self.sheet_index(sheet)?;
                let (ur, uc) = self.used(s)?;
                let r = self.rect(range)?.clamp(ur, uc);
                let res = self.model.add_conditional_formatting(s, &rect_name(r), cf_rule(rule)?);
                self.track(res)
            }
            Op::ClearConditionalFormats { sheet, range } => {
                let s = self.sheet_index(sheet)?;
                let r = parse_range(range)?;
                let mut hit: Vec<usize> = self
                    .model
                    .get_conditional_formatting_list(s)?
                    .iter()
                    .filter(|f| {
                        f.range.split_whitespace().any(|x| parse_range(x).is_ok_and(|x| x.intersects(r)))
                    })
                    .map(|f| f.index)
                    .collect();
                hit.sort_unstable();
                for i in hit.into_iter().rev() {
                    let res = self.model.delete_conditional_formatting(s, i as u32);
                    self.track(res)?;
                }
                Ok(())
            }
            Op::GridLines { sheet, show } => {
                let s = self.sheet_index(sheet)?;
                let res = self.model.set_show_grid_lines(s, *show);
                self.track(res)
            }
        }
    }

    fn write(&mut self, s: u32, r: i32, c: i32, mut rows: Vec<Vec<String>>) -> Res<()> {
        let width = rows.iter().map(Vec::len).max().unwrap_or(0);
        if width == 0 {
            return Err("没有要写入的内容".into());
        }
        if r as usize + rows.len() - 1 > MAX_ROW as usize || c as usize + width - 1 > MAX_COL as usize {
            return Err("内容超出表格边界".into());
        }
        if (rows.len() * width) as i64 > MAX_CELLS {
            return Err("一次写入的内容太多".into());
        }
        let mut formats = vec![];
        for (i, row) in rows.iter_mut().enumerate() {
            row.resize(width, String::new());
            for (j, v) in row.iter_mut().enumerate() {
                if let Some((plain, fmt)) = localize(v) {
                    *v = plain;
                    formats.push((r + i as i32, c + j as i32, fmt));
                }
            }
        }
        if rows.len() == 1 && width == 1 {
            // 单个单元格走这条路：合并单元格的锚点也能直接编辑
            let res = self.model.set_user_input(s, r, c, &rows[0][0]);
            self.track(res)?;
        } else {
            let mut w = csv::WriterBuilder::new().delimiter(b'\t').from_writer(vec![]);
            for row in &rows {
                w.write_record(row).map_err(|e| e.to_string())?;
            }
            let text = String::from_utf8(w.into_inner().map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?;
            let at = Rect { r1: r, c1: c, r2: r, c2: c };
            self.select(s, at)?; // 引擎粘贴后会移动选区，起点必须先选中
            let area = at.area(s);
            let res = self.model.paste_csv_string(&area, &text);
            self.track(res)?;
        }
        for (r, c, fmt) in formats {
            self.style(s, Rect { r1: r, c1: c, r2: r, c2: c }, "num_fmt", fmt)?;
        }
        Ok(())
    }

    fn autofit(&mut self, s: u32, a: i32, b: i32) -> Res<()> {
        let (rows, cols) = self.used(s)?;
        let merges = self.model.get_merged_cells(s)?;
        for c in a..=b.min(cols) {
            let mut best: f64 = 0.0;
            for r in 1..=rows {
                let t = self.text(s, r, c)?;
                if t.is_empty()
                    || merges.iter().any(|m| {
                        m.width > 1 && (m.row..=m.last_row()).contains(&r)
                            && (m.column..=m.last_column()).contains(&c)
                    })
                {
                    continue;
                }
                let st = self.model.get_cell_style(s, r, c)?;
                let em: f64 = t.lines().map(text_em).fold(0.0, f64::max);
                let bold = if st.font.b { 1.06 } else { 1.0 };
                best = best.max(em * bold * st.font.sz as f64 * 4.0 / 3.0);
            }
            if best > 0.0 {
                let w = (best + 18.0).clamp(48.0, 420.0).round();
                let res = self.model.set_columns_width(s, c, c, w);
                self.track(res)?;
            }
        }
        Ok(())
    }

    fn sort(&mut self, s: u32, a: Rect, by: i32, desc: bool) -> Res<()> {
        if by < a.c1 || by > a.c2 {
            return Err(format!("排序列 {} 不在区域内", col_name(by)));
        }
        if a.r1 >= a.r2 {
            return Ok(());
        }
        let hit = |m: &ironcalc::base::types::MergedCell| {
            a.intersects(Rect { r1: m.row, c1: m.column, r2: m.last_row(), c2: m.last_column() })
        };
        if self.model.get_merged_cells(s)?.iter().any(hit) {
            return Err("区域里有合并单元格，不能排序，请先取消合并".into());
        }
        let model = self.model.get_model();
        let mut keys = vec![];
        for r in a.r1..=a.r2 {
            keys.push((model.get_cell_value_by_index(s, r, by)?, r));
        }
        let rank = |v: &CellValue| match v {
            CellValue::Number(_) => 0,
            CellValue::String(t) if t.is_empty() => 3,
            CellValue::String(_) => 1,
            CellValue::Boolean(_) => 2,
            CellValue::None => 3,
        };
        keys.sort_by(|(x, _), (y, _)| {
            let (rx, ry) = (rank(x), rank(y));
            if rx == 3 || ry == 3 {
                return rx.cmp(&ry); // 空白永远在最后
            }
            let o = rx.cmp(&ry).then_with(|| match (x, y) {
                (CellValue::Number(p), CellValue::Number(q)) => p.total_cmp(q),
                (CellValue::String(p), CellValue::String(q)) => p.to_lowercase().cmp(&q.to_lowercase()),
                (CellValue::Boolean(p), CellValue::Boolean(q)) => p.cmp(q),
                _ => std::cmp::Ordering::Equal,
            });
            if desc { o.reverse() } else { o }
        });
        // 每个单元格的数字格式也要跟着行走，否则混合格式的列会显示错
        let (mut rows, mut fmts) = (vec![], vec![]);
        for (i, (_, from)) in keys.iter().enumerate() {
            let to = a.r1 + i as i32;
            let mut row = vec![];
            for c in a.c1..=a.c2 {
                row.push(self.portable(s, *from, c, to)?);
                let f = self.model.get_cell_style(s, *from, c)?.num_fmt;
                if f != self.model.get_cell_style(s, to, c)?.num_fmt {
                    fmts.push((to, c, f));
                }
            }
            rows.push(row);
        }
        self.write(s, a.r1, a.c1, rows)?;
        for (r, c, f) in fmts {
            self.style(s, Rect { r1: r, c1: c, r2: r, c2: c }, "num_fmt", &f)?;
        }
        Ok(())
    }

    /// 单元格内容搬到另一行时要重新输入的文本，保证重新解析后类型不变。
    fn portable(&self, s: u32, r: i32, c: i32, to: i32) -> Res<String> {
        let content = self.model.get_cell_content(s, r, c)?;
        if content.starts_with('=') {
            return self.model.get_model().extend_to(s, r, c, to, c);
        }
        Ok(match self.model.get_model().get_cell_value_by_index(s, r, c)? {
            CellValue::Number(n) => n.to_string(),
            CellValue::String(t) if !t.is_empty() => {
                if content.starts_with('\'') || looks_typed(&t) { format!("'{t}") } else { t }
            }
            _ => content,
        })
    }
}

/// 其他软件存的文本编号可能没有“文本前缀”标记，复制、合并时会被当成数字重新解析。
/// 打开时统一补上标记。
fn keep_text(model: &mut Model) -> Res<()> {
    for cell in model.get_all_cells() {
        let (s, r, c) = (cell.index, cell.row, cell.column);
        if let CellValue::String(t) = model.get_cell_value_by_index(s, r, c)?
            && looks_typed(&t)
            && model.get_cell_formula(s, r, c)?.is_none()
            && matches!(model.get_cell_type(s, r, c)?, CellType::Text)
        {
            let mut style = model.get_style_for_cell(s, r, c)?;
            if !style.quote_prefix {
                style.quote_prefix = true;
                model.set_cell_style(s, r, c, &style)?;
            }
        }
    }
    Ok(())
}

fn flush_rows(s: &mut String, group: Option<(i32, i32, String)>) {
    if let Some((a, b, line)) = group
        && !line.is_empty()
    {
        let _ = writeln!(s, "rows {a}-{b}: {line}");
    }
}

fn count_ok(n: i32) -> Res<i32> {
    if (1..=100_000).contains(&n) { Ok(n) } else { Err("数量要在 1 到 100000 之间".into()) }
}

fn columns_of(s: &str) -> Res<(i32, i32)> {
    let r = parse_range(s)?;
    if r.full_rows() || r.width() > 1000 {
        return Err(format!("无效的列范围：{s}"));
    }
    Ok((r.c1, r.c2))
}

/// 直接输入会被解析成数字、公式、布尔等类型的文本。
fn looks_typed(t: &str) -> bool {
    t.starts_with(['=', '+', '-', '\'', '#', '.'])
        || t.chars().any(|c| c.is_ascii_digit())
        || t.eq_ignore_ascii_case("true")
        || t.eq_ignore_ascii_case("false")
}

/// CSV 里长数字（身份证、银行卡）和带前导零的编号按文本导入，避免丢精度。
fn csv_input(s: &str) -> String {
    let t = s.trim();
    let digits = !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit());
    if digits && (t.len() > 15 || (t.len() > 1 && t.starts_with('0'))) {
        format!("'{t}")
    } else {
        s.to_string()
    }
}

/// 引擎只认英文习惯，这里补上 ¥ 金额和“2026年1月5日”。
fn localize(v: &str) -> Option<(String, &'static str)> {
    let t = v.trim();
    if t.contains(['¥', '￥']) {
        let neg = t.starts_with('-');
        let n = t.trim_start_matches('-').trim_start_matches(['¥', '￥']).replace(',', "");
        let ok = !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit() || b == b'.');
        if ok && n.parse::<f64>().is_ok() {
            let fmt = if n.contains('.') { "\"¥\"#,##0.00" } else { "\"¥\"#,##0" };
            return Some((format!("{}{n}", if neg { "-" } else { "" }), fmt));
        }
    }
    if let Some((y, rest)) = t.split_once('年')
        && let Some((m, d)) = rest.split_once('月')
        && let Some(d) = d.strip_suffix('日')
        && y.len() == 4
        && [y, m, d].iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
    {
        return Some((format!("{y}-{m}-{d}"), "yyyy\"年\"m\"月\"d\"日\""));
    }
    None
}

/// 估算文字宽度，单位 em：中文按 1，其他按常见无衬线字体的平均值。
fn text_em(s: &str) -> f64 {
    s.chars()
        .map(|c| match c {
            '\u{2e80}'..='\u{ffef}' => 1.0,
            'm' | 'w' | 'M' | 'W' => 0.85,
            'A'..='Z' | '%' | '@' => 0.7,
            ' ' | ',' | '.' | ':' | 'i' | 'l' | 'j' | '\'' | '|' => 0.3,
            _ => 0.57,
        })
        .sum()
}

fn format_edits(p: &FormatProps) -> Res<Vec<(&'static str, String)>> {
    let mut v = vec![];
    for (path, on) in [
        ("font.b", p.bold),
        ("font.i", p.italic),
        ("font.u", p.underline),
        ("font.strike", p.strike),
        ("alignment.wrap_text", p.wrap),
    ] {
        if let Some(on) = on {
            v.push((path, on.to_string()));
        }
    }
    if let Some(n) = p.font_size {
        if !(1..=200).contains(&n) {
            return Err("字号要在 1 到 200 之间".into());
        }
        v.push(("font.size", n.to_string()));
    }
    for (path, c) in [("font.color", &p.font_color), ("fill.color", &p.fill_color)] {
        if let Some(c) = c {
            Color::from_param(c)?;
            v.push((path, c.clone()));
        }
    }
    if let Some(f) = &p.number_format {
        v.push(("num_fmt", if f.is_empty() { "general".into() } else { f.clone() }));
    }
    if let Some(a) = p.align {
        v.push(("alignment.horizontal", format!("{a:?}").to_lowercase()));
    }
    if let Some(a) = p.valign {
        v.push(("alignment.vertical", format!("{a:?}").to_lowercase()));
    }
    Ok(v)
}

fn dxf(h: &HighlightStyle) -> Res<Dxf> {
    let color = |c: &Option<String>| Color::from_param(c.as_deref().unwrap_or(""));
    let mut d = Dxf { font: None, fill: None, border: None, num_fmt: None, alignment: None };
    if h.font_color.is_some() || h.bold.is_some() {
        d.font = Some(DxfFont { strike: None, u: None, b: h.bold, i: None, sz: None, color: color(&h.font_color)? });
    }
    if h.fill_color.is_some() {
        d.fill = Some(Fill { color: color(&h.fill_color)? });
    }
    if d.font.is_none() && d.fill.is_none() {
        return Err("条件格式需要指定颜色或加粗".into());
    }
    Ok(d)
}

fn cf_rule(rule: &Rule) -> Res<CfRuleInput> {
    let stop_if_true = false;
    let hex = |c: &str| match Color::from_param(c)? {
        Color::None => Err("需要 #RRGGBB 颜色".to_string()),
        c => Ok(c),
    };
    let bare = |f: &str| f.trim().trim_start_matches('=').to_string();
    Ok(match rule {
        Rule::Compare { compare, value, value2, style } => {
            let operator = match compare {
                CompareOp::Equal => ValueOperator::Equal,
                CompareOp::NotEqual => ValueOperator::NotEqual,
                CompareOp::Greater => ValueOperator::GreaterThan,
                CompareOp::GreaterOrEqual => ValueOperator::GreaterThanOrEqual,
                CompareOp::Less => ValueOperator::LessThan,
                CompareOp::LessOrEqual => ValueOperator::LessThanOrEqual,
                CompareOp::Between => ValueOperator::Between,
            };
            if *compare == CompareOp::Between && value2.is_none() {
                return Err("between 需要 value2".into());
            }
            CfRuleInput::CellIs {
                operator,
                formula: bare(value),
                formula2: value2.as_deref().map(bare),
                format: dxf(style)?,
                stop_if_true,
            }
        }
        Rule::TextContains { text, style } => CfRuleInput::Text {
            operator: TextOperator::Contains,
            value: text.clone(),
            format: dxf(style)?,
            stop_if_true,
        },
        Rule::Duplicates { style } => CfRuleInput::DuplicateValues { format: dxf(style)?, stop_if_true },
        Rule::Top { count, percent, style } => CfRuleInput::Top10 {
            rank: *count,
            percent: percent.unwrap_or(false),
            format: dxf(style)?,
            stop_if_true,
        },
        Rule::Bottom { count, percent, style } => CfRuleInput::Bottom10 {
            rank: *count,
            percent: percent.unwrap_or(false),
            format: dxf(style)?,
            stop_if_true,
        },
        Rule::AboveAverage { style } => CfRuleInput::AboveAverage { format: dxf(style)?, stop_if_true },
        Rule::BelowAverage { style } => CfRuleInput::BelowAverage { format: dxf(style)?, stop_if_true },
        Rule::Formula { formula, style } => {
            CfRuleInput::Formula { formula: bare(formula), format: dxf(style)?, stop_if_true }
        }
        Rule::ColorScale { colors } => {
            let stops = match colors.len() {
                2 => vec![Cfvo::Min, Cfvo::Max],
                3 => vec![Cfvo::Min, Cfvo::Percentile(50.0), Cfvo::Max],
                _ => return Err("色阶需要 2 或 3 种颜色".into()),
            };
            let thresholds = stops
                .into_iter()
                .zip(colors)
                .map(|(cfvo, c)| Ok(ColorScaleThreshold { cfvo, color: hex(c)? }))
                .collect::<Res<_>>()?;
            CfRuleInput::ColorScale { thresholds }
        }
        Rule::DataBar { color } => CfRuleInput::DataBar {
            min: None,
            max: None,
            positive_color: hex(color)?,
            negative_color: Color::Rgb("#E5484D".into()),
            is_gradient: false,
            show_value: true,
        },
    })
}

fn glyph(i: &Icon) -> &'static str {
    match i {
        Icon::ArrowUp => "↑",
        Icon::ArrowRight => "→",
        Icon::ArrowDown => "↓",
        Icon::ArrowAngleUp => "↗",
        Icon::ArrowAngleDown => "↘",
        Icon::Circle => "●",
        Icon::TriangleUp => "△",
        Icon::TriangleDown => "▽",
        Icon::TriangleUpFilled => "▲",
        Icon::TriangleDownFilled => "▼",
        Icon::FlatRectangle => "▬",
        Icon::Rhombus => "◆",
        Icon::Flag => "⚑",
        Icon::Check => "✔",
        Icon::Cross => "✖",
        Icon::Exclamation => "!",
        Icon::Star => "★",
        Icon::Heart => "♥",
        Icon::ThumbsUp => "👍",
        Icon::ThumbsDown => "👎",
    }
}


/// 找出保存后会丢失的内容，打开文件时提醒用户。
pub fn unsupported_parts(bytes: &[u8]) -> Vec<&'static str> {
    let Ok(mut z) = zip::ZipArchive::new(Cursor::new(bytes)) else { return vec![] };
    let names: Vec<String> = z.file_names().filter_map(|n| Some(n.ok()?.into_owned())).collect();
    let mut out = vec![];
    for (needle, label) in [
        ("xl/charts/", "图表"),
        ("xl/media/", "图片"),
        ("xl/pivotTables/", "数据透视表"),
        ("vbaProject", "宏"),
        ("xl/comments", "批注"),
        ("xl/threadedComments", "批注"),
        ("xl/tables/", "表格样式（超级表）"),
    ] {
        if names.iter().any(|n| n.contains(needle)) && !out.contains(&label) {
            out.push(label);
        }
    }
    for n in names.iter().filter(|n| n.starts_with("xl/worksheets/sheet")) {
        let mut xml = Vec::new();
        if let Ok(f) = z.by_name(n) {
            let _ = std::io::Read::read_to_end(&mut std::io::Read::take(f, 200 << 20), &mut xml);
        }
        let xml = String::from_utf8_lossy(&xml);
        for (tag, label) in [("<dataValidations", "下拉列表/数据验证"), ("<autoFilter", "筛选")] {
            if xml.contains(tag) && !out.contains(&label) {
                out.push(label);
            }
        }
    }
    out
}

#[cfg(test)]
#[path = "workbook_tests.rs"]
mod tests;
