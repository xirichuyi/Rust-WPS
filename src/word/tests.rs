use crate::word::model::{Run, Section};
use serde_json::json;

use super::*;

const BODY: &str = r##"<w:p><w:pPr><w:pStyle w:val="1"/><w:keepLines/></w:pPr><w:bookmarkStart w:id="0" w:name="_Toc1"/><w:r><w:t>第一章</w:t></w:r><w:bookmarkEnd w:id="0"/></w:p><w:p><w:pPr><w:ind w:firstLineChars="200" w:firstLine="480"/><w:jc w:val="both"/></w:pPr><w:r><w:rPr><w:spacing w:val="10"/><w:b/></w:rPr><w:t>加粗</w:t></w:r><w:r><w:t xml:space="preserve"> 普通</w:t><w:tab/><w:t>后</w:t><w:br/></w:r><w:ins w:id="5" w:author="x"><w:r><w:t>插入</w:t></w:r></w:ins><w:del w:id="6" w:author="x"><w:r><w:delText>删掉</w:delText></w:r></w:del><m:oMath xmlns:m="http://schemas.openxmlformats.org/officeDocument/2006/math"><m:r><m:t>a+b</m:t></m:r></m:oMath></w:p><w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText>TOC \o</w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>目录一</w:t></w:r></w:p><w:p><w:r><w:t>目录二</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p><w:p><w:pPr><w:jc w:val="left"/><w:sectPr><w:pgSz w:w="16838" w:h="11906"/></w:sectPr></w:pPr></w:p><w:sdt><w:sdtPr><w:id w:val="9"/></w:sdtPr><w:sdtContent><w:p><w:r><w:t>控件</w:t></w:r></w:p></w:sdtContent></w:sdt><w:tbl><w:tblPr><w:tblStyle w:val="Grid"/><w:tblW w:w="0" w:type="auto"/></w:tblPr><w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="3000"/><w:gridCol w:w="1000"/></w:tblGrid><w:tr><w:tc><w:tcPr><w:tcW w:w="2000" w:type="dxa"/><w:vMerge w:val="restart"/></w:tcPr><w:p><w:r><w:t>合并</w:t></w:r></w:p></w:tc><w:tc><w:tcPr><w:gridSpan w:val="2"/><w:shd w:val="clear" w:fill="FFEE00"/></w:tcPr><w:p><w:r><w:t>宽</w:t></w:r></w:p></w:tc></w:tr><w:tr><w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p/></w:tc><w:tc><w:p><w:r><w:t>甲</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>乙</w:t></w:r></w:p></w:tc></w:tr></w:tbl><w:p><w:r><w:t>结尾</w:t></w:r></w:p>"##;

fn sample() -> Word {
    Word::open(&template(BODY).write().unwrap()).unwrap()
}
fn xml(w: &Word) -> String {
    Package::open(&w.to_docx().unwrap()).unwrap().text("word/document.xml").unwrap()
}
/// 去掉顶层内容的 k，强制全部重新生成。
fn rebuilt(w: &mut Word) -> String {
    w.doc.content.iter_mut().for_each(|n| {
        n.attrs.remove("k");
    });
    xml(w)
}

#[test]
fn untouched_document_keeps_every_byte() {
    let w = sample();
    assert_eq!(xml(&w), template(BODY).text("word/document.xml").unwrap());
}

#[test]
fn regenerated_document_reads_back_the_same() {
    let mut w = sample();
    let kinds: Vec<&str> = w.doc.content.iter().map(|n| n.kind.as_str()).collect();
    assert_eq!(kinds, ["para", "para", "toc", "para", "sect", "group", "table", "para"]);
    let x = rebuilt(&mut w);
    for keep in ["keepLines", "_Toc1", "w:spacing w:val=\"10\"", "<w:ins ", "delText", "oMath", "instrText", "16838", "w:sdtPr", "vMerge w:val=\"restart\"", "gridSpan w:val=\"2\"", "FFEE00"] {
        assert!(x.contains(keep), "丢了 {keep}: {x}");
    }
    let mut again = Word::open(&w.to_docx().unwrap()).unwrap();
    let t = &w.doc.content[6];
    assert_eq!(t.content[1].content.len(), 2); // 第一列被纵向合并盖住
    t.walk(&mut |n| assert_ne!(n.kind, "rawblock"));
    assert_eq!((x.matches("<w:tc>").count(), x.matches("<w:tcPr>").count()), (5, 5));
    // 编号会变，只比较可见内容
    let strip = |w: &mut Word| {
        w.doc.walk_mut(&mut |n| {
            for k in ["k", "x", "pre", "post"] {
                n.attrs.remove(k);
            }
            n.marks.iter_mut().for_each(|m| {
                m.attrs.remove("x");
            });
        });
        w.doc.content.clone()
    };
    let (a, b) = (strip(&mut w), strip(&mut again));
    for (a, b) in a.iter().zip(&b) {
        assert_eq!(a, b);
    }
    assert_eq!(a.iter().map(Node::plain).collect::<Vec<_>>(), b.iter().map(Node::plain).collect::<Vec<_>>());
}

#[test]
fn ai_operations_apply_and_round_trip() {
    let mut w = sample();
    let text = w.describe(1, 99, true, 9999).unwrap();
    assert!(text.contains("[1] <heading 1> 第一章") && text.contains("[7.2.1.1] 甲"), "{text}");
    w.apply(vec![
        json!({"op": "define_style", "style": "标题1", "text": {"size": 18, "chinese_font": "黑体", "color": "#1F4E79"}, "paragraph": {"align": "center"}}),
        json!({"op": "insert", "after": "1", "blocks": [
            {"text": "新段 **重点** <&>"}, {"text": "一", "list": "number"}, {"text": "二", "list": "number"},
            {"table": [["项", "值"], ["a", "1"]]}, {"text": "小节", "style": "heading 2"}]}),
        json!({"op": "replace_text", "targets": ["all"], "find": "粗 普", "replace": "体"}),
        json!({"op": "format_text", "targets": ["2"], "find": "通", "size": 20, "highlight": "#FFFF00"}),
        json!({"op": "format_paragraph", "targets": ["7.2", "8"], "align": "right", "line_exact": 28}),
        json!({"op": "delete", "targets": ["6"]}),
        json!({"op": "move", "targets": ["8"], "after": "0"}),
        json!({"op": "page_setup", "margins": [3.7, 2.6, 3.5, 2.8], "header": "页眉", "page_numbers": true, "landscape": true}),
    ])
    .unwrap();
    let r = Word::open(&w.to_docx().unwrap()).unwrap();
    let texts: Vec<String> = r.doc.content.iter().map(Node::plain).collect();
    assert_eq!(texts[..8], ["结尾", "第一章", "新段 重点 <&>", "一", "二", "项值a1", "小节", "加体通\t后\n插入删掉a+b"].map(String::from), "{texts:?}");
    let a = r.attrs().unwrap();
    let h1 = a.effective(Some("1"));
    assert_eq!((h1.1.size, h1.1.color.as_deref(), h1.0.align.as_deref()), (Some(18.0), Some("#1F4E79"), Some("center")));
    assert_eq!((a.page.header.as_str(), a.page.page_num, a.page.w > a.page.h, a.page.top), ("页眉", true, true, 104.9));
    let n = r.doc.content[3].para().num.unwrap();
    assert_eq!(a.nums.iter().find(|x| x.id == n).unwrap().levels[0].fmt, "decimal");
    assert!(r.doc.content.iter().all(|n| !n.attrs.contains_key("_id")));
}

#[test]
fn failed_operation_is_rolled_back() {
    let mut w = sample();
    let e = w
        .apply(vec![
            json!({"op": "set_text", "target": "1", "text": "改好的"}),
            json!({"op": "delete", "targets": ["8", "99"]}),
            json!({"op": "set_text", "target": "8", "text": "不该执行"}),
        ])
        .unwrap_err();
    assert!(e.contains("Operation 2 of 3"), "{e}");
    assert_eq!((w.doc.content[0].plain(), w.doc.content[7].plain()), ("改好的".into(), "结尾".into()));
    assert!(w.apply(vec![json!({"op": "set_text", "target": "2", "text": "会丢公式"})]).is_err());
}

#[test]
fn styles_and_lists_without_parts() {
    // 没有样式表和编号表的最小文档
    let mut p = template("<w:p><w:r><w:t>a</w:t></w:r></w:p>");
    p.files.retain(|f| f.0 != "word/styles.xml");
    let mut w = Word::open(&p.write().unwrap()).unwrap();
    w.apply(vec![
        json!({"op": "format_paragraph", "targets": ["1"], "style": "heading 1", "list": "bullet"}),
        json!({"op": "define_style", "style": "Normal", "text": {"size": 12}}),
    ])
    .unwrap();
    let r = Word::open(&w.to_docx().unwrap()).unwrap();
    let a = r.attrs().unwrap();
    assert_eq!(a.style(r.doc.content[0].str("style").unwrap()).unwrap().name, "heading 1");
    assert_eq!((a.nums.len(), a.effective(None).1.size), (1, Some(12.0)));
}

#[test]
fn rejects_bad_input() {
    assert!(Word::open(b"hello").is_err());
    let mut w = sample();
    let p = |v: Value| serde_json::from_value::<Patch>(v).unwrap();
    assert_eq!(w.patch(p(json!({"version": 9, "from": 0, "to": 1, "nodes": []}))).unwrap_err(), "conflict");
    assert!(w.patch(p(json!({"version": 1, "from": 0, "to": 1, "nodes": [{"type": "script"}]}))).is_err());
    assert_eq!(w.patch(p(json!({"version": 1, "from": 0, "to": 7, "nodes": []}))).unwrap(), 2);
    assert!(w.add_image(b"<svg/>").is_err());
    assert!(w.image("word/document.xml").is_none());
    let t = Word::open(&Word::from_text(&encoding_rs::GB18030.encode("你好\n第二行").0).unwrap()).unwrap();
    assert_eq!(t.doc.content[0].plain(), "你好");
}

/// 小模板：封面、摘要、目录、分节、自动编号的章、手打的图表题、参考文献、致谢。
fn tpl_doc() -> Vec<u8> {
    let p = |ppr: &str, t: &str| format!("<w:p><w:pPr>{ppr}</w:pPr><w:r><w:t>{t}</w:t></w:r></w:p>");
    let num = |l: i32| format!("<w:pStyle w:val=\"{}\"/><w:numPr><w:ilvl w:val=\"{l}\"/><w:numId w:val=\"7\"/></w:numPr>", l + 1);
    let field = |k: &str| format!("<w:r><w:fldChar w:fldCharType=\"{k}\"/></w:r>");
    let cell = |t: &str| format!("<w:tc><w:tcPr><w:tcW w:w=\"2000\" w:type=\"dxa\"/></w:tcPr><w:p><w:r><w:t>{t}</w:t></w:r></w:p></w:tc>");
    let table = |pr: &str, rows: &[[&str; 2]]| format!("<w:tbl><w:tblPr>{pr}</w:tblPr><w:tblGrid><w:gridCol w:w=\"2000\"/><w:gridCol w:w=\"2000\"/></w:tblGrid>{}</w:tbl>", rows.iter().map(|r| format!("<w:tr>{}{}</w:tr>", cell(r[0]), cell(r[1]))).collect::<String>());
    let body = [
        table("", &[["题　目", "××××"], ["学号", "××××"]]),
        p("<w:sectPr><w:pgNumType w:fmt=\"lowerRoman\"/></w:sectPr>", "封面"),
        p("<w:jc w:val=\"center\"/>", "摘　要"),
        p("<w:ind w:firstLineChars=\"200\"/>", "这里写摘要的示例内容。"),
        "<w:p><w:r><w:rPr><w:b/></w:rPr><w:t>关键词：</w:t></w:r><w:r><w:t>甲；乙</w:t></w:r></w:p>".into(),
        p("", "目录"),
        format!("<w:p><w:pPr><w:ind w:left=\"11\"/></w:pPr>{}<w:r><w:instrText> TOC \\o \"1-3\" \\u </w:instrText></w:r>{}<w:r><w:t>第一章 旧标题</w:t></w:r><w:r><w:tab/><w:t>1</w:t></w:r>{}</w:p>", field("begin"), field("separate"), field("end")),
        p(&num(0), "旧标题"),
        p(&num(1), "旧小节"),
        p("<w:spacing w:line=\"400\" w:lineRule=\"exact\"/><w:ind w:firstLineChars=\"200\"/>", "模板正文的示例段落，这种写法字数最多，应当被选作正文样板。"),
        p("<w:jc w:val=\"center\"/><w:spacing w:before=\"111\"/>", "表1.1 旧表"),
        table("<w:tblBorders><w:top w:val=\"single\"/><w:bottom w:val=\"single\"/></w:tblBorders>", &[["a", "b"], ["c", "d"]]),
        p("<w:sectPr><w:pgNumType w:start=\"1\"/></w:sectPr>", ""),
        p("<w:jc w:val=\"center\"/><w:outlineLvl w:val=\"0\"/>", "参考文献"),
        p("<w:ind w:hanging=\"300\" w:left=\"300\"/>", "[1] 旧文献"),
        p("<w:jc w:val=\"center\"/><w:outlineLvl w:val=\"0\"/>", "致　谢"),
        p("", "感谢示例"),
    ];
    let mut p = template(&body.concat());
    let lvl = |i: i32, f: &str, t: &str| format!("<w:lvl w:ilvl=\"{i}\"><w:start w:val=\"1\"/><w:numFmt w:val=\"{f}\"/>{}<w:lvlText w:val=\"{t}\"/></w:lvl>", if i > 0 { "<w:isLgl/>" } else { "" });
    p.set("word/numbering.xml", format!("<w:numbering xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:abstractNum w:abstractNumId=\"0\">{}{}</w:abstractNum><w:num w:numId=\"7\"><w:abstractNumId w:val=\"0\"/></w:num></w:numbering>", lvl(0, "chineseCounting", "第%1章"), lvl(1, "decimal", "%1.%2")));
    p.part_type("word/numbering.xml", "numbering");
    p.rel("numbering", "numbering.xml", false);
    p.write().unwrap()
}

#[test]
fn template_restyles_a_messy_paper() {
    let p = |t: &str| format!("<w:p><w:r><w:t>{t}</w:t></w:r></w:p>");
    let big = |t: &str| format!("<w:p><w:r><w:rPr><w:b/><w:sz w:val=\"40\"/></w:rPr><w:t>{t}</w:t></w:r></w:p>");
    let note = "<w:p><w:r><w:rPr><w:rFonts w:eastAsia=\"楷体\"/><w:color w:val=\"FF0000\"/></w:rPr><w:t xml:space=\"preserve\">　　第一段见图1-2和表 1-1，</w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t>重点</w:t></w:r><w:r><w:rPr><w:vertAlign w:val=\"superscript\"/></w:rPr><w:t>[1]</w:t></w:r><w:r><w:footnoteReference w:id=\"4\"/></w:r><m:oMath xmlns:m=\"http://schemas.openxmlformats.org/officeDocument/2006/math\"><m:r><m:t>x</m:t></m:r></m:oMath></w:p>";
    let table = "<w:tbl><w:tblPr/><w:tblGrid><w:gridCol w:w=\"9000\"/><w:gridCol w:w=\"9000\"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>甲</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>乙</w:t></w:r></w:p></w:tc></w:tr></w:tbl>";
    let body = [
        big("我的论文题目"), p("学号：2026001"), p("摘要"), p("我的摘要。"), p("关键词是说明，不是关键词"), p("关键词: 一，二"),
        big("1 绪论"), note.into(), big("1.1 背景"), p("第二段。"), table.into(), "<w:p><w:pPr><w:jc w:val=\"center\"/></w:pPr><w:r><w:t>表1-1 数据</w:t></w:r></w:p>".into(),
        big("2 方法"), p("第三段。"), big("参考文献"), p("[1] 甲. 书[M]."), p("[2] 乙. 文[J]."), big("附录A 代码"), p("附录内容"), big("致谢"), p("谢谢。"),
    ];
    let mut s = template(&body.concat());
    s.set("word/footnotes.xml", "<w:footnotes xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:footnote w:id=\"4\"><w:p><w:r><w:t>脚注内容</w:t></w:r></w:p></w:footnote></w:footnotes>");
    let src = Word::open(&s.write().unwrap()).unwrap();
    let (bytes, report) = template::apply(&src, &tpl_doc()).unwrap();
    let r = Word::open(&bytes).unwrap();
    let a = r.attrs().unwrap();
    let text: Vec<String> = r.doc.content.iter().map(Node::plain).collect();
    let all = text.join("\n");
    for gone in ["示例", "旧", "××××绪", "1 绪论", "表1-1", "图1-2 "] {
        assert!(!all.replace("第一章 旧", "").contains(gone), "{gone}: {all}");
    }
    let at = |t: &str| text.iter().position(|x| x == t).unwrap_or_else(|| panic!("没有 {t}: {all}"));
    let labels = number::labels(&a, &r.doc.content);
    assert_eq!((labels[at("绪论")].as_str(), labels[at("背景")].as_str(), labels[at("方法")].as_str()), ("第一章", "1.1", "第二章"));
    assert!(text[0].contains("我的论文题目") && text[0].contains("2026001"));
    let kw = r.doc.content.iter().find(|n| n.plain() == "关键词：一；二").unwrap();
    assert_eq!(Run::from_marks(&kw.content[0].marks).b, Some(true));
    // 正文用样板的行距和缩进，去掉手工空格、字体和颜色，留下加粗和上标
    let b = &r.doc.content[at("绪论") + 1];
    assert!(b.plain().starts_with("第一段见图1-2和表1.1，重点[1]"), "{}", b.plain()); // 图1-2 不存在，不乱改
    assert_eq!((b.para().line_pt, b.para().first_ch), (Some(20.0), Some(2.0)));
    let run = |t: &str| Run::from_marks(&b.content.iter().find(|c| c.plain().contains(t)).unwrap().marks);
    assert_eq!((run("第一段"), run("重点").b, run("[1]").va), (Run::default(), Some(true), Some("super".into())));
    assert!(b.content.iter().any(|c| c.str("label") == Some("公式")));
    let pkg = Package::open(&bytes).unwrap();
    assert!(pkg.text("word/footnotes.xml").unwrap().contains("脚注内容"));
    // 表题挪到表上方，表格用三线表且不超出版心
    let t = at("表1.1 数据") + 1;
    assert_eq!((r.doc.content[t].kind.as_str(), r.doc.content[t].str("bd"), r.doc.content[t - 1].para().before), ("table", Some("101000"), Some(5.55)));
    let w: f64 = r.doc.content[t].content[0].content.iter().map(|c| c.attrs["colwidth"][0].as_f64().unwrap() * 0.75).sum();
    assert!(w <= a.page.w - a.page.left - a.page.right + 1.0);
    // 参考文献、附录、致谢的顺序；页码在正文重新开始的分节还在
    assert!(at("[1] 甲. 书[M].") < at("附录A 代码") && at("附录A 代码") < at("致　谢") && at("致　谢") < at("谢谢。"));
    let sects: Vec<Section> = r.doc.content.iter().filter(|n| n.kind == "sect").map(|n| serde_json::from_value(n.attrs["sec"].clone()).unwrap()).collect();
    assert_eq!((sects.len(), sects[0].fmt.as_str(), sects[1].start), (2, "lowerRoman", Some(1)));
    let toc = r.doc.content.iter().find(|n| n.kind == "toc").unwrap();
    assert_eq!(toc.plain(), "第一章 绪论\n1.1 背景\n第二章 方法\n参考文献\n附录A 代码\n致　谢");
    let x = pkg.text("word/document.xml").unwrap();
    assert!(x.contains("PAGEREF _Toc900001") && x.contains("w:name=\"_Toc900001\"") && pkg.text("word/settings.xml").unwrap().contains("updateFields"));
    assert!(report.done.iter().any(|d| d.contains("题目") && d.contains("学号")), "{:?}", report.done);
}

#[test]
fn template_keeps_a_place_for_missing_parts() {
    let src = Word::open(&template("<w:p><w:r><w:t>只有一段话。</w:t></w:r></w:p>").write().unwrap()).unwrap();
    let (b, r) = template::apply(&src, &tpl_doc()).unwrap();
    let t = Word::open(&b).unwrap().doc.plain();
    assert!(t.contains("只有一段话。") && t.matches("【待补充】").count() >= 4, "{t}");
    assert!(r.todo.iter().any(|t| t.contains("中文摘要") && t.contains("参考文献")));
    // 只有样式的模板也能用，但要说明
    let (_, r) = template::apply(&src, &Word::blank()).unwrap();
    assert!(r.todo.iter().any(|t| t.contains("没有示例章节")));
    assert!(template::apply(&src, b"xx").is_err());
}

#[test]
fn cancelled_numbering_and_toc_update() {
    let mut w = Word::open(&template("<w:p><w:pPr><w:numPr><w:ilvl w:val=\"-1\"/><w:numId w:val=\"0\"/></w:numPr></w:pPr><w:r><w:t>无编号</w:t></w:r></w:p>").write().unwrap()).unwrap();
    assert_eq!(number::labels(&w.attrs().unwrap(), &w.doc.content), [""]);
    assert!(w.update_toc(&[], Some(0)).is_err());
    assert_eq!(w.doc.content.len(), 1);
    w.apply(vec![json!({"op": "format_paragraph", "targets": ["1"], "style": "heading 1"})]).unwrap();
    w.update_toc(&[], Some(0)).unwrap();
    w.update_toc(&["1".into(), "1".into(), "3".into()], None).unwrap();
    let r = Word::open(&w.to_docx().unwrap()).unwrap();
    let t = r.doc.content.iter().find(|n| n.kind == "toc").unwrap();
    assert_eq!(t.attrs["items"], json!([[1, "无编号", "3"]]));
    // 再更新一次，书签不会越积越多
    let mut r = r;
    r.update_toc(&["2".into(), "2".into(), "5".into()], None).unwrap();
    let x = xml(&r);
    assert_eq!((x.matches("w:name=\"_Toc900001\"").count(), x.matches("<w:bookmarkEnd ").count()), (1, 1));
    assert_eq!(write::pair_marks("<a><w:bookmarkStart w:id=\"1\"/>x<w:bookmarkEnd w:id=\"2\"/><w:bookmarkStart w:id=\"3\"/><w:bookmarkEnd w:id=\"3\"/></a>"), "<a>x<w:bookmarkStart w:id=\"3\"/><w:bookmarkEnd w:id=\"3\"/></a>");
}
