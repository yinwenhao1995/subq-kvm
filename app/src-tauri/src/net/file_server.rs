//! 直连网线上的 HTTP 文件服务器：网页界面 + 目录浏览 / 上传 / 下载 / 新建目录 / 删除。
//!
//! 安全模型：所有路径先经过 sanitize_rel 限制在共享根目录内；可选的访问令牌
//! 通过 Cookie、X-Auth-Token 头或首页 ?token= 提交，可再叠加 TOTP 验证码；
//! 令牌比较使用常数时间算法。写操作（上传/新建/删除）在只读模式下统一拒绝。
//! 额外提供 Range 下载、SHA-256 校验与整目录 zip 打包。

use std::path::{Component, Path, PathBuf};

/// Windows 保留设备名（带扩展名也算）。
/// 用于拒绝 "CON"、"nul.txt" 这类会被系统解释为设备的名字。
const RESERVED_NAMES: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// 单个文件/目录名是否合法（不允许分隔符、通配符、备用数据流、保留设备名）。
///
/// 参数：name 单个路径段（不是相对路径）。
/// 返回：非空、不是 "."/".."、不以点或空格结尾、不含控制字符或
/// `/ \ : * ? " < > |`、且主干不是保留设备名时为 true。
/// 说明：只做名字层面的检查，是否越界由 sanitize_rel 负责。
pub fn is_valid_entry_name(name: &str) -> bool {
    if name.is_empty() || name == "." || name == ".." {
        return false;
    }
    if name.ends_with('.') || name.ends_with(' ') {
        return false;
    }
    if name
        .chars()
        .any(|c| c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
    {
        return false;
    }
    let stem = name.split('.').next().unwrap_or(name).to_ascii_uppercase();
    !RESERVED_NAMES.contains(&stem.as_str())
}

/// 把网页传来的相对路径清成安全的相对路径。
///
/// 绝对路径、盘符、UNC、父目录（`..`）、非法文件名一律返回 `None`。
///
/// 参数：rel 网页传来的相对路径（可为空串表示根目录）。
/// 返回：安全的相对路径；空串得到空 PathBuf，"." 段被丢弃。
/// 说明：各段再经过 is_valid_entry_name 检查；不检查目标是否真实存在，
/// 也不跟随符号链接（调用方在访问时自行承担）。
pub fn sanitize_rel(rel: &str) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for comp in Path::new(rel).components() {
        match comp {
            Component::Normal(c) => {
                let s = c.to_str()?;
                if !is_valid_entry_name(s) {
                    return None;
                }
                out.push(c);
            }
            Component::CurDir => {}
            _ => return None,
        }
    }
    Some(out)
}



use std::sync::Arc;

use axum::{
    body::Body,
    extract::{Query, Request, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{delete, get, post, put},
    Json, Router,
};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio_util::io::ReaderStream;

/// 共享文件服务器：共享根目录 + 可选访问令牌。
#[derive(Clone)]
pub struct FileServer {
    /// 已 canonicalize 的共享根目录，所有请求都被限制在它之内。
    root: Arc<PathBuf>,
    /// 访问令牌；None 表示不认证（只用于测试或本机脚本）。
    token: Option<Arc<String>>,
    /// 只读模式：禁止上传、新建目录和删除。
    read_only: bool,
    /// TOTP 二次验证密钥；None 表示只校验令牌。
    totp_secret: Option<Arc<Vec<u8>>>,
}

impl FileServer {
    /// 打开共享目录（不存在则创建）；token 为 None 时不认证。
    ///
    /// 参数：root 共享目录；token 可选的访问令牌。
    /// 错误：创建目录或 canonicalize 失败时返回 io 错误（例如路径不存在
    /// 盘符）。
    /// 说明：canonicalize 后保存绝对路径，后续拼接不会再受工作目录影响；
    /// 默认非只读、未启用 TOTP。
    pub fn new(root: impl Into<PathBuf>, token: Option<String>) -> std::io::Result<Self> {
        let root = root.into();
        std::fs::create_dir_all(&root)?;
        Ok(Self {
            root: Arc::new(root.canonicalize()?),
            token: token.map(Arc::new),
            read_only: false,
            totp_secret: None,
        })
    }

    /// 启用 TOTP 二次验证：登录时除令牌外还要验证码。
    ///
    /// 参数：secret 原始密钥字节。
    /// 返回：修改后的服务器（链式调用）。验证码允许 ±1 个时间步误差。
    pub fn with_totp(mut self, secret: Vec<u8>) -> Self {
        self.totp_secret = Some(Arc::new(secret));
        self
    }

    /// 设为只读模式（只允许浏览和下载）。
    ///
    /// 返回：修改后的服务器。只影响上传、新建目录和删除三个接口。
    pub fn with_read_only(mut self, read_only: bool) -> Self {
        self.read_only = read_only;
        self
    }

    /// 当前访问令牌。
    ///
    /// 返回：配置的令牌；未配置认证时为 None。调用方负责不要在日志中打印它。
    pub fn token(&self) -> Option<&str> {
        self.token.as_deref().map(String::as_str)
    }

    /// 共享根目录。
    ///
    /// 返回：canonicalize 后的绝对路径。
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// 构造 HTTP 路由（可挂到任意监听地址）。
    ///
    /// 返回：带全部接口与认证中间件的 Router。中间件对 "/" 同样生效，
    /// 因此未登录时首页会显示登录页或 401，而不是目录页面。
    /// 接口：GET /（网页）、/api/list、/api/download、/api/hash、/api/zip；
    /// PUT /api/upload；POST /api/mkdir；DELETE /api/delete。
    pub fn router(&self) -> Router {
        Router::new()
            .route("/", get(index))
            .route("/api/list", get(list))
            .route("/api/download", get(download))
            .route("/api/hash", get(hash_file))
            .route("/api/zip", get(download_zip))
            .route("/api/upload", put(upload))
            .route("/api/mkdir", post(mkdir))
            .route("/api/delete", delete(delete_entry))
            .with_state(self.clone())
            .layer(middleware::from_fn_with_state(self.clone(), require_token))
    }

    /// 在给定监听器上提供服务，直到任务被中止。
    ///
    /// 参数：listener 已绑定的 TCP 监听器（地址由调用方决定）。
    /// 返回：正常关闭时 Ok；accept 出错时 Err。
    /// 说明：没有内置关机信号，调用方通过中止/取消任务来停止；
    /// 被中止时未完成的请求会随运行时一起结束。
    pub async fn serve(self, listener: tokio::net::TcpListener) -> std::io::Result<()> {
        axum::serve(listener, self.router()).await
    }

    /// 把请求里的相对路径解析成根目录下的绝对路径。
    ///
    /// 返回：非法路径（绝对路径、..、非法名字）时 400。
    fn resolve(&self, rel: &str) -> Result<PathBuf, ApiError> {
        let rel = sanitize_rel(rel).ok_or_else(|| ApiError::bad_request("非法路径"))?;
        Ok(self.root.join(rel))
    }
}

/// 目录项。
#[derive(Serialize, Deserialize, Debug, PartialEq, Eq)]
pub struct Entry {
    /// 文件名（不含父目录）。
    pub name: String,
    /// 是否目录。
    pub is_dir: bool,
    /// 字节大小；目录的大小由文件系统决定，不具意义。
    pub size: u64,
    /// 修改时间（Unix 毫秒）；读取失败或早于 1970 时为 None。
    pub modified_ms: Option<u64>,
}

/// 只带 path 的查询参数；缺省为空串（根目录）。
#[derive(Deserialize, Default)]
struct PathQuery {
    #[serde(default)]
    path: String,
}

/// 带 path 与 name 的查询参数（上传、新建目录）。
#[derive(Deserialize)]
struct NameQuery {
    #[serde(default)]
    path: String,
    name: String,
}

/// 首页：返回内嵌的网页界面（具体交互由 INDEX_HTML 里的脚本完成）。
async fn index() -> Html<&'static str> {
    Html(INDEX_HTML)
}

/// 列出目录内容。
///
/// 返回：目录优先、同类按名称排序的 JSON 数组。
/// 错误：路径非法 400；目录不存在或无权限时按 io 错误映射（404/403）。
/// 说明：单个条目的元数据读取失败会被跳过，而不是让整个请求失败。
async fn list(
    State(srv): State<FileServer>,
    Query(q): Query<PathQuery>,
) -> Result<Json<Vec<Entry>>, ApiError> {
    let dir = srv.resolve(&q.path)?;
    let mut rd = tokio::fs::read_dir(&dir).await.map_err(ApiError::from_io)?;
    let mut entries = Vec::new();
    while let Some(entry) = rd.next_entry().await.map_err(ApiError::from_io)? {
        let Ok(meta) = entry.metadata().await else {
            continue;
        };
        entries.push(Entry {
            name: entry.file_name().to_string_lossy().into_owned(),
            is_dir: meta.is_dir(),
            size: meta.len(),
            modified_ms: meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as u64),
        });
    }
    entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.cmp(&b.name)));
    Ok(Json(entries))
}

/// 下载文件，支持单段 Range。
///
/// 返回：带 Content-Disposition（RFC 5987 文件名）的流式响应；请求了
/// 合法 Range 时为 206 并带 Content-Range，否则 200 全量。
/// 错误：路径非法或不是文件 400；文件不存在 404。
/// 说明：Range 解析失败时静默退回全量下载，而不是返回 416。
async fn download(
    State(srv): State<FileServer>,
    Query(q): Query<PathQuery>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let path = srv.resolve(&q.path)?;
    let meta = tokio::fs::metadata(&path).await.map_err(ApiError::from_io)?;
    if !meta.is_file() {
        return Err(ApiError::bad_request("不是文件"));
    }
    let total = meta.len();
    let range = headers
        .get(header::RANGE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| parse_range(value, total));
    let mut file = tokio::fs::File::open(&path).await.map_err(ApiError::from_io)?;
    let (status, start, length, content_range) = match range {
        Some((start, end)) => (
            StatusCode::PARTIAL_CONTENT,
            start,
            end - start + 1,
            Some(format!("bytes {start}-{end}/{total}")),
        ),
        None => (StatusCode::OK, 0, total, None),
    };
    if start > 0 {
        file.seek(std::io::SeekFrom::Start(start))
            .await
            .map_err(ApiError::from_io)?;
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let disposition = format!("attachment; filename*=UTF-8''{}", encode_rfc5987(&name));
    let mut builder = Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .header(header::CONTENT_LENGTH, length.to_string())
        .header(header::CONTENT_DISPOSITION, disposition)
        .header(header::ACCEPT_RANGES, "bytes");
    if let Some(value) = content_range {
        builder = builder.header(header::CONTENT_RANGE, value);
    }
    builder
        .body(Body::from_stream(ReaderStream::new(file.take(length))))
        .map_err(|error| ApiError::internal(error.to_string()))
}

/// 解析单段 HTTP Range（bytes=start-end / start- / -suffix），返回闭区间。
///
/// 参数：value 请求头原文；total 文件总长度。
/// 返回：合法的 (start, end)（含两端）；多段、单位不是 bytes、越界、
/// 结束小于开始、空文件或后缀长度为 0 时返回 None。
/// 说明：end 会被截断到 total-1；只解析第一段，忽略逗号后的内容。
/// 缺少 start 时按后缀处理（从末尾倒数）。
pub fn parse_range(value: &str, total: u64) -> Option<(u64, u64)> {
    let spec = value.strip_prefix("bytes=")?;
    let (start, end) = spec.split_once('-')?;
    if total == 0 {
        return None;
    }
    if start.is_empty() {
        let suffix: u64 = end.parse().ok()?;
        if suffix == 0 {
            return None;
        }
        return Some((total.saturating_sub(suffix), total - 1));
    }
    let start: u64 = start.parse().ok()?;
    if start >= total {
        return None;
    }
    let end = if end.is_empty() {
        total - 1
    } else {
        end.parse::<u64>().ok()?.min(total - 1)
    };
    if end < start {
        return None;
    }
    Some((start, end))
}

/// 计算文件的 SHA-256（十六进制），用于传输校验。
///
/// 返回：64 位小写十六进制摘要。
/// 错误：路径非法/不是文件 400；读取失败按 500 或 400 返回。
/// 说明：哈希在 spawn_blocking 线程中执行，64KB 缓冲分块读取，
/// 大文件不会阻塞异步运行时内存。
async fn hash_file(
    State(srv): State<FileServer>,
    Query(q): Query<PathQuery>,
) -> Result<String, ApiError> {
    let path = srv.resolve(&q.path)?;
    if !tokio::fs::metadata(&path)
        .await
        .map_err(ApiError::from_io)?
        .is_file()
    {
        return Err(ApiError::bad_request("不是文件"));
    }
    tokio::task::spawn_blocking(move || {
        use sha2::{Digest, Sha256};
        use std::io::Read;
        let mut file = std::fs::File::open(&path).map_err(|error| error.to_string())?;
        let mut hasher = Sha256::new();
        let mut buffer = [0u8; 64 * 1024];
        loop {
            let read = file.read(&mut buffer).map_err(|error| error.to_string())?;
            if read == 0 {
                break;
            }
            hasher.update(&buffer[..read]);
        }
        let digest = hasher.finalize();
        let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        Ok::<String, String>(hex)
    })
    .await
    .map_err(|error| ApiError::internal(error.to_string()))?
    .map_err(ApiError::bad_request)
}

/// 上传一个文件（请求体即文件内容）。
///
/// 返回：成功时为 200。
/// 错误：只读模式 403；文件名非法 400；目标目录不存在 404；
/// 同名文件已存在 409（绝不覆盖）。
/// 说明：边读边写，不限制大小；若中途出错，已写入的部分文件会留在磁盘上。
async fn upload(
    State(srv): State<FileServer>,
    Query(q): Query<NameQuery>,
    body: Body,
) -> Result<StatusCode, ApiError> {
    if srv.read_only {
        return Err(ApiError::forbidden("只读模式"));
    }
    if !is_valid_entry_name(&q.name) {
        return Err(ApiError::bad_request("非法文件名"));
    }
    let dir = srv.resolve(&q.path)?;
    if !tokio::fs::metadata(&dir).await.map_err(ApiError::from_io)?.is_dir() {
        return Err(ApiError::bad_request("目标不是目录"));
    }
    let dest = dir.join(&q.name);
    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&dest)
        .await
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::AlreadyExists {
                ApiError::conflict("文件已存在")
            } else {
                ApiError::from_io(e)
            }
        })?;
    let mut stream = body.into_data_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| ApiError::bad_request(format!("读取上传数据失败: {e}")))?;
        file.write_all(&chunk).await.map_err(ApiError::from_io)?;
    }
    file.flush().await.map_err(ApiError::from_io)?;
    Ok(StatusCode::OK)
}

/// 在指定目录下新建子目录。
///
/// 返回：成功时为 200。
/// 错误：只读模式 403；目录名非法 400；父目录不存在 404；
/// 同名目录已存在 409。只创建一层，父目录必须已存在。
async fn mkdir(
    State(srv): State<FileServer>,
    Query(q): Query<NameQuery>,
) -> Result<StatusCode, ApiError> {
    if srv.read_only {
        return Err(ApiError::forbidden("只读模式"));
    }
    if !is_valid_entry_name(&q.name) {
        return Err(ApiError::bad_request("非法目录名"));
    }
    let dir = srv.resolve(&q.path)?;
    tokio::fs::create_dir(dir.join(&q.name))
        .await
        .map_err(ApiError::from_io)?;
    Ok(StatusCode::OK)
}

/// 删除文件或空目录。
///
/// 返回：成功时为 200。
/// 错误：只读模式 403；路径非法 400；试图删除共享根目录 400；
/// 目标不存在 404；目录非空时返回 io 错误（500）。
/// 说明：用 symlink_metadata，符号链接本身被删除而不跟随目标；
/// 只删空目录，避免一次请求删掉整棵树。
async fn delete_entry(
    State(srv): State<FileServer>,
    Query(q): Query<PathQuery>,
) -> Result<StatusCode, ApiError> {
    if srv.read_only {
        return Err(ApiError::forbidden("只读模式"));
    }
    let path = srv.resolve(&q.path)?;
    if path == *srv.root {
        return Err(ApiError::bad_request("不能删除共享根目录"));
    }
    let meta = tokio::fs::symlink_metadata(&path)
        .await
        .map_err(ApiError::from_io)?;
    if meta.is_dir() {
        // 只删空目录，避免一次请求删掉整棵树。
        tokio::fs::remove_dir(&path).await.map_err(ApiError::from_io)?;
    } else {
        tokio::fs::remove_file(&path).await.map_err(ApiError::from_io)?;
    }
    Ok(StatusCode::OK)
}

/// RFC 5987/8187 的 UTF-8 百分号编码（用于中文文件名）。
///
/// 返回：仅保留字母数字与 -._~，其余字节按大写十六进制百分号编码；
/// 非 ASCII 文件名因此也能安全放进响应头。
pub fn encode_rfc5987(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(byte as char);
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// 正在运行的文件服务器句柄。
pub struct FileServerHandle {
    /// 实际监听地址。
    pub addr: std::net::SocketAddr,
    /// 发送后停止服务。
    pub shutdown: tokio::sync::oneshot::Sender<()>,
}

/// 认证中间件：校验 Cookie 或 X-Auth-Token；首页可用 ?token= 登录。
///
/// 流程：未配置令牌时直接放行；Cookie kvm_token 或 X-Auth-Token 正确即放行；
/// 首页 "/" 允许用 ?token=（启用 TOTP 时还需 ?code=）登录，成功后下发
/// HttpOnly、SameSite=Strict 的 Cookie；其它情况首页显示登录页（200），
/// 其余路径返回 401。
/// 说明：令牌比较是常数时间的；错误令牌不会提示“接近正确”。
async fn require_token(State(srv): State<FileServer>, request: Request, next: Next) -> Response {
    let Some(expected) = srv.token.as_deref() else {
        return next.run(request).await;
    };
    let matches = |value: &str| constant_time_eq(value.as_bytes(), expected.as_bytes());

    let cookie_ok = request
        .headers()
        .get(header::COOKIE)
        .and_then(|value| value.to_str().ok())
        .map(|cookies| {
            cookies.split(';').any(|pair| match pair.trim().split_once('=') {
                Some((name, value)) => name == "kvm_token" && matches(value),
                None => false,
            })
        })
        .unwrap_or(false);
    let header_ok = request
        .headers()
        .get("x-auth-token")
        .and_then(|value| value.to_str().ok())
        .map(matches)
        .unwrap_or(false);

    if cookie_ok || header_ok {
        return next.run(request).await;
    }

    if request.uri().path() == "/" {
        if let Some(query) = request.uri().query() {
            let mut token_ok = false;
            let mut code = None;
            for pair in query.split('&') {
                match pair.split_once('=') {
                    Some(("token", value)) => token_ok = matches(value),
                    Some(("code", value)) => code = value.parse::<u32>().ok(),
                    _ => {}
                }
            }
            let code_ok = match srv.totp_secret.as_deref() {
                None => true,
                Some(secret) => code
                    .map(|code| crate::net::totp::valid_code(secret, code, now_secs()))
                    .unwrap_or(false),
            };
            if token_ok && code_ok {
                let mut response = next.run(request).await;
                let cookie = format!("kvm_token={expected}; Path=/; HttpOnly; SameSite=Strict");
                if let Ok(value) = HeaderValue::from_str(&cookie) {
                    response.headers_mut().insert(header::SET_COOKIE, value);
                }
                return response;
            }
        }
        return Html(LOGIN_HTML).into_response();
    }

    (StatusCode::UNAUTHORIZED, "需要访问令牌").into_response()
}

/// 当前 Unix 秒（TOTP 校验用）。
fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0)
}

/// 定长比较，避免按前缀泄露令牌。
///
/// 返回：长度不同立即 false（长度本身会泄露），否则逐字节异或累加，
/// 全部相同才为 true。内容比较与提前返回无关，耗时只取决于长度。
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// 未登录时的令牌输入页（兼容 IE11）。
const LOGIN_HTML: &str = r#"<!doctype html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<meta http-equiv="X-UA-Compatible" content="IE=edge">
<title>usb-kvm 文件互传 · 需要令牌</title>
<style>
  body { margin: 0; min-height: 100vh; display: flex; align-items: center; justify-content: center; background: #f5f6f8; color: #1b1b1f; font: 14px/1.5 "Segoe UI", "Microsoft YaHei", system-ui, sans-serif; }
  form { background: #fff; border: 1px solid #e5e7eb; border-radius: 8px; padding: 24px; width: 320px; }
  h1 { font-size: 16px; margin: 0 0 12px; }
  input { width: 100%; box-sizing: border-box; font: inherit; padding: 7px 10px; border: 1px solid #d0d4da; border-radius: 6px; }
  button { margin-top: 12px; font: inherit; padding: 7px 14px; border-radius: 6px; border: 1px solid #0f6cbd; background: #0f6cbd; color: #fff; cursor: pointer; }
  input + input { margin-top: 8px; }
  p { color: #5f6368; font-size: 12px; margin: 12px 0 0; }
</style>
</head>
<body>
<form method="get" action="/">
  <h1>usb-kvm 文件互传</h1>
  <input type="password" name="token" placeholder="访问令牌" autofocus autocomplete="off">
  <input type="text" name="code" inputmode="numeric" autocomplete="one-time-code" placeholder="验证码（开启二次验证时填写）">
  <button type="submit">进入</button>
  <p>令牌显示在控制端「设置 → 文件互传」。</p>
</form>
</body>
</html>"#;

/// 接口错误：统一转成（状态码, 说明）响应。
#[derive(Debug)]
struct ApiError {
    /// 返回给客户端的 HTTP 状态码。
    status: StatusCode,
    /// 返回给客户端的说明文本（可能包含底层 io 错误）。
    message: String,
}

impl ApiError {
    /// 400：参数或路径不合法。
    fn bad_request(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            message: message.into(),
        }
    }

    /// 403：只读模式或权限不足。
    fn forbidden(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::FORBIDDEN,
            message: message.into(),
        }
    }

    /// 409：目标已存在。
    fn conflict(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::CONFLICT,
            message: message.into(),
        }
    }

    /// 500：内部错误（例如响应构造失败）。
    fn internal(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            message: message.into(),
        }
    }

    /// 把 io 错误映射成合适的状态码：NotFound→404、PermissionDenied→403、
    /// AlreadyExists→409，其余→500；原始错误文本保留在 message 里。
    fn from_io(error: std::io::Error) -> Self {
        let status = match error.kind() {
            std::io::ErrorKind::NotFound => StatusCode::NOT_FOUND,
            std::io::ErrorKind::PermissionDenied => StatusCode::FORBIDDEN,
            std::io::ErrorKind::AlreadyExists => StatusCode::CONFLICT,
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        };
        Self {
            status,
            message: error.to_string(),
        }
    }
}

// 统一输出：状态码 + 纯文本说明，调用方无需逐个处理。
impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status, self.message).into_response()
    }
}


/// 把目录打包成 zip（内存中，限制总大小）。
///
/// 参数：root 要打包的目录。
/// 返回：完整 zip 字节。
/// 错误：读取目录/文件失败，或未压缩总大小超过 256MB 时返回字符串错误。
/// 说明：整个压缩包在内存中构建，只适合中小目录；用显式栈迭代，避免深目录
/// 递归；条目名统一用 "/" 并去掉根前缀；符号链接按 metadata 结果处理。
fn zip_dir(root: &Path) -> Result<Vec<u8>, String> {
    use std::io::Write as _;

    const MAX_BYTES: u64 = 256 * 1024 * 1024;
    let mut total = 0u64;
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries = std::fs::read_dir(&dir).map_err(|error| error.to_string())?;
        for entry in entries {
            let entry = entry.map_err(|error| error.to_string())?;
            let path = entry.path();
            let meta = entry.metadata().map_err(|error| error.to_string())?;
            let name = path
                .strip_prefix(root)
                .map_err(|error| error.to_string())?
                .to_string_lossy()
                .replace('\\', "/");
            if meta.is_dir() {
                writer
                    .add_directory(format!("{name}/"), options)
                    .map_err(|error| error.to_string())?;
                stack.push(path);
            } else {
                total += meta.len();
                if total > MAX_BYTES {
                    return Err("目录太大，超过 256MB 打包限制".into());
                }
                writer
                    .start_file(name, options)
                    .map_err(|error| error.to_string())?;
                let data = std::fs::read(&path).map_err(|error| error.to_string())?;
                writer.write_all(&data).map_err(|error| error.to_string())?;
            }
        }
    }
    writer
        .finish()
        .map(|cursor| cursor.into_inner())
        .map_err(|error| error.to_string())
}

/// 把整个目录打包成 zip 下载。
///
/// 返回：Content-Type 为 application/zip 的附件响应，文件名为目录名.zip。
/// 错误：路径非法或不是目录 400；打包失败 400/500。
/// 说明：打包在 spawn_blocking 中完成，期间整个 zip 驻留内存。
async fn download_zip(
    State(srv): State<FileServer>,
    Query(q): Query<PathQuery>,
) -> Result<Response, ApiError> {
    let dir = srv.resolve(&q.path)?;
    if !tokio::fs::metadata(&dir)
        .await
        .map_err(ApiError::from_io)?
        .is_dir()
    {
        return Err(ApiError::bad_request("不是目录"));
    }
    let folder = dir
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "files".into());
    let zip_root = dir.clone();
    let bytes = tokio::task::spawn_blocking(move || zip_dir(&zip_root))
        .await
        .map_err(|error| ApiError::internal(error.to_string()))?
        .map_err(ApiError::bad_request)?;
    let disposition = format!(
        "attachment; filename*=UTF-8''{}",
        encode_rfc5987(&format!("{folder}.zip"))
    );
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/zip")
        .header(header::CONTENT_LENGTH, bytes.len().to_string())
        .header(header::CONTENT_DISPOSITION, disposition)
        .body(Body::from(bytes))
        .map_err(|error| ApiError::internal(error.to_string()))
}

/// 把文本写进共享目录（无法直接键入的非 ASCII 文本用），返回文件路径。
///
/// 参数：dir 目标目录（不存在会创建）；name 文件名；text 内容。
/// 返回：写入的文件绝对路径（由 dir 决定）。
/// 错误：文件名非法时 InvalidInput；建目录或写文件失败时返回 io 错误。
/// 说明：同名文件会被静默覆盖（std::fs::write 会截断）。
pub fn write_share_text(dir: &Path, name: &str, text: &str) -> std::io::Result<PathBuf> {
    if !is_valid_entry_name(name) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "文件名不合法",
        ));
    }
    std::fs::create_dir_all(dir)?;
    let path = dir.join(name);
    std::fs::write(&path, text)?;
    Ok(path)
}

/// 网页界面：目录浏览、上传、下载、新建目录、删除（兼容 IE11）。
const INDEX_HTML: &str = include_str!("web/index.html");

// 测试集：路径与文件名校验。
// 覆盖：合法相对路径、越权路径（..、绝对路径、盘符、UNC、数据流）被拒、
// 合法与非法条目名。
#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn sanitize_accepts_relative_paths() {
        assert_eq!(sanitize_rel("a/b.txt"), Some(PathBuf::from("a/b.txt")));
        assert_eq!(sanitize_rel(""), Some(PathBuf::new()));
        assert_eq!(sanitize_rel("./a/./b"), Some(PathBuf::from("a/b")));
        assert_eq!(sanitize_rel("文档/报告 2026.pdf"), Some(PathBuf::from("文档/报告 2026.pdf")));
    }

    #[test]
    fn sanitize_rejects_escapes_and_absolute_paths() {
        for bad in [
            "..",
            "../secret.txt",
            "a/../../b",
            "/etc/passwd",
            "C:\\Windows",
            "C:Windows",
            "\\\\server\\share",
            "a/file.txt:stream",
        ] {
            assert_eq!(sanitize_rel(bad), None, "应拒绝: {bad}");
        }
    }

    #[test]
    fn entry_names_are_validated() {
        for good in ["report.txt", "中文 名.zip", "a-b_c.1", "CONSOLE.log"] {
            assert!(is_valid_entry_name(good), "应接受: {good}");
        }
        for bad in ["", ".", "..", "a/b", "a\\b", "CON", "nul.txt", "COM1", "x:y", "bad\u{1}name"] {
            assert!(!is_valid_entry_name(bad), "应拒绝: {bad}");
        }
    }
}
    // 注意：本用例位于 tests 模块之外（历史遗留的顶层函数），仍由测试框架收集。
    #[test]
    fn parses_http_range_specs() {
        assert_eq!(parse_range("bytes=0-3", 10), Some((0, 3)));
        assert_eq!(parse_range("bytes=5-", 10), Some((5, 9)));
        assert_eq!(parse_range("bytes=-3", 10), Some((7, 9)));
        assert_eq!(parse_range("bytes=8-100", 10), Some((8, 9)), "尾部截断");
        assert_eq!(parse_range("bytes=20-", 10), None, "超出范围");
        assert_eq!(parse_range("items=0-3", 10), None, "非 bytes 单位");
        assert_eq!(parse_range("bytes=9-2", 10), None, "结束小于开始");
        assert_eq!(parse_range("bytes=-0", 10), None);
        assert_eq!(parse_range("bytes=0-3", 0), None, "空文件");
    }


// 测试集：真实 HTTP 往返（本地临时目录 + TcpListener）。
// 覆盖：列表/上传/下载/新建/删除、首页、路径穿越与覆盖拒绝、令牌认证
// （Cookie、查询参数、请求头）、zip 下载、Range 与 SHA-256、只读模式、
// 文本写入共享目录、TOTP 登录。每个用例结束都 abort 服务并清理临时目录。
#[cfg(test)]
mod server_tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::SocketAddr;

    async fn start_temp_server(root: &Path) -> (SocketAddr, tokio::task::JoinHandle<()>) {
        let server = FileServer::new(root, None).expect("file server");
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let handle = tokio::spawn(async move {
            server.serve(listener).await.expect("serve");
        });
        (addr, handle)
    }

    fn temp_root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("usb-kvm-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    /// 最小 HTTP/1.1 客户端：Connection: close 后读到底。
    fn http(addr: SocketAddr, method: &str, target: &str, body: &[u8]) -> (u16, Vec<u8>) {
        let mut stream = std::net::TcpStream::connect(addr).expect("connect");
        write!(
            stream,
            "{method} {target} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
            body.len()
        )
        .expect("write headers");
        stream.write_all(body).expect("write body");
        stream.flush().ok();
        let mut buf = Vec::new();
        stream.read_to_end(&mut buf).expect("read response");
        let split = buf
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .expect("header terminator");
        let head = String::from_utf8_lossy(&buf[..split]).to_string();
        let status = head
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse().ok())
            .expect("status code");
        (status, buf[split + 4..].to_vec())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn serves_listing_upload_download_mkdir_delete() {
        let dir = temp_root("files");
        std::fs::write(dir.join("hello.txt"), b"hi").expect("seed file");
        std::fs::create_dir(dir.join("sub")).expect("seed dir");
        let (addr, handle) = start_temp_server(&dir).await;

        let (status, body) = http(addr, "GET", "/api/list?path=", b"");
        assert_eq!(status, 200);
        let entries: Vec<Entry> = serde_json::from_slice(&body).expect("entries json");
        assert!(entries.iter().any(|e| e.name == "hello.txt" && !e.is_dir));
        assert!(entries.iter().any(|e| e.name == "sub" && e.is_dir));

        let (status, _) = http(addr, "PUT", "/api/upload?path=&name=new.txt", b"hello upload");
        assert_eq!(status, 200);
        assert_eq!(std::fs::read(dir.join("new.txt")).expect("uploaded"), b"hello upload");

        let (status, body) = http(addr, "GET", "/api/download?path=new.txt", b"");
        assert_eq!(status, 200);
        assert_eq!(body, b"hello upload");

        let (status, _) = http(addr, "POST", "/api/mkdir?path=&name=made", b"");
        assert_eq!(status, 200);
        assert!(dir.join("made").is_dir());

        let (status, _) = http(addr, "DELETE", "/api/delete?path=new.txt", b"");
        assert_eq!(status, 200);
        assert!(!dir.join("new.txt").exists());

        let (status, body) = http(addr, "GET", "/", b"");
        assert_eq!(status, 200);
        let page = String::from_utf8_lossy(&body);
        assert!(page.contains("文件互传"), "首页应包含标题");
        assert!(page.contains("/api/list"), "首页应调用列表接口");

        handle.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn rejects_traversal_and_overwrite() {
        let dir = temp_root("guard");
        std::fs::write(dir.join("exists.txt"), b"keep").expect("seed file");
        let (addr, handle) = start_temp_server(&dir).await;

        let (status, _) = http(addr, "GET", "/api/download?path=../secret.txt", b"");
        assert_eq!(status, 400);
        let (status, _) = http(addr, "PUT", "/api/upload?path=&name=../evil.txt", b"x");
        assert_eq!(status, 400);
        let (status, _) = http(addr, "PUT", "/api/upload?path=&name=exists.txt", b"overwrite");
        assert_eq!(status, 409);
        assert_eq!(std::fs::read(dir.join("exists.txt")).expect("kept"), b"keep");
        let (status, _) = http(addr, "DELETE", "/api/delete?path=", b"");
        assert_eq!(status, 400);

        handle.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    async fn start_temp_server_with_token(
        root: &Path,
        token: &str,
    ) -> (SocketAddr, tokio::task::JoinHandle<()>) {
        let server = FileServer::new(root, Some(token.to_string())).expect("file server");
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let handle = tokio::spawn(async move {
            server.serve(listener).await.expect("serve");
        });
        (addr, handle)
    }

    /// 带响应头的 HTTP 客户端。
    fn http_full(
        addr: SocketAddr,
        method: &str,
        target: &str,
        body: &[u8],
        headers: &[(&str, &str)],
    ) -> (u16, String, Vec<u8>) {
        let mut stream = std::net::TcpStream::connect(addr).expect("connect");
        let mut request = format!(
            "{method} {target} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\nContent-Length: {}\r\n",
            body.len()
        );
        for (name, value) in headers {
            request.push_str(&format!("{name}: {value}\r\n"));
        }
        request.push_str("\r\n");
        stream.write_all(request.as_bytes()).expect("write headers");
        stream.write_all(body).expect("write body");
        stream.flush().ok();
        let mut buf = Vec::new();
        stream.read_to_end(&mut buf).expect("read response");
        let split = buf
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .expect("header terminator");
        let head = String::from_utf8_lossy(&buf[..split]).to_string();
        let status = head
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse().ok())
            .expect("status code");
        (status, head, buf[split + 4..].to_vec())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn requires_token_when_configured() {
        let dir = temp_root("auth");
        let (addr, handle) = start_temp_server_with_token(&dir, "secret-token").await;

        // 没有令牌：API 拒绝，首页给登录页
        let (status, _, _) = http_full(addr, "GET", "/api/list?path=", b"", &[]);
        assert_eq!(status, 401);
        let (status, _, body) = http_full(addr, "GET", "/", b"", &[]);
        assert_eq!(status, 200);
        assert!(String::from_utf8_lossy(&body).contains("token"), "应显示令牌输入框");

        // 首页带 ?token= 登录：返回页面并下发 Cookie
        let (status, headers, _) = http_full(addr, "GET", "/?token=secret-token", b"", &[]);
        assert_eq!(status, 200);
        assert!(
            headers.to_lowercase().contains("set-cookie: kvm_token=secret-token"),
            "{headers}"
        );

        // 带 Cookie 可以访问 API
        let (status, _, _) = http_full(
            addr,
            "GET",
            "/api/list?path=",
            b"",
            &[("Cookie", "kvm_token=secret-token")],
        );
        assert_eq!(status, 200);

        // 错误令牌一律拒绝
        let (status, _, _) = http_full(
            addr,
            "GET",
            "/api/list?path=",
            b"",
            &[("Cookie", "kvm_token=wrong")],
        );
        assert_eq!(status, 401);
        let (status, _, _) = http_full(addr, "GET", "/?token=wrong", b"", &[]);
        assert_eq!(status, 200, "错误令牌只显示登录页");

        // 上传同样需要认证
        let (status, _, _) = http_full(addr, "PUT", "/api/upload?path=&name=x.txt", b"x", &[]);
        assert_eq!(status, 401);
        assert!(!dir.join("x.txt").exists());

        // 请求头令牌（脚本/命令行用）
        let (status, _, _) = http_full(
            addr,
            "GET",
            "/api/list?path=",
            b"",
            &[("X-Auth-Token", "secret-token")],
        );
        assert_eq!(status, 200);

        handle.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn downloads_folder_as_zip() {
        let dir = temp_root("zip");
        std::fs::write(dir.join("a.txt"), b"alpha").expect("a");
        std::fs::create_dir(dir.join("sub")).expect("sub");
        std::fs::write(dir.join("sub/b.txt"), b"beta").expect("b");
        let (addr, handle) = start_temp_server(&dir).await;

        let (status, body) = http(addr, "GET", "/api/zip?path=", b"");
        assert_eq!(status, 200);
        let mut archive =
            zip::ZipArchive::new(std::io::Cursor::new(body)).expect("zip archive");
        let mut names: Vec<String> = (0..archive.len())
            .map(|index| {
                archive
                    .by_index(index)
                    .expect("entry")
                    .name()
                    .expect("entry name")
                    .to_string()
            })
            .collect();
        names.sort();
        assert_eq!(names, vec!["a.txt", "sub/", "sub/b.txt"]);

        handle.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn supports_range_and_hash() {
        let dir = temp_root("range");
        std::fs::write(dir.join("data.bin"), b"0123456789").expect("seed");
        std::fs::write(dir.join("hello.txt"), b"hello").expect("hello");
        let (addr, handle) = start_temp_server(&dir).await;

        let (status, headers, body) = http_full(
            addr,
            "GET",
            "/api/download?path=data.bin",
            b"",
            &[("Range", "bytes=2-4")],
        );
        assert_eq!(status, 206);
        assert!(
            headers.to_lowercase().contains("content-range: bytes 2-4/10"),
            "{headers}"
        );
        assert_eq!(body, b"234");

        let (status, _, body) = http_full(addr, "GET", "/api/hash?path=hello.txt", b"", &[]);
        assert_eq!(status, 200);
        assert_eq!(
            String::from_utf8_lossy(&body),
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
        );

        handle.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn read_only_mode_rejects_writes() {
        let dir = temp_root("readonly");
        std::fs::write(dir.join("keep.txt"), b"keep").expect("seed");
        let server = FileServer::new(&dir, None).expect("server").with_read_only(true);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let handle = tokio::spawn(async move {
            server.serve(listener).await.expect("serve");
        });

        let (status, _) = http(addr, "PUT", "/api/upload?path=&name=new.txt", b"x");
        assert_eq!(status, 403, "只读模式下不允许上传");
        let (status, _) = http(addr, "DELETE", "/api/delete?path=keep.txt", b"");
        assert_eq!(status, 403, "只读模式下不允许删除");
        let (status, _) = http(addr, "GET", "/api/list?path=", b"");
        assert_eq!(status, 200, "浏览不受影响");
        let (status, _) = http(addr, "GET", "/api/download?path=keep.txt", b"");
        assert_eq!(status, 200, "下载不受影响");

        handle.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn writes_text_into_the_share() {
        let dir = temp_root("sharetext");
        let path = write_share_text(&dir, "clip.txt", "中文内容").expect("write");
        assert_eq!(std::fs::read_to_string(&path).expect("read"), "中文内容");
        assert!(write_share_text(&dir, "../evil.txt", "x").is_err(), "非法名应拒绝");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn totp_is_required_at_login_when_configured() {
        let dir = temp_root("totp");
        let secret = b"12345678901234567890".to_vec();
        let server = FileServer::new(&dir, Some("tok".into()))
            .expect("server")
            .with_totp(secret.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let handle = tokio::spawn(async move {
            server.serve(listener).await.expect("serve");
        });

        // 只有令牌 → 登录页，不下发 Cookie
        let (status, headers, body) = http_full(addr, "GET", "/?token=tok", b"", &[]);
        assert_eq!(status, 200);
        assert!(!headers.to_lowercase().contains("set-cookie"), "不应登录");
        assert!(String::from_utf8_lossy(&body).contains("code"), "应要求验证码");

        // 错误验证码 → 登录页
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let wrong = (crate::net::totp::totp(&secret, now) + 1) % 1_000_000;
        let (_, headers, _) = http_full(
            addr,
            "GET",
            &format!("/?token=tok&code={wrong:06}"),
            b"",
            &[],
        );
        assert!(!headers.to_lowercase().contains("set-cookie"));

        // 正确验证码 → 下发 Cookie
        let code = crate::net::totp::totp(&secret, now);
        let (_, headers, _) = http_full(
            addr,
            "GET",
            &format!("/?token=tok&code={code:06}"),
            b"",
            &[],
        );
        assert!(
            headers.to_lowercase().contains("set-cookie: kvm_token=tok"),
            "{headers}"
        );

        handle.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }
}