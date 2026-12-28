//! A1 记法的解析与格式化。
use ironcalc::base::expressions::types::Area;

pub const MAX_ROW: i32 = 1_048_576;
pub const MAX_COL: i32 = 16_384;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub r1: i32,
    pub c1: i32,
    pub r2: i32,
    pub c2: i32,
}

impl Rect {
    pub fn area(self, sheet: u32) -> Area {
        Area { sheet, row: self.r1, column: self.c1, width: self.width(), height: self.height() }
    }
    pub fn width(self) -> i32 {
        self.c2 - self.c1 + 1
    }
    pub fn height(self) -> i32 {
        self.r2 - self.r1 + 1
    }
    pub fn full_columns(self) -> bool {
        self.r1 == 1 && self.r2 == MAX_ROW
    }
    pub fn full_rows(self) -> bool {
        self.c1 == 1 && self.c2 == MAX_COL
    }
    pub fn cells(self) -> i64 {
        self.width() as i64 * self.height() as i64
    }
    /// 整行、整列截到已用区域，普通区域原样返回。
    pub fn clamp(self, last_row: i32, last_col: i32) -> Rect {
        Rect {
            r2: if self.full_columns() { last_row.max(1) } else { self.r2 },
            c2: if self.full_rows() { last_col.max(1) } else { self.c2 },
            ..self
        }
    }
    pub fn intersects(self, o: Rect) -> bool {
        self.r1 <= o.r2 && o.r1 <= self.r2 && self.c1 <= o.c2 && o.c1 <= self.c2
    }
}

pub fn col_name(mut c: i32) -> String {
    let mut s = Vec::new();
    while c > 0 {
        c -= 1;
        s.push(b'A' + (c % 26) as u8);
        c /= 26;
    }
    s.reverse();
    String::from_utf8(s).unwrap_or_default()
}

pub fn parse_col(s: &str) -> Result<i32, String> {
    let bad = || format!("无效的列：{s}");
    let t = s.trim().trim_start_matches('$');
    if t.is_empty() || t.len() > 3 {
        return Err(bad());
    }
    let mut n = 0;
    for b in t.bytes() {
        if !b.is_ascii_alphabetic() {
            return Err(bad());
        }
        n = n * 26 + (b.to_ascii_uppercase() - b'A') as i32 + 1;
    }
    if n > MAX_COL { Err(bad()) } else { Ok(n) }
}

/// 返回 (列, 行)，缺少的部分为 None，例如 "A" 或 "3"。
fn parse_end(s: &str) -> Result<(Option<i32>, Option<i32>), String> {
    let t = s.trim().replace('$', "");
    let split = t.find(|c: char| c.is_ascii_digit()).unwrap_or(t.len());
    let (c, r) = t.split_at(split);
    let col = if c.is_empty() { None } else { Some(parse_col(c)?) };
    let row = if r.is_empty() {
        None
    } else {
        match r.parse::<i32>() {
            Ok(n) if (1..=MAX_ROW).contains(&n) => Some(n),
            _ => return Err(format!("无效的单元格引用：{s}")),
        }
    };
    if col.is_none() && row.is_none() {
        return Err("区域不能为空".into());
    }
    Ok((col, row))
}

/// 支持 A1、A1:C9、A:C、2:5。
pub fn parse_range(s: &str) -> Result<Rect, String> {
    let (a, b) = s.split_once(':').unwrap_or((s, s));
    let bad = || format!("无效的区域：{s}");
    let rect = match (parse_end(a)?, parse_end(b)?) {
        ((Some(c1), Some(r1)), (Some(c2), Some(r2))) => {
            Rect { r1: r1.min(r2), c1: c1.min(c2), r2: r1.max(r2), c2: c1.max(c2) }
        }
        ((Some(c1), None), (Some(c2), None)) => {
            Rect { r1: 1, c1: c1.min(c2), r2: MAX_ROW, c2: c1.max(c2) }
        }
        ((None, Some(r1)), (None, Some(r2))) => {
            Rect { r1: r1.min(r2), c1: 1, r2: r1.max(r2), c2: MAX_COL }
        }
        _ => return Err(bad()),
    };
    Ok(rect)
}

pub fn parse_cell(s: &str) -> Result<(i32, i32), String> {
    match parse_end(s)? {
        (Some(c), Some(r)) => Ok((r, c)),
        _ => Err(format!("无效的单元格：{s}")),
    }
}

pub fn cell_name(r: i32, c: i32) -> String {
    format!("{}{r}", col_name(c))
}

pub fn rect_name(r: Rect) -> String {
    if r.r1 == r.r2 && r.c1 == r.c2 {
        return cell_name(r.r1, r.c1);
    }
    format!("{}:{}", cell_name(r.r1, r.c1), cell_name(r.r2, r.c2))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_forms() {
        assert_eq!(parse_range("B2").unwrap(), Rect { r1: 2, c1: 2, r2: 2, c2: 2 });
        assert_eq!(parse_range("c9:$A$1").unwrap(), Rect { r1: 1, c1: 1, r2: 9, c2: 3 });
        assert!(parse_range("A:C").unwrap().full_columns());
        assert!(parse_range("2:5").unwrap().full_rows());
        for bad in ["", "A1:B", "1A", "XFE1", "A0", "工资", "A1:B2:C3"] {
            assert!(parse_range(bad).is_err(), "{bad}");
        }
        for c in [1, 26, 27, 702, 703, MAX_COL] {
            assert_eq!(parse_col(&col_name(c)).unwrap(), c);
        }
    }
}
