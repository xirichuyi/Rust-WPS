# Rust WPS

用 Rust 写的轻量办公套件，包含表格（.xlsx）和文字文档（.docx），格式调整主要交给 AI。

有两个程序，用的是同一套表格引擎、docx 读写和 AI：

- **桌面客户端** `wps`：原生窗口，界面用 [cpui](https://github.com/DEEIX-AI/cpui) 直接画，不带浏览器。
- **网页版** `rust-wps`：在浏览器里用，适合装在服务器上。

## 桌面客户端

```bash
cargo build --release -p rust-wps-desktop
./target/release/wps               # 或 wps 论文.docx 直接打开文件
```

新建的文件放在“文档/Rust WPS”，用 `--dir 文件夹` 可以换地方。从别处打开的 docx、xlsx 会保存回原处；第一次保存前，如果文件里有不支持的内容，会在同一文件夹的“原始备份”里留一份原件。csv 会转成 xlsx。

- 可以同时开多个文件，用顶部标签切换；`Ctrl+W` 关闭，没保存的会先问。
- 看颜色就知道在做什么：首页是深蓝桌面，写文档是蓝桌面，做表格是绿桌面。
- 首页直接显示每个文件第一页的样子。说一句话就能让 AI 起稿，也可以拿一张白纸自己写；文件能按类型筛选、按名字搜索。“套用模板”会带着你先选论文、再选模板。
- 在选中的内容上点右键选“让 AI 改这里”，或按 `Ctrl+K`，在底部的输入条里告诉 AI 怎么改。
- 文档可以缩放：右下角的百分比，或按住 `Ctrl` 滚动滚轮。

目前只在 Linux（arm64）上编译和测试过，macOS、Windows 还没试。Linux 上“打开文件”需要系统的文件选择器（xdg-desktop-portal、zenity 或 kdialog 之一），也可以把文件拖进窗口。

客户端暂时没有而网页版有的：打印和导出 PDF、修改页眉页脚、插入链接、拖动改图片大小、拖动改表格列宽。

## 网页版

```bash
cargo build --release
./target/release/rust-wps          # 然后打开 http://127.0.0.1:8787
```

前端已经打包在可执行文件里。可选参数：`--dir 文档目录`、`--port 端口`、`--host 地址`。

默认只有本机能访问。装在远程服务器上时，在自己电脑上开一条隧道再访问：

```bash
ssh -L 8787:127.0.0.1:8787 用户@服务器
```

程序没有登录功能，不要用 `--host 0.0.0.0` 直接暴露到公网。

## 接入 AI

```bash
ant auth login   # 或设置 ANTHROPIC_API_KEY。ant 命令行：https://platform.claude.com/docs/en/cli-sdks-libraries/cli/quickstart
```

| 环境变量 | 作用 |
|---|---|
| `ANTHROPIC_API_KEY` | API key |
| `ANTHROPIC_BASE_URL` | 自定义接口地址 |
| `RUST_WPS_MODEL` | 模型，默认 `claude-opus-5-6` |

不配置 AI 时，其他功能照常可用。

提问时会发送给 Claude API 的内容：

- 表格：当前工作表的前 25 行 × 26 列、各工作表的概况，以及 AI 主动读取的区域。
- 文档：开头约 4 万字节的正文和格式、样式列表、选中的文字，以及 AI 主动读取的段落。

敏感数据请先确认可以外发。默认模型要求 API 侧保留数据 30 天。

## 套用论文模板

打开自己的论文，点工具栏的“套用模板”，选学校的模板文件（.docx 或 .dotx）。软件会另存一份“原名（套用模板）.docx”，原文件不动。这一步全在本机完成，不用 AI，也不联网。

- **换成模板的格式**：封面、声明页、页眉页脚、页码、各级标题和编号、正文、图表题注、表格、公式、参考文献和目录。
- **沿用自己的内容**：文字、图片、表格、公式、脚注，以及加粗、斜体、下划线和上下标。手打的章节号和空格缩进会去掉，改用模板的自动编号；正文里的“见图2-1”会跟着改。
- **不会替你编内容**：模板要求而论文里没有的部分留出位置，标上【待补充】。做完会列出还要自己填的项目。

模板最好带示例内容（摘要、第一章、参考文献等），只有文字说明的“撰写规范”学不全。封面上的文本框不会自动填写。

目录在“目录”按钮里插入或更新；用 Word 打开时可能会询问是否更新域，选“是”即可。

## 暂不支持

**表格**：图表、图片、数据透视表、筛选、下拉列表、批注和宏。打开含有这些内容的文件会提示；第一次保存前，原文件会备份到文档目录的“原始备份”里。

**文档**：公式、图表、文本框、脚注、批注会显示出来并原样保留，但不能在这里编辑。没改过的段落按原始 XML 写回。此外：

- 分页是自己排版算的，页数可能和 Word、WPS 略有出入。
- 多个分节的文档，页眉页脚和页码按各节显示，页面大小统一按最后一节显示；分栏显示为单栏。保存时不受影响。
- 修订中新增的文字可以编辑，删除的文字只读；在这里做的修改不会记录为修订。

旧版 `.doc`、`.wps`、`.xls`、`.et` 需要先另存为新格式。

## 代码结构

| 文件 | 内容 |
|---|---|
| `src/ops.rs` | 表格的所有修改操作，界面和 AI 共用。加新功能从这里开始 |
| `src/workbook.rs` | 表格：执行操作、成组撤销、生成视图 |
| `src/word/` | 文档：`read.rs` 读 docx，`write.rs` 写 docx，`ops.rs` 是 AI 的操作，`template.rs`、`import.rs` 套用模板，`number.rs` 算编号和目录 |
| `src/ai.rs` | AI 工具循环和提示词 |
| `src/store.rs` | 文件读写 |
| `desktop/src/layout.rs` | 客户端的文档排版：分行、表格、分页 |
| `desktop/src/edit.rs` | 客户端的文档编辑：光标、选区、撤销、修改命令 |
| `desktop/src/kit.rs` | 自己做的办公控件：样式和字体预览、表格格子、边框、页边距、条件格式、色板 |
| `desktop/src/doc.rs`、`sheet.rs`、`app.rs` | 客户端的文档界面、表格界面、首页和 AI 对话 |
| `desktop/src/thumbs.rs`、`look.rs` | 首页缩略图、配色 |
| `src/main.rs` | 网页版的 HTTP 接口 |
| `static/grid.js` | 画布网格 |
| `static/app.js` | 首页、表格编辑、AI 对话 |
| `static/thumbs.js` | 首页缩略图 |
| `static/kit.js` | 网页版的同一套面板 |
| `static/word.js`、`word-schema.js` | 文档编辑器：分页、工具栏、样式渲染 |
| `static/vendor/prosemirror.js` | [ProseMirror](https://prosemirror.net) 编辑内核，打包方法见同目录 `LICENSE.txt` |
| `vendor/ironcalc_base` | 打过补丁的 [IronCalc](https://github.com/ironcalc/ironcalc) 计算引擎，见其中的 `PATCH.md` |

测试：`cargo test --workspace`。客户端的部分测试要用真实论文和模板，通过环境变量 `PAPER`、`TPL` 指定，见 `desktop/src/tests.rs`。
