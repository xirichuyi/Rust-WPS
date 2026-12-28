//! 所有能修改表格的操作。界面和 AI 走的是同一套指令。
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Scalar {
    Text(String),
    Number(f64),
    Bool(bool),
    Empty(()),
}

impl Scalar {
    pub fn input(&self) -> String {
        match self {
            Scalar::Text(s) => s.clone(),
            Scalar::Number(n) => n.to_string(),
            Scalar::Bool(b) => if *b { "TRUE" } else { "FALSE" }.into(),
            Scalar::Empty(()) => String::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, JsonSchema, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum ClearWhat {
    #[default]
    Contents,
    Formats,
    All,
}

#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum HAlign {
    General,
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum VAlign {
    Top,
    Center,
    Bottom,
}

/// Only the properties that are present are changed.
#[derive(Clone, Debug, Default, Deserialize, JsonSchema)]
pub struct FormatProps {
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub underline: Option<bool>,
    pub strike: Option<bool>,
    /// Points, 1-200
    pub font_size: Option<i32>,
    /// "#RRGGBB"; empty string resets to automatic
    pub font_color: Option<String>,
    /// Background "#RRGGBB"; empty string removes the fill
    pub fill_color: Option<String>,
    /// Excel number format code, e.g. "#,##0.00", "0.0%", "yyyy-mm-dd", "general"
    pub number_format: Option<String>,
    pub align: Option<HAlign>,
    pub valign: Option<VAlign>,
    pub wrap: Option<bool>,
}

#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum BorderKind {
    All,
    Outer,
    Inner,
    Top,
    Bottom,
    Left,
    Right,
    None,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, JsonSchema, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum LineStyle {
    #[default]
    Thin,
    Medium,
    Thick,
    Double,
    Dotted,
}

#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum CompareOp {
    Equal,
    NotEqual,
    Greater,
    GreaterOrEqual,
    Less,
    LessOrEqual,
    Between,
}

#[derive(Clone, Debug, Default, Deserialize, JsonSchema)]
pub struct HighlightStyle {
    /// "#RRGGBB"
    pub font_color: Option<String>,
    /// "#RRGGBB"
    pub fill_color: Option<String>,
    pub bold: Option<bool>,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Rule {
    Compare {
        compare: CompareOp,
        /// A number, a quoted string such as "\"Yes\"", or a formula without "="
        value: String,
        /// Upper bound, for between only
        value2: Option<String>,
        style: HighlightStyle,
    },
    TextContains { text: String, style: HighlightStyle },
    Duplicates { style: HighlightStyle },
    Top { count: u32, percent: Option<bool>, style: HighlightStyle },
    Bottom { count: u32, percent: Option<bool>, style: HighlightStyle },
    AboveAverage { style: HighlightStyle },
    BelowAverage { style: HighlightStyle },
    /// Formula written relative to the top-left cell of the range, starting with "="; use it to highlight whole rows
    Formula { formula: String, style: HighlightStyle },
    /// 2 or 3 colors, from lowest to highest
    ColorScale { colors: Vec<String> },
    DataBar { color: String },
}

/// `sheet` is always the sheet name. Ranges use A1 notation without a sheet prefix:
/// "B2", "A1:F20", whole columns "A:C" or whole rows "1:1".
#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Op {
    /// Write a rectangle of values from its top-left cell. Overwrites every cell of the rectangle.
    /// Strings are parsed as if typed: "=SUM(A1:A3)" is a formula, "12%" a percentage, "2026-01-31" a date.
    /// Prefix with ' to keep digits as text (phone numbers, IDs, leading zeros). Formatting is kept.
    SetCells { sheet: String, start: String, values: Vec<Vec<Scalar>> },
    /// Put a formula in every cell of a range. Write it for the top-left cell;
    /// relative references shift for the others, as when dragging the fill handle.
    FillFormula { sheet: String, range: String, formula: String },
    /// Extend a source range to a larger target range that contains it (series, formulas and formats)
    AutoFill { sheet: String, source: String, target: String },
    Clear { sheet: String, range: String, #[serde(default)] what: ClearWhat },
    /// Change formatting of one or more ranges
    Format { sheet: String, ranges: Vec<String>, #[serde(flatten)] props: FormatProps },
    /// Draw or remove borders. "none" removes all borders of the range.
    Border {
        sheet: String,
        ranges: Vec<String>,
        kind: BorderKind,
        #[serde(default)]
        line: LineStyle,
        /// "#RRGGBB", default black
        color: Option<String>,
    },
    /// Column width in pixels (default 90). `columns` such as "A" or "B:D".
    ColumnWidth { sheet: String, columns: String, width: f64 },
    /// Fit column widths to their contents
    AutofitColumns { sheet: String, columns: String },
    /// Row height in pixels (default 25). `rows` such as "1" or "2:20".
    RowHeight { sheet: String, rows: String, height: f64 },
    /// Merge a range into one centered cell. At most one cell of the range may have content.
    Merge { sheet: String, range: String },
    Unmerge { sheet: String, range: String },
    /// Insert empty rows above row `at`
    InsertRows { sheet: String, at: i32, count: i32 },
    /// Delete `count` rows starting at row `at`
    DeleteRows { sheet: String, at: i32, count: i32 },
    /// Insert empty columns before column `at` (a letter)
    InsertColumns { sheet: String, at: String, count: i32 },
    /// Delete `count` columns starting at column `at` (a letter)
    DeleteColumns { sheet: String, at: String, count: i32 },
    /// Freeze the first rows/columns; 0 unfreezes
    Freeze { sheet: String, rows: i32, columns: i32 },
    /// Sort the rows of a range by one of its columns
    Sort {
        sheet: String,
        range: String,
        /// Column letter
        by: String,
        #[serde(default)]
        descending: bool,
        /// The first row of the range is a header and stays in place
        #[serde(default)]
        has_header: bool,
    },
    /// Copy (or move, when cut is true) a range with formats and formulas to another place
    Copy {
        sheet: String,
        range: String,
        to_sheet: String,
        /// Top-left target cell
        to: String,
        #[serde(default)]
        cut: bool,
    },
    AddSheet { name: Option<String> },
    RenameSheet { sheet: String, name: String },
    DuplicateSheet { sheet: String },
    DeleteSheet { sheet: String },
    ConditionalFormat { sheet: String, range: String, rule: Rule },
    /// Remove every conditional formatting rule that touches the range
    ClearConditionalFormats { sheet: String, range: String },
    GridLines { sheet: String, show: bool },
}
