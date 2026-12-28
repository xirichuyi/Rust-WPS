use super::*;

fn ops(b: &mut Book, v: Value) {
    for o in v.as_array().unwrap() {
        let op: Op = serde_json::from_value(o.clone()).unwrap_or_else(|e| panic!("{o}: {e}"));
        b.apply(&op).unwrap_or_else(|e| panic!("{o}: {e}"));
    }
}

fn fails(b: &mut Book, v: Value) -> String {
    b.apply(&serde_json::from_value(v).unwrap()).unwrap_err()
}

fn t(b: &Book, a: &str) -> String {
    let (r, c) = parse_cell(a).unwrap();
    b.text(0, r, c).unwrap()
}

fn sample() -> Book {
    let mut b = Book::new("Asia/Shanghai").unwrap();
    ops(&mut b, json!([{"op": "set_cells", "sheet": "Sheet1", "start": "A1", "values": [
        ["编号", "姓名", "日期", "单价", "数量", "金额"],
        ["'003", "张三", "2026-01-31", 12.5, 4, "=D2*E2"],
        ["'001", "李四", "2025年3月5日", "¥1,200", 2, "=D3*E3"],
        ["'002", "王五", "2026/2/1", 8, null, "=D4*E4"],
    ]}]));
    b
}

#[test]
fn formulas_and_chinese_input() {
    let b = sample();
    assert_eq!(t(&b, "F2"), "50");
    assert_eq!(t(&b, "A2"), "003");
    assert_eq!(t(&b, "D3"), "¥1,200");
    assert_eq!(t(&b, "C3"), "2025年3月5日");
    assert_eq!(t(&b, "C2"), "2026-01-31");
}

#[test]
fn sort_keeps_types_and_formulas() {
    let mut b = sample();
    ops(&mut b, json!([{"op": "sort", "sheet": "Sheet1", "range": "A1:F4", "by": "A", "has_header": true}]));
    assert_eq!([t(&b, "A2"), t(&b, "B2"), t(&b, "C2"), t(&b, "D2"), t(&b, "F2")].join("|"),
               "001|李四|2025年3月5日|¥1,200|2400");
    assert_eq!(b.model.get_cell_content(0, 4, 6).unwrap(), "=D4*E4");
    assert_eq!([t(&b, "A4"), t(&b, "C4"), t(&b, "D4"), t(&b, "F4")].join("|"), "003|2026-01-31|12.5|50");
    assert!(matches!(b.model.get_cell_type(0, 2, 3).unwrap(), CellType::Number));
    assert!(matches!(b.model.get_cell_type(0, 2, 1).unwrap(), CellType::Text));
}

/// 每种操作都执行一遍，然后一次撤销必须完全回到原样，重做必须完全恢复。
#[test]
fn every_op_undoes_as_one_group() {
    let mut b = sample();
    let snap = |b: &Book| {
        let n = b.model.get_worksheets_properties().len() as u32;
        let area = [Rect { r1: 1, c1: 1, r2: 20, c2: 12 }];
        (0..n)
            .map(|s| {
                let mut m = b.meta(s).unwrap();
                for k in ["version", "dirty", "can_undo", "can_redo", "used"] {
                    m.as_object_mut().unwrap().remove(k);
                }
                // 默认尺寸的行列记录有没有都一样
                m["rows"].as_array_mut().unwrap().retain(|r| r[1] != json!(25.0) || r[2] == json!(true));
                m["cols"].as_array_mut().unwrap().retain(|r| r[2] != json!(90.0) || r[3] == json!(true));
                let v = b.view(s, &area).unwrap();
                let mut cells: Vec<String> = v["cells"].as_array().unwrap().iter()
                    .map(|c| format!("{:03}{:03}{}{}", c[0], c[1], v["styles"][c[2].as_u64().unwrap() as usize], c)
                        .replace(&format!("{},{},{},", c[0], c[1], c[2]), "")).collect();
                cells.sort();
                format!("{m}\n{}", cells.join("\n"))
            })
            .collect::<Vec<_>>()
            .join("\n----\n")
    };
    let before = snap(&b);
    b.begin_group();
    ops(&mut b, json!([
        {"op": "insert_rows", "sheet": "Sheet1", "at": 1, "count": 1},
        {"op": "set_cells", "sheet": "Sheet1", "start": "A1", "values": [["销售表"]]},
        {"op": "merge", "sheet": "Sheet1", "range": "A1:F1"},
        {"op": "format", "sheet": "Sheet1", "ranges": ["A1", "A2:F2"], "bold": true, "italic": true, "underline": true,
         "strike": false, "font_size": 16, "font_color": "#FFFFFF", "fill_color": "#1F4E79",
         "number_format": "general", "align": "center", "valign": "center", "wrap": true},
        {"op": "border", "sheet": "Sheet1", "ranges": ["A2:F5"], "kind": "all", "color": "#CCCCCC"},
        {"op": "border", "sheet": "Sheet1", "ranges": ["A5:F5"], "kind": "bottom", "line": "double"},
        {"op": "border", "sheet": "Sheet1", "ranges": ["B3"], "kind": "none"},
        {"op": "fill_formula", "sheet": "Sheet1", "range": "G3:G5", "formula": "=F3*1.1"},
        {"op": "auto_fill", "sheet": "Sheet1", "source": "E3:E4", "target": "E3:E8"},
        {"op": "column_width", "sheet": "Sheet1", "columns": "A:B", "width": 120},
        {"op": "autofit_columns", "sheet": "Sheet1", "columns": "C:F"},
        {"op": "row_height", "sheet": "Sheet1", "rows": "1", "height": 40},
        {"op": "freeze", "sheet": "Sheet1", "rows": 2, "columns": 1},
        {"op": "sort", "sheet": "Sheet1", "range": "A2:G5", "by": "F", "descending": true, "has_header": true},
        {"op": "copy", "sheet": "Sheet1", "range": "A3:B4", "to_sheet": "Sheet1", "to": "I3"},
        {"op": "copy", "sheet": "Sheet1", "range": "I3:J4", "to_sheet": "Sheet1", "to": "I7", "cut": true},
        {"op": "conditional_format", "sheet": "Sheet1", "range": "F3:F5", "rule": {"kind": "compare", "compare": "greater", "value": "60", "style": {"fill_color": "#FFC7CE"}}},
        {"op": "conditional_format", "sheet": "Sheet1", "range": "E3:E5", "rule": {"kind": "data_bar", "color": "#63BE7B"}},
        {"op": "conditional_format", "sheet": "Sheet1", "range": "D3:D5", "rule": {"kind": "color_scale", "colors": ["#FFFFFF", "#FF0000"]}},
        {"op": "conditional_format", "sheet": "Sheet1", "range": "A3:F5", "rule": {"kind": "formula", "formula": "=$E3>3", "style": {"bold": true}}},
        {"op": "clear_conditional_formats", "sheet": "Sheet1", "range": "D:D"},
        {"op": "grid_lines", "sheet": "Sheet1", "show": false},
        {"op": "insert_columns", "sheet": "Sheet1", "at": "B", "count": 1},
        {"op": "delete_columns", "sheet": "Sheet1", "at": "B", "count": 1},
        {"op": "delete_rows", "sheet": "Sheet1", "at": 5, "count": 1},
        {"op": "clear", "sheet": "Sheet1", "range": "G3:G4", "what": "all"},
        {"op": "clear", "sheet": "Sheet1", "range": "B3"},
        {"op": "unmerge", "sheet": "Sheet1", "range": "A1:F1"},
        {"op": "add_sheet", "name": "汇总"},
        {"op": "duplicate_sheet", "sheet": "Sheet1"},
        {"op": "rename_sheet", "sheet": "汇总", "name": "总结"},
        {"op": "delete_sheet", "sheet": "总结"},
    ]));
    b.end_group();
    let after = snap(&b);
    assert_ne!(before, after);
    b.undo().unwrap();
    assert_eq!(before, snap(&b));
    b.redo().unwrap();
    assert_eq!(after, snap(&b));
    b.undo().unwrap();
    b.undo().unwrap(); // sample() 里的写入
    assert!(!b.model.can_undo(), "引擎历史和分组计数对不上");
}

#[test]
fn failed_op_leaves_nothing_behind() {
    let mut b = sample();
    let v = b.view(0, &[Rect { r1: 1, c1: 1, r2: 9, c2: 9 }]).unwrap()["cells"].as_array().unwrap().len();
    fails(&mut b, json!({"op": "format", "sheet": "Sheet1", "ranges": ["H1", "bad!"], "bold": true}));
    assert_eq!(v, b.view(0, &[Rect { r1: 1, c1: 1, r2: 9, c2: 9 }]).unwrap()["cells"].as_array().unwrap().len());
    assert!(fails(&mut b, json!({"op": "merge", "sheet": "Sheet1", "range": "A1:B1"})).contains("丢数据"));
    assert!(fails(&mut b, json!({"op": "delete_sheet", "sheet": "Sheet1"})).contains("至少"));
    assert!(fails(&mut b, json!({"op": "clear", "sheet": "没有", "range": "A1"})).contains("Sheet1"));
    b.undo().unwrap();
    assert!(!b.model.can_undo());
}

#[test]
fn xlsx_roundtrip_keeps_formatting() {
    let mut b = sample();
    ops(&mut b, json!([
        {"op": "format", "sheet": "Sheet1", "ranges": ["A1:F1"], "bold": true, "fill_color": "#1F4E79", "font_color": "#FFFFFF", "align": "center"},
        {"op": "format", "sheet": "Sheet1", "ranges": ["D2:D4"], "number_format": "#,##0.00"},
        {"op": "border", "sheet": "Sheet1", "ranges": ["A1:F4"], "kind": "all"},
        {"op": "merge", "sheet": "Sheet1", "range": "A6:C6"},
        {"op": "freeze", "sheet": "Sheet1", "rows": 1, "columns": 0},
        {"op": "conditional_format", "sheet": "Sheet1", "range": "F2:F4", "rule": {"kind": "data_bar", "color": "#63BE7B"}},
    ]));
    let bytes = b.to_xlsx().unwrap();
    assert!(unsupported_parts(&bytes).is_empty());
    let c = Book::from_xlsx(&bytes, "Asia/Shanghai").unwrap();
    assert_eq!(b.describe(0, parse_range("A1:F6").unwrap(), true).unwrap(),
               c.describe(0, parse_range("A1:F6").unwrap(), true).unwrap());
    let (m, n) = (b.meta(0).unwrap(), c.meta(0).unwrap());
    assert_eq!((&m["merges"], &m["frozen"]), (&n["merges"], &n["frozen"]));
}

#[test]
fn csv_gbk_and_long_ids() {
    let (bytes, _, _) = encoding_rs::GB18030.encode("姓名,身份证\n张三,110101199001011234\n李四,\n");
    let b = Book::from_csv(&bytes, "UTC").unwrap();
    assert_eq!(t(&b, "A2"), "张三");
    assert_eq!(t(&b, "B2"), "110101199001011234");
    assert_eq!(t(&b, "A3"), "李四");
    assert!(!b.undo.iter().any(|_| true));
}

/// 引擎补丁的回归测试：移动行列、复制都不能把文本编号变成数字。
#[test]
fn text_ids_survive_moves() {
    const ID: &str = "110101199001011234";
    let mut b = Book::new("UTC").unwrap();
    ops(&mut b, json!([
        {"op": "set_cells", "sheet": "Sheet1", "start": "A1", "values": [[format!("'{ID}"), "'003", "=B1&\"x\""]]},
        {"op": "insert_rows", "sheet": "Sheet1", "at": 1, "count": 2},
        {"op": "insert_columns", "sheet": "Sheet1", "at": "A", "count": 1},
    ]));
    assert_eq!([t(&b, "B3"), t(&b, "C3"), t(&b, "D3")].join("|"), format!("{ID}|003|003x"));
    ops(&mut b, json!([
        {"op": "delete_rows", "sheet": "Sheet1", "at": 1, "count": 1},
        {"op": "copy", "sheet": "Sheet1", "range": "B2:D2", "to_sheet": "Sheet1", "to": "B5"},
        {"op": "merge", "sheet": "Sheet1", "range": "B5:B6"},
    ]));
    let c = Book::from_xlsx(&b.to_xlsx().unwrap(), "UTC").unwrap();
    for b in [&b, &c] {
        assert_eq!([t(b, "B5"), t(b, "C5"), t(b, "D5")].join("|"), format!("{ID}|003|003x"));
    }
}
