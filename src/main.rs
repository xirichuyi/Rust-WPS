use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::extract::{DefaultBodyLimit, Path, Query, Request, State};
use axum::http::{Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_stream::StreamExt;
use tokio_stream::wrappers::ReceiverStream;

use rust_wps::{ai, word};
use rust_wps::ops::Op;
use rust_wps::range::{Rect, parse_range};
use rust_wps::store::{Doc, Store, is_word};
use rust_wps::word::Word;
use rust_wps::workbook::Book;

struct App {
    store: Store,
    ai: ai::Ai,
    loopback: bool,
}

type S = State<Arc<App>>;

struct Fail(String);
impl From<String> for Fail {
    fn from(s: String) -> Self {
        Fail(s)
    }
}
impl IntoResponse for Fail {
    fn into_response(self) -> Response {
        (StatusCode::BAD_REQUEST, Json(json!({"error": self.0}))).into_response()
    }
}
type Out = Result<Json<Value>, Fail>;

const USAGE: &str = "\
用法：rust-wps [选项]
  --dir <目录>    文档目录，默认 ./documents
  --port <端口>   默认 8787
  --host <地址>   默认 127.0.0.1（只有本机能访问）

AI 用到的环境变量（都可以不设）：
  ANTHROPIC_API_KEY    API key；用 ant auth login 登录过就不需要
  ANTHROPIC_BASE_URL   自定义接口地址
  RUST_WPS_MODEL       模型，默认 claude-opus-5-6";

#[tokio::main]
async fn main() {
    if let Err(e) = start().await {
        eprintln!("{e}");
        std::process::exit(1);
    }
}

async fn start() -> Result<(), String> {
    let (mut dir, mut port, mut host) =
        ("documents".to_string(), "8787".to_string(), "127.0.0.1".to_string());
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        let slot = match a.as_str() {
            "--dir" => &mut dir,
            "--port" => &mut port,
            "--host" => &mut host,
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(());
            }
            _ => return Err(format!("不认识的参数 {a}\n\n{USAGE}")),
        };
        *slot = args.next().ok_or(format!("{a} 后面缺少值"))?;
    }
    let addr: SocketAddr =
        format!("{host}:{port}").parse().map_err(|_| format!("无效的地址 {host}:{port}"))?;
    let model = std::env::var("RUST_WPS_MODEL").ok().filter(|m| !m.trim().is_empty());
    let app = Arc::new(App {
        store: Store::new(dir.into())?,
        ai: ai::Ai { model: model.unwrap_or("claude-opus-5-6".into()) },
        loopback: addr.ip().is_loopback(),
    });
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .map_err(|e| format!("无法监听 {addr}：{e}（可以用 --port 换一个端口）"))?;
    println!("Rust WPS 已启动：http://{addr}");
    println!("文档目录：{}", app.store.dir.canonicalize().unwrap_or_default().display());
    if !app.loopback {
        println!("注意：没有登录验证，能访问这个地址的人都能读写你的文档、使用你的 AI 额度");
    }
    let server = axum::serve(listener, router(app.clone()));
    tokio::select! {
        r = server => r.map_err(|e| e.to_string())?,
        _ = shutdown() => {}
    }
    app.store.rescue();
    Ok(())
}

async fn shutdown() {
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .expect("无法注册信号");
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = term.recv() => {}
    }
}

fn router(app: Arc<App>) -> Router {
    let asset = |mime: &'static str, body: &'static str| {
        get(move || async move {
            ([(header::CONTENT_TYPE, mime), (header::CACHE_CONTROL, "no-cache")], body)
        })
    };
    Router::new()
        .route("/", asset("text/html; charset=utf-8", include_str!("../static/index.html")))
        .route("/app.js", asset("text/javascript; charset=utf-8", include_str!("../static/app.js")))
        .route("/grid.js", asset("text/javascript; charset=utf-8", include_str!("../static/grid.js")))
        .route("/thumbs.js", asset("text/javascript; charset=utf-8", include_str!("../static/thumbs.js")))
        .route("/kit.js", asset("text/javascript; charset=utf-8", include_str!("../static/kit.js")))
        .route("/ui.js", asset("text/javascript; charset=utf-8", include_str!("../static/ui.js")))
        .route("/word.js", asset("text/javascript; charset=utf-8", include_str!("../static/word.js")))
        .route("/word-schema.js", asset("text/javascript; charset=utf-8", include_str!("../static/word-schema.js")))
        .route("/prosemirror.js", asset("text/javascript; charset=utf-8", include_str!("../static/vendor/prosemirror.js")))
        .route("/style.css", asset("text/css; charset=utf-8", include_str!("../static/style.css")))
        .route("/api/files", get(files).post(create))
        .route("/api/upload", post(upload))
        .route("/api/files/{name}", axum::routing::delete(trash).patch(rename))
        .route("/api/doc/{name}/view", get(view))
        .route("/api/doc/{name}/stats", get(stats))
        .route("/api/doc/{name}/tsv", get(tsv))
        .route("/api/doc/{name}/download", get(download))
        .route("/api/doc/{name}/ops", post(apply))
        .route("/api/doc/{name}/undo", post(undo))
        .route("/api/doc/{name}/redo", post(redo))
        .route("/api/doc/{name}/save", post(save))
        .route("/api/doc/{name}/ai", post(ask).delete(reset_chat))
        .route("/api/word/{name}", get(word_get).post(word_patch))
        .route("/api/word/{name}/template", post(word_template))
        .route("/api/word/{name}/toc", post(word_toc))
        .route("/api/word/{name}/media", get(word_image).post(word_add_image))
        .layer(DefaultBodyLimit::max(100 << 20))
        .layer(middleware::from_fn_with_state(app.clone(), guard))
        .with_state(app)
}

/// 挡住其他网站对本机服务的请求：写操作要求自定义头，本机模式下只认本机域名。
async fn guard(State(app): S, req: Request, next: Next) -> Response {
    let h = req.headers();
    let host = h.get(header::HOST).and_then(|v| v.to_str().ok()).unwrap_or("");
    let name = host.rsplit_once(':').map_or(host, |(n, p)| {
        if p.bytes().all(|b| b.is_ascii_digit()) { n } else { host }
    });
    let host_ok = !app.loopback || ["localhost", "127.0.0.1", "[::1]"].contains(&name);
    let write_ok = req.method() == Method::GET || h.contains_key("x-wps");
    if host_ok && write_ok {
        next.run(req).await
    } else {
        (StatusCode::FORBIDDEN, "forbidden").into_response()
    }
}

#[derive(Deserialize)]
struct Q {
    #[serde(default)]
    sheet: u32,
    #[serde(default)]
    tz: String,
    #[serde(default)]
    name: String,
    /// 逗号分隔的多个 A1 区域
    #[serde(default)]
    range: String,
    #[serde(default)]
    format: String,
    /// 新建时：sheet 或 word
    #[serde(default)]
    kind: String,
    /// 文档图片
    #[serde(default)]
    src: String,
}

/// 表格计算是同步的，放在这里跑，避免卡住其他请求。
fn heavy<T>(f: impl FnOnce() -> T) -> T {
    tokio::task::block_in_place(f)
}

async fn files(State(app): S) -> Out {
    Ok(Json(json!({"files": heavy(|| app.store.list())?})))
}

async fn create(State(app): S, Query(q): Query<Q>) -> Out {
    Ok(Json(json!({"name": heavy(|| app.store.create(&q.kind))?})))
}

async fn upload(State(app): S, Query(q): Query<Q>, body: Bytes) -> Out {
    Ok(Json(json!({"name": heavy(|| app.store.import(&q.name, &body, &q.tz))?})))
}

async fn trash(State(app): S, Path(name): Path<String>) -> Out {
    app.store.trash(&name)?;
    Ok(Json(json!({})))
}

#[derive(Deserialize)]
struct Rename {
    to: String,
}

async fn rename(State(app): S, Path(name): Path<String>, Json(r): Json<Rename>) -> Out {
    Ok(Json(json!({"name": app.store.rename(&name, &r.to)?})))
}

async fn view(State(app): S, Path(name): Path<String>, Query(q): Query<Q>) -> Out {
    heavy(|| {
        let doc = app.store.get(&name, &q.tz)?;
        let areas: Vec<Rect> =
            q.range.split(',').filter(|s| !s.is_empty()).map(parse_range).collect::<Result<_, _>>()?;
        let book = doc.book();
        let sheet = if book.sheet_name(q.sheet).is_ok() { q.sheet } else { 0 };
        let mut out = book.meta(sheet)?;
        let cells = book.view(sheet, &areas)?;
        out["styles"] = cells["styles"].clone();
        out["cells"] = cells["cells"].clone();
        out["warnings"] = json!(doc.warnings);
        Ok(Json(out))
    })
}

async fn stats(State(app): S, Path(name): Path<String>, Query(q): Query<Q>) -> Out {
    heavy(|| {
        let doc = app.store.get(&name, &q.tz)?;
        Ok(Json(doc.book().stats(q.sheet, parse_range(&q.range)?)?))
    })
}

async fn tsv(State(app): S, Path(name): Path<String>, Query(q): Query<Q>) -> Result<String, Fail> {
    heavy(|| {
        let doc = app.store.get(&name, &q.tz)?;
        Ok(doc.book().tsv(q.sheet, parse_range(&q.range)?)?)
    })
}

async fn download(
    State(app): S,
    Path(name): Path<String>,
    Query(q): Query<Q>,
) -> Result<Response, Fail> {
    let (bytes, ext, mime) = heavy(|| {
        if is_word(&name) {
            let mime = "application/vnd.openxmlformats-officedocument.wordprocessingml.document";
            return Ok((app.store.word(&name)?.book().to_docx()?, "docx", mime));
        }
        let doc = app.store.get(&name, &q.tz)?;
        let book = doc.book();
        Ok::<_, String>(if q.format == "csv" {
            (book.to_csv(q.sheet)?, "csv", "text/csv; charset=utf-8")
        } else {
            let mime = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";
            (book.to_xlsx()?, "xlsx", mime)
        })
    })?;
    let stem = name.rsplit_once('.').map_or(name.as_str(), |n| n.0);
    let encoded: String =
        format!("{stem}.{ext}").bytes().map(|b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'.' | b'-' | b'_' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        }).collect();
    let disposition = format!("attachment; filename=\"file.{ext}\"; filename*=UTF-8''{encoded}");
    Ok(([(header::CONTENT_TYPE, mime.to_string()), (header::CONTENT_DISPOSITION, disposition)], bytes)
        .into_response())
}

#[derive(Deserialize)]
struct Ops {
    ops: Vec<Op>,
}

fn edit(app: &App, name: &str, f: impl FnOnce(&mut Book) -> Result<(), String>) -> Out {
    heavy(|| {
        let doc: Arc<Doc<Book>> = app.store.get(name, "")?;
        f(&mut *doc.editable()?)?;
        Ok(Json(json!({})))
    })
}

async fn apply(State(app): S, Path(name): Path<String>, Json(b): Json<Ops>) -> Out {
    edit(&app, &name, |book| book.apply_all(&b.ops))
}

async fn undo(State(app): S, Path(name): Path<String>) -> Out {
    edit(&app, &name, Book::undo)
}

async fn redo(State(app): S, Path(name): Path<String>) -> Out {
    edit(&app, &name, Book::redo)
}

async fn save(State(app): S, Path(name): Path<String>) -> Out {
    heavy(|| {
        if is_word(&name) {
            app.store.save(&name, &*app.store.word(&name)?)?;
        } else {
            app.store.save(&name, &*app.store.get(&name, "")?)?;
        }
        Ok(Json(json!({})))
    })
}

/// 以 NDJSON 流返回 AI 的进度。浏览器断开连接就等于停止。
async fn ask(
    State(app): S,
    Path(name): Path<String>,
    Json(ask): Json<ai::Ask>,
) -> Result<Response, Fail> {
    let (tx, rx) = tokio::sync::mpsc::channel(256);
    if is_word(&name) {
        let doc = heavy(|| app.store.word(&name))?;
        tokio::spawn(async move { app.ai.run(doc, ask, tx).await });
    } else {
        let doc = heavy(|| app.store.get(&name, ""))?;
        tokio::spawn(async move { app.ai.run(doc, ask, tx).await });
    }
    let lines = ReceiverStream::new(rx).map(|v| Ok::<_, Infallible>(format!("{v}\n")));
    Ok(([(header::CONTENT_TYPE, "application/x-ndjson")], Body::from_stream(lines)).into_response())
}

async fn reset_chat(State(app): S, Path(name): Path<String>) -> Out {
    if is_word(&name) {
        heavy(|| app.store.word(&name))?.chat.lock().await.clear();
    } else {
        heavy(|| app.store.get(&name, ""))?.chat.lock().await.clear();
    }
    Ok(Json(json!({})))
}

async fn word_get(State(app): S, Path(name): Path<String>) -> Out {
    heavy(|| Ok(Json(word::snapshot(&app.store.word(&name)?.book()))))
}

async fn word_patch(State(app): S, Path(name): Path<String>, Json(p): Json<word::Patch>) -> Out {
    heavy(|| {
        let doc: Arc<Doc<Word>> = app.store.word(&name)?;
        let version = doc.editable()?.patch(p)?;
        Ok(Json(json!({"version": version})))
    })
}

async fn word_template(State(app): S, Path(name): Path<String>, body: Bytes) -> Out {
    heavy(|| {
        let (name, report) = app.store.apply_template(&name, &body)?;
        Ok(Json(json!({"name": name, "report": report})))
    })
}

#[derive(Deserialize)]
struct Toc {
    /// 每个顶层内容所在的页码
    pages: Vec<String>,
    /// 没有目录时插入的位置
    at: Option<usize>,
}

async fn word_toc(State(app): S, Path(name): Path<String>, Json(t): Json<Toc>) -> Out {
    heavy(|| {
        app.store.word(&name)?.editable()?.update_toc(&t.pages, t.at)?;
        Ok(Json(json!({})))
    })
}

async fn word_add_image(State(app): S, Path(name): Path<String>, body: Bytes) -> Out {
    heavy(|| Ok(Json(json!({"src": app.store.word(&name)?.editable()?.add_image(&body)?}))))
}

async fn word_image(State(app): S, Path(name): Path<String>, Query(q): Query<Q>) -> Result<Response, Fail> {
    let (mime, bytes) = heavy(|| app.store.word(&name)?.book().image(&q.src).ok_or("这张图片无法显示".to_string()))?;
    let safe = [(header::CONTENT_TYPE, mime), (header::X_CONTENT_TYPE_OPTIONS, "nosniff"), (header::CACHE_CONTROL, "private, max-age=3600")];
    Ok((safe, bytes).into_response())
}
