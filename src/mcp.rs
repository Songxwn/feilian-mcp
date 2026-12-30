use std::net::IpAddr;
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::Router;
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWrite, AsyncWriteExt};

use crate::feilian::{query_pairs, truncate_chars, version, App, HttpOutcome};

struct RpcError {
    code: i64,
    message: String,
    data: Option<Value>,
}

impl RpcError {
    fn invalid_params(message: impl Into<String>) -> Self {
        Self {
            code: -32602,
            message: message.into(),
            data: None,
        }
    }
}

fn error_response(id: Value, code: i64, message: &str, data: Option<Value>) -> Value {
    let mut error = json!({ "code": code, "message": message });
    if let Some(data) = data {
        error["data"] = data;
    }
    json!({ "jsonrpc": "2.0", "id": id, "error": error })
}

// ---------------------------------------------------------------------------
// JSON-RPC / MCP dispatcher
// ---------------------------------------------------------------------------

/// 处理一条或多条 JSON-RPC 消息；通知（notification）返回 None。
pub async fn handle_incoming(app: &Arc<App>, payload: Value) -> Option<Value> {
    match payload {
        Value::Array(items) => {
            let mut responses = Vec::new();
            for item in items {
                if let Some(response) = handle_single(app, item).await {
                    responses.push(response);
                }
            }
            if responses.is_empty() {
                None
            } else {
                Some(Value::Array(responses))
            }
        }
        other => handle_single(app, other).await,
    }
}

async fn handle_single(app: &Arc<App>, payload: Value) -> Option<Value> {
    let Some(object) = payload.as_object() else {
        return Some(error_response(
            Value::Null,
            -32600,
            "Invalid Request: expected a JSON object",
            None,
        ));
    };
    let id = object.get("id").cloned();
    let method = object
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let params = object.get("params").cloned().unwrap_or(Value::Null);

    // 通知（没有 id）不返回任何响应
    let Some(id) = id else {
        return None;
    };
    if method.is_empty() {
        return Some(error_response(
            id,
            -32600,
            "Invalid Request: missing method",
            None,
        ));
    }

    let outcome: Result<Value, RpcError> = match method.as_str() {
        "initialize" => Ok(initialize_result(&params)),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": tool_definitions(app.catalog.len()) })),
        "tools/call" => call_tool(app, &params).await,
        "resources/list" => Ok(json!({ "resources": [] })),
        "resources/templates/list" => Ok(json!({ "resourceTemplates": [] })),
        "prompts/list" => Ok(json!({ "prompts": [] })),
        _ => Err(RpcError {
            code: -32601,
            message: format!("Method not found: {method}"),
            data: None,
        }),
    };

    Some(match outcome {
        Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
        Err(error) => error_response(id, error.code, &error.message, error.data),
    })
}

fn initialize_result(params: &Value) -> Value {
    let requested = params
        .get("protocolVersion")
        .and_then(Value::as_str)
        .unwrap_or("2025-03-26");
    let protocol_version = match requested {
        "2024-11-05" | "2025-03-26" | "2025-06-18" => requested,
        _ => "2025-03-26",
    };
    json!({
        "protocolVersion": protocol_version,
        "capabilities": {
            "tools": { "listChanged": false }
        },
        "serverInfo": {
            "name": "feilian-mcp",
            "version": version()
        },
        "instructions": "飞连 OpenAPI MCP 服务器。推荐流程：1) feilian_search_apis 搜索接口；2) feilian_get_api_doc 阅读完整参数、返回值和示例；3) feilian_request 按文档调用接口。请求路径只能是内置文档中的 /api/open/... 接口，不要在 path 中带查询字符串。凭证通过环境变量配置，无需在对话中提供。"
    })
}

// ---------------------------------------------------------------------------
// Tool definitions
// ---------------------------------------------------------------------------

fn tool_definitions(api_count: usize) -> Vec<Value> {
    let search_description = format!(
        "搜索内置的飞连 OpenAPI 接口目录（{api_count} 个接口）。按关键词匹配 API 名称、路径、分类、接口描述和参数名，返回匹配的接口列表（名称、方法、路径、分类、描述）。建议先用本工具找到目标接口，再用 feilian_get_api_doc 查看参数说明，最后调用 feilian_request。"
    );
    vec![
        json!({
            "name": "feilian_search_apis",
            "description": search_description,
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "搜索关键词：接口名称、业务名词、路径片段或参数名，中英文均可；留空可配合 category 列出分类下的接口"
                    },
                    "category": {
                        "type": "string",
                        "description": "可选，按分类过滤，例如：开放平台-部门与成员、开放平台-VPN、开放平台-Wi-Fi"
                    },
                    "limit": {
                        "type": "integer",
                        "description": "返回数量上限，1-30，默认 8",
                        "minimum": 1,
                        "maximum": 30
                    }
                },
                "additionalProperties": false
            },
            "annotations": {
                "title": "搜索飞连 API",
                "readOnlyHint": true,
                "openWorldHint": false
            }
        }),
        json!({
            "name": "feilian_get_api_doc",
            "description": "读取某个飞连 OpenAPI 接口的完整 Markdown 文档，包括 Path、Method、接口描述、请求参数（Headers/Path/Query/Body）、返回数据、请求示例和返回示例。调用 feilian_request 前应先阅读文档，以正确构造 query、body 和路径参数。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "api": {
                        "type": "string",
                        "description": "API 名称（如 “部门 - 获取部门列表”）、路径（如 /api/open/v1/department/list），或 “METHOD 路径”（如 “GET /api/open/v1/department/list”）"
                    }
                },
                "required": ["api"],
                "additionalProperties": false
            },
            "annotations": {
                "title": "读取飞连 API 文档",
                "readOnlyHint": true,
                "openWorldHint": false
            }
        }),
        json!({
            "name": "feilian_request",
            "description": "调用内置文档目录中的飞连 OpenAPI 接口。服务器自动使用环境变量中的 AccessKey 获取并缓存 access_token，将其放入 Authorization 请求头后发送请求，返回响应内容（JSON 已格式化）。默认处于只读模式（FEILIAN_READ_ONLY=true），仅允许 GET；只有运营者显式设置 FEILIAN_READ_ONLY=false 后才允许 POST 写操作。仅允许调用内置文档中的 /api/open/... 路径；路径中的 :参数（如 :type）请替换为安全的实际值；查询参数放到 query 对象，POST 请求体放到 body。飞连接口常见的业务错误会以 HTTP 200 + 非 0 code 返回，请注意检查响应中的 code 和 message。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": {
                        "type": "string",
                        "description": "文档中的接口路径（以 / 开头），例如 /api/open/v1/department/list。不要包含 ? 查询字符串，也不要传完整 URL。"
                    },
                    "method": {
                        "type": "string",
                        "enum": ["GET", "POST"],
                        "description": "可选；不填时根据内置文档自动推断"
                    },
                    "query": {
                        "type": "object",
                        "description": "可选；URL 查询参数对象，例如 {\"limit\": 20, \"offset\": 0}",
                        "additionalProperties": true
                    },
                    "body": {
                        "description": "可选；POST 请求体（通常为 JSON 对象）"
                    },
                    "force_refresh_token": {
                        "type": "boolean",
                        "description": "可选；强制重新获取 access_token 后重试"
                    }
                },
                "required": ["path"],
                "additionalProperties": false
            },
            "annotations": {
                "title": "调用飞连 OpenAPI",
                "readOnlyHint": false,
                "destructiveHint": true,
                "idempotentHint": false,
                "openWorldHint": true
            }
        }),
        json!({
            "name": "feilian_auth_status",
            "description": "查看飞连 MCP 的配置状态：是否配置服务端地址、凭证类型（access_key / static_env_token / none）、token 是否已缓存及剩余有效秒数。不会返回任何密钥或 token 明文。",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            },
            "annotations": {
                "title": "查看飞连认证状态",
                "readOnlyHint": true,
                "openWorldHint": false
            }
        }),
    ]
}

// ---------------------------------------------------------------------------
// Tool implementations
// ---------------------------------------------------------------------------

async fn call_tool(app: &Arc<App>, params: &Value) -> Result<Value, RpcError> {
    let Some(name) = params.get("name").and_then(Value::as_str) else {
        return Err(RpcError::invalid_params("tools/call 缺少 name 参数"));
    };
    let arguments = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
    if !arguments.is_object() {
        return Err(RpcError::invalid_params(
            "tools/call 的 arguments 必须是 JSON 对象",
        ));
    }

    let (text, is_error) = match name {
        "feilian_search_apis" => tool_search(app, &arguments),
        "feilian_get_api_doc" => tool_get_doc(app, &arguments),
        "feilian_request" => tool_request(app, &arguments).await,
        "feilian_auth_status" => tool_auth_status(app).await,
        _ => {
            return Err(RpcError {
                code: -32602,
                message: format!("Unknown tool: {name}"),
                data: None,
            })
        }
    };

    Ok(json!({
        "content": [ { "type": "text", "text": text } ],
        "isError": is_error
    }))
}

fn tool_search(app: &Arc<App>, args: &Value) -> (String, bool) {
    #[derive(Deserialize)]
    struct SearchArgs {
        #[serde(default)]
        query: String,
        #[serde(default)]
        category: Option<String>,
        #[serde(default)]
        limit: Option<u32>,
    }

    let parsed: SearchArgs = match serde_json::from_value(args.clone()) {
        Ok(value) => value,
        Err(error) => return (format!("参数错误: {error}"), true),
    };
    let limit = parsed.limit.unwrap_or(8).clamp(1, 30) as usize;
    let results = app
        .catalog
        .search(&parsed.query, parsed.category.as_deref(), limit);
    if results.is_empty() {
        return (
            format!(
                "未找到匹配的 API（query={:?}）。\n建议：换用更短的关键词，例如“部门”“用户”“VPN”“日志”；或留空 query 并配合 category 列出某个分类下的接口。",
                parsed.query
            ),
            false,
        );
    }

    let apis: Vec<Value> = results
        .iter()
        .map(|doc| {
            json!({
                "name": doc.summary.name,
                "category": doc.summary.category,
                "method": doc.summary.method,
                "path": doc.summary.path,
                "description": truncate_chars(&doc.summary.description, 220),
            })
        })
        .collect();
    let output = json!({ "count": apis.len(), "apis": apis });
    (
        serde_json::to_string_pretty(&output).unwrap_or_else(|_| output.to_string()),
        false,
    )
}

fn tool_get_doc(app: &Arc<App>, args: &Value) -> (String, bool) {
    #[derive(Deserialize)]
    struct DocArgs {
        api: String,
    }

    let parsed: DocArgs = match serde_json::from_value(args.clone()) {
        Ok(value) => value,
        Err(error) => return (format!("参数错误: {error}"), true),
    };

    match app.catalog.find_doc(&parsed.api) {
        Ok(doc) => (doc.section.clone(), false),
        Err(candidates) => {
            if candidates.is_empty() {
                (
                    format!(
                        "未找到 API：{}。请先使用 feilian_search_apis 搜索接口名称或路径。",
                        parsed.api
                    ),
                    true,
                )
            } else {
                let lines: Vec<String> = candidates
                    .iter()
                    .take(20)
                    .map(|doc| {
                        format!(
                            "- {} {} — {}（{}）",
                            doc.summary.method,
                            doc.summary.path,
                            doc.summary.name,
                            doc.summary.category
                        )
                    })
                    .collect();
                let more = if candidates.len() > 20 {
                    format!("\n... 以及另外 {} 个匹配项", candidates.len() - 20)
                } else {
                    String::new()
                };
                (
                    format!(
                        "找到 {} 个匹配的 API，请用更精确的名称、路径或 “METHOD 路径” 重新调用 feilian_get_api_doc：\n{}{}",
                        candidates.len(),
                        lines.join("\n"),
                        more
                    ),
                    false,
                )
            }
        }
    }
}

async fn tool_request(app: &Arc<App>, args: &Value) -> (String, bool) {
    #[derive(Deserialize)]
    struct RequestArgs {
        path: String,
        #[serde(default)]
        method: Option<String>,
        #[serde(default)]
        query: Option<Value>,
        #[serde(default)]
        body: Option<Value>,
        #[serde(default)]
        force_refresh_token: Option<bool>,
    }

    let parsed: RequestArgs = match serde_json::from_value(args.clone()) {
        Ok(value) => value,
        Err(error) => return (format!("参数错误: {error}"), true),
    };
    let raw_path = parsed.path.trim();
    if raw_path.is_empty() {
        return ("path 不能为空".to_string(), true);
    }
    if raw_path.starts_with("http://") || raw_path.starts_with("https://") {
        return (
            "path 必须使用文档中的相对路径（以 / 开头），不能传完整 URL".to_string(),
            true,
        );
    }
    if raw_path.contains('?') || raw_path.contains('#') {
        return (
            "path 中不要包含查询字符串或 URL 片段（? / #），查询参数请放在 query 对象里".to_string(),
            true,
        );
    }
    if raw_path.starts_with("//")
        || raw_path.contains('\\')
        || raw_path
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control())
    {
        return (
            "path 中不能包含反斜杠、双斜杠开头、空白或控制字符".to_string(),
            true,
        );
    }

    let (method, path) = match app.catalog.resolve_request(parsed.method.as_deref(), raw_path) {
        Ok(value) => value,
        Err(error) => return (error, true),
    };
    if app.config.read_only && method != "GET" {
        return (
            format!(
                "当前为只读模式（FEILIAN_READ_ONLY=true），已拒绝 {method} {path} 写操作。如需写操作，请显式设置 FEILIAN_READ_ONLY=false，并为 MCP 使用最小权限的飞连 AccessKey。"
            ),
            true,
        );
    }

    let query = match parsed.query {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Object(map)) => query_pairs(&map),
        Some(_) => {
            return (
                "query 必须是 JSON 对象，例如 {\"limit\": 20, \"offset\": 0}".to_string(),
                true,
            )
        }
    };
    let body = parsed.body.filter(|value| !value.is_null());
    if method == "GET" && body.is_some() {
        return (
            "GET 请求不支持 body 参数，请把参数放到 query 中".to_string(),
            true,
        );
    }

    match app
        .client
        .request(
            &method,
            &path,
            &query,
            body.as_ref(),
            parsed.force_refresh_token.unwrap_or(false),
        )
        .await
    {
        Ok(outcome) => format_http_outcome(&outcome),
        Err(error) => (error, true),
    }
}

fn format_http_outcome(outcome: &HttpOutcome) -> (String, bool) {
    let raw = outcome.body_text.trim();
    let body = if raw.is_empty() {
        String::new()
    } else {
        match serde_json::from_str::<Value>(raw) {
            Ok(value) => serde_json::to_string_pretty(&value).unwrap_or_else(|_| raw.to_string()),
            Err(_) => raw.to_string(),
        }
    };
    let body = truncate_chars(&body, 120_000);
    if outcome.ok {
        if body.is_empty() {
            (format!("HTTP {}（空响应）", outcome.status), false)
        } else {
            (body, false)
        }
    } else {
        (
            format!("HTTP {} 请求失败\n{}", outcome.status, body),
            true,
        )
    }
}

async fn tool_auth_status(app: &Arc<App>) -> (String, bool) {
    let status = app.client.auth_status().await;
    (
        serde_json::to_string_pretty(&status).unwrap_or_else(|_| status.to_string()),
        false,
    )
}

// ---------------------------------------------------------------------------
// Transports: stdio and Streamable HTTP (stateless)
// ---------------------------------------------------------------------------

pub async fn run_stdio(app: Arc<App>) -> Result<(), String> {
    let mut lines = tokio::io::BufReader::new(tokio::io::stdin()).lines();
    let mut stdout = tokio::io::stdout();

    while let Some(line) = lines
        .next_line()
        .await
        .map_err(|error| format!("读取 stdin 失败: {error}"))?
    {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let payload: Value = match serde_json::from_str(line) {
            Ok(value) => value,
            Err(error) => {
                let response =
                    error_response(Value::Null, -32700, &format!("Parse error: {error}"), None);
                write_json_line(&mut stdout, &response).await?;
                continue;
            }
        };
        if let Some(response) = handle_incoming(&app, payload).await {
            write_json_line(&mut stdout, &response).await?;
        }
    }
    Ok(())
}

async fn write_json_line<W: AsyncWrite + Unpin>(writer: &mut W, value: &Value) -> Result<(), String> {
    let text = serde_json::to_string(value).map_err(|error| format!("序列化 JSON 失败: {error}"))?;
    writer
        .write_all(text.as_bytes())
        .await
        .map_err(|error| format!("写入 stdout 失败: {error}"))?;
    writer
        .write_all(b"\n")
        .await
        .map_err(|error| format!("写入 stdout 失败: {error}"))?;
    writer
        .flush()
        .await
        .map_err(|error| format!("刷新 stdout 失败: {error}"))?;
    Ok(())
}

const MIN_HTTP_TOKEN_LEN: usize = 32;

pub async fn run_http(app: Arc<App>, listen: &str) -> Result<(), String> {
    let addr = normalize_listen(listen);
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .map_err(|error| format!("监听 {addr} 失败: {error}"))?;
    let local = listener
        .local_addr()
        .map_err(|error| format!("读取监听地址失败: {error}"))?;
    let local_addr = local.to_string();
    let http_token = app
        .config
        .http_token
        .as_deref()
        .map(str::trim)
        .filter(|token| !token.is_empty());
    validate_http_security(local.ip(), http_token)?;
    if http_token.is_none() {
        eprintln!(
            "[feilian-mcp] 警告: 未设置 MCP_HTTP_TOKEN，仅允许本机回环访问，并校验 Origin/Host 与 Content-Type。"
        );
    }

    let router = Router::new()
        .route("/", get(index_handler))
        .route("/healthz", get(healthz_handler))
        .route("/mcp", post(mcp_handler))
        .with_state(app.clone());

    eprintln!(
        "[feilian-mcp] MCP Streamable HTTP 监听 http://{local_addr}/mcp （健康检查 http://{local_addr}/healthz）"
    );
    axum::serve(listener, router)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .map_err(|error| format!("HTTP 服务异常: {error}"))
}

/// HTTP 模式安全校验：非回环监听必须配置足够长的 MCP_HTTP_TOKEN。
fn validate_http_security(listen_ip: IpAddr, http_token: Option<&str>) -> Result<(), String> {
    if let Some(token) = http_token {
        let length = token.chars().count();
        if length < MIN_HTTP_TOKEN_LEN {
            return Err(format!(
                "MCP_HTTP_TOKEN 过短（当前 {length} 个字符），请至少使用 {MIN_HTTP_TOKEN_LEN} 个字符的随机值，例如: openssl rand -hex 24"
            ));
        }
        return Ok(());
    }
    if listen_ip.is_loopback() {
        Ok(())
    } else {
        Err(format!(
            "HTTP 模式监听非回环地址 {listen_ip} 时必须设置 MCP_HTTP_TOKEN（至少 {MIN_HTTP_TOKEN_LEN} 个字符的随机值，例如: openssl rand -hex 24）；仅本机使用请改为 --listen 127.0.0.1:8080。"
        ))
    }
}

fn normalize_listen(listen: &str) -> String {
    let listen = listen.trim();
    if let Some(rest) = listen.strip_prefix(':') {
        format!("0.0.0.0:{rest}")
    } else if !listen.contains(':') {
        format!("0.0.0.0:{listen}")
    } else {
        listen.to_string()
    }
}

async fn healthz_handler() -> &'static str {
    "ok\n"
}

async fn index_handler(State(app): State<Arc<App>>) -> impl IntoResponse {
    axum::Json(json!({
        "name": "feilian-mcp",
        "version": version(),
        "apis": app.catalog.len(),
        "mcp_endpoint": "/mcp",
        "health": "/healthz",
        "read_only": app.config.read_only
    }))
}

async fn mcp_handler(State(app): State<Arc<App>>, headers: HeaderMap, body: Bytes) -> Response {
    // 浏览器跨站 / DNS rebinding 防护：存在 Origin 时必须在白名单中
    if !origin_allowed(&headers, &app.config.allowed_origins) {
        return (
            StatusCode::FORBIDDEN,
            axum::Json(json!({
                "error": "forbidden_origin",
                "message": "Origin 不在 MCP_ALLOWED_ORIGINS 允许列表中；非浏览器 MCP 客户端请不要发送 Origin"
            })),
        )
            .into_response();
    }
    if !host_allowed(&headers, &app) {
        return (
            StatusCode::FORBIDDEN,
            axum::Json(json!({
                "error": "forbidden_host",
                "message": "Host 不被允许；请使用允许的主机名访问，或通过 MCP_ALLOWED_HOSTS 配置允许的主机名"
            })),
        )
            .into_response();
    }
    if let Some(expected) = app
        .config
        .http_token
        .as_deref()
        .map(str::trim)
        .filter(|token| !token.is_empty())
    {
        if !http_token_valid(&headers, expected) {
            return (
                StatusCode::UNAUTHORIZED,
                axum::Json(json!({
                    "error": "unauthorized",
                    "message": "缺少或错误的 MCP_HTTP_TOKEN（请使用 Authorization: Bearer <token> 或 X-API-Key）"
                })),
            )
                .into_response();
        }
    }
    if !is_json_content_type(&headers) {
        return (
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            axum::Json(json!({
                "error": "unsupported_media_type",
                "message": "Content-Type 必须为 application/json"
            })),
        )
            .into_response();
    }

    let payload: Value = match serde_json::from_slice(&body) {
        Ok(value) => value,
        Err(error) => {
            return axum::Json(error_response(
                Value::Null,
                -32700,
                &format!("Parse error: {error}"),
                None,
            ))
            .into_response();
        }
    };

    match handle_incoming(&app, payload).await {
        Some(response) => axum::Json(response).into_response(),
        None => StatusCode::ACCEPTED.into_response(),
    }
}

fn origin_allowed(headers: &HeaderMap, allowed: &[String]) -> bool {
    let Some(value) = headers.get(header::ORIGIN) else {
        return true;
    };
    let Ok(origin) = value.to_str() else {
        return false;
    };
    let origin = origin.trim().trim_end_matches('/').to_ascii_lowercase();
    if origin.is_empty() {
        return false;
    }
    allowed
        .iter()
        .any(|item| item.trim().trim_end_matches('/').eq_ignore_ascii_case(&origin))
}

fn normalize_host(value: &str) -> String {
    let host = value.trim().to_ascii_lowercase();
    if host.starts_with('[') {
        if let Some(end) = host.find(']') {
            return host[..=end].to_string();
        }
    }
    if let Some((name, port)) = host.rsplit_once(':') {
        if !name.contains(':') && !port.is_empty() && port.chars().all(|ch| ch.is_ascii_digit()) {
            return name.to_string();
        }
    }
    host
}

fn host_allowed(headers: &HeaderMap, app: &App) -> bool {
    let configured = &app.config.allowed_hosts;
    let has_token = app
        .config
        .http_token
        .as_deref()
        .map(|token| !token.trim().is_empty())
        .unwrap_or(false);
    // 配置了 MCP_ALLOWED_HOSTS，或本地无 token 模式时强制校验 Host；
    // 配置了 token 且未指定 Host 白名单时依赖 token/origin 防护，允许任意主机名。
    if configured.is_empty() && has_token {
        return true;
    }
    let Some(host) = headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .map(normalize_host)
    else {
        return false;
    };
    if host.is_empty() {
        return false;
    }
    if !configured.is_empty() {
        return configured
            .iter()
            .any(|allowed| normalize_host(allowed) == host);
    }
    matches!(host.as_str(), "localhost" | "127.0.0.1" | "[::1]" | "::1")
}

fn is_json_content_type(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map(|value| {
            value
                .split(';')
                .next()
                .map(|media_type| media_type.trim().eq_ignore_ascii_case("application/json"))
                .unwrap_or(false)
        })
        .unwrap_or(false)
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut difference = 0_u8;
    for (left_byte, right_byte) in left.iter().zip(right.iter()) {
        difference |= *left_byte ^ *right_byte;
    }
    difference == 0
}

fn token_matches(candidate: &str, expected: &str) -> bool {
    constant_time_eq(candidate.as_bytes(), expected.as_bytes())
}

fn http_token_valid(headers: &HeaderMap, expected: &str) -> bool {
    let bearer_ok = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .map(|value| {
            let value = value.trim();
            token_matches(value, expected)
                || value
                    .strip_prefix("Bearer ")
                    .or_else(|| value.strip_prefix("bearer "))
                    .map(|token| token_matches(token.trim(), expected))
                    .unwrap_or(false)
        })
        .unwrap_or(false);
    let api_key_ok = headers
        .get("x-api-key")
        .and_then(|value| value.to_str().ok())
        .map(|value| token_matches(value.trim(), expected))
        .unwrap_or(false);
    bearer_ok || api_key_ok
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut signal) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            signal.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feilian::{App, Catalog, Config};

    fn base_config() -> Config {
        Config {
            base_url: None,
            access_key_id: None,
            access_key_secret: None,
            static_token: None,
            http_token: None,
            allowed_origins: Vec::new(),
            allowed_hosts: Vec::new(),
            allow_insecure_http: false,
            read_only: true,
            timeout_secs: 10,
        }
    }

    fn test_app_with(config: Config) -> Arc<App> {
        Arc::new(App::with_catalog(config, Catalog::from_embedded()))
    }

    fn test_app() -> Arc<App> {
        test_app_with(base_config())
    }

    async fn rpc(app: &Arc<App>, request: Value) -> Value {
        handle_incoming(app, request)
            .await
            .expect("expected a JSON-RPC response")
    }

    async fn call_tool(app: &Arc<App>, name: &str, arguments: Value) -> (String, bool) {
        let response = rpc(
            app,
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": { "name": name, "arguments": arguments }
            }),
        )
        .await;
        let result = &response["result"];
        let text = result["content"][0]["text"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let is_error = result["isError"].as_bool().unwrap_or(false);
        (text, is_error)
    }

    #[tokio::test]
    async fn initialize_and_list_tools() {
        let app = test_app();
        let response = rpc(
            &app,
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "protocolVersion": "2025-03-26",
                    "capabilities": {},
                    "clientInfo": { "name": "test", "version": "1.0" }
                }
            }),
        )
        .await;
        assert_eq!(response["result"]["serverInfo"]["name"], "feilian-mcp");
        assert_eq!(response["result"]["protocolVersion"], "2025-03-26");
        assert!(response["result"]["capabilities"]["tools"].is_object());

        let response = rpc(
            &app,
            json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {} }),
        )
        .await;
        let names: Vec<&str> = response["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            vec![
                "feilian_search_apis",
                "feilian_get_api_doc",
                "feilian_request",
                "feilian_auth_status"
            ]
        );
    }

    #[tokio::test]
    async fn notification_has_no_response() {
        let app = test_app();
        let response = handle_incoming(
            &app,
            json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
        )
        .await;
        assert!(response.is_none());
    }

    #[tokio::test]
    async fn search_doc_and_auth_tools_work() {
        let app = test_app();

        let (text, is_error) = call_tool(
            &app,
            "feilian_search_apis",
            json!({ "query": "部门列表", "limit": 3 }),
        )
        .await;
        assert!(!is_error, "{text}");
        assert!(text.contains("获取部门列表"), "{text}");

        let (text, is_error) = call_tool(
            &app,
            "feilian_get_api_doc",
            json!({ "api": "部门 - 获取部门列表" }),
        )
        .await;
        assert!(!is_error, "{text}");
        assert!(text.contains("#### 请求参数"), "{text}");
        assert!(text.contains("#### 返回数据"), "{text}");

        let (text, is_error) = call_tool(&app, "feilian_auth_status", json!({})).await;
        assert!(!is_error, "{text}");
        assert!(text.contains("\"token_mode\": \"none\""), "{text}");
        assert!(text.contains("\"read_only\": true"), "{text}");
    }

    #[tokio::test]
    async fn request_without_base_url_reports_clear_error() {
        let app = test_app();
        let (text, is_error) = call_tool(
            &app,
            "feilian_request",
            json!({ "path": "/api/open/v1/department/list" }),
        )
        .await;
        assert!(is_error);
        assert!(text.contains("FEILIAN_BASE_URL"), "{text}");
    }

    #[tokio::test]
    async fn request_rejects_undocumented_paths_and_unknown_tools() {
        let app = test_app();
        let (text, is_error) = call_tool(
            &app,
            "feilian_request",
            json!({ "path": "https://evil.example.com/api/open/v1/department/list" }),
        )
        .await;
        assert!(is_error);
        assert!(text.contains("相对路径"), "{text}");

        let (text, is_error) = call_tool(
            &app,
            "feilian_request",
            json!({ "path": "/api/open/v1/department/list", "method": "DELETE" }),
        )
        .await;
        assert!(is_error);
        assert!(text.contains("仅支持 GET / POST"), "{text}");

        let response = rpc(
            &app,
            json!({
                "jsonrpc": "2.0",
                "id": 9,
                "method": "tools/call",
                "params": { "name": "no_such_tool", "arguments": {} }
            }),
        )
        .await;
        assert_eq!(response["error"]["code"], -32602);
    }

    #[tokio::test]
    async fn request_rejects_fragments_and_unsafe_path_parameters() {
        let app = test_app();
        let (text, is_error) = call_tool(
            &app,
            "feilian_request",
            json!({ "path": "/api/open/v1/security/edlp/events/evidence/file#x" }),
        )
        .await;
        assert!(is_error);
        assert!(text.contains("片段"), "{text}");

        let (text, is_error) = call_tool(
            &app,
            "feilian_request",
            json!({ "path": "/api/open/v1/security/edlp/events/evidence/..%2Ftoken" }),
        )
        .await;
        assert!(is_error);
        assert!(text.contains("不在内置"), "{text}");
    }

    #[tokio::test]
    async fn read_only_mode_blocks_post_until_disabled() {
        let app = test_app();
        let (text, is_error) = call_tool(
            &app,
            "feilian_request",
            json!({
                "path": "/api/open/v1/department/create",
                "body": { "name": "x", "parent_id": "od_x", "type": 2 }
            }),
        )
        .await;
        assert!(is_error);
        assert!(text.contains("只读模式"), "{text}");

        let mut config = base_config();
        config.read_only = false;
        let writable_app = test_app_with(config);
        let (text, is_error) = call_tool(
            &writable_app,
            "feilian_request",
            json!({ "path": "/api/open/v1/department/create", "body": { "name": "x" } }),
        )
        .await;
        assert!(is_error);
        // 写操作放行后才会进入客户端请求阶段，此时因未配置 base_url 报错
        assert!(text.contains("FEILIAN_BASE_URL"), "{text}");
    }

    #[test]
    fn http_security_validation_requires_token_for_non_loopback() {
        let loopback: IpAddr = "127.0.0.1".parse().unwrap();
        let any: IpAddr = "0.0.0.0".parse().unwrap();
        assert!(validate_http_security(loopback, None).is_ok());
        assert!(validate_http_security(any, None).is_err());
        assert!(validate_http_security(any, Some("too-short")).is_err());
        assert!(validate_http_security(loopback, Some("short")).is_err());
        let strong = "a".repeat(MIN_HTTP_TOKEN_LEN);
        assert!(validate_http_security(any, Some(&strong)).is_ok());
    }

    #[test]
    fn origin_host_and_content_type_checks() {
        let mut headers = HeaderMap::new();
        assert!(origin_allowed(&headers, &[]));
        headers.insert(
            header::ORIGIN,
            axum::http::HeaderValue::from_static("https://evil.example"),
        );
        assert!(!origin_allowed(&headers, &[]));
        assert!(origin_allowed(
            &headers,
            &["https://evil.example".to_string()]
        ));
        assert!(!origin_allowed(
            &headers,
            &["https://good.example".to_string()]
        ));

        headers.remove(header::ORIGIN);
        let app = test_app();
        assert!(!host_allowed(&headers, &app));
        headers.insert(
            header::HOST,
            axum::http::HeaderValue::from_static("evil.example:8080"),
        );
        assert!(!host_allowed(&headers, &app));
        headers.insert(
            header::HOST,
            axum::http::HeaderValue::from_static("127.0.0.1:8080"),
        );
        assert!(host_allowed(&headers, &app));

        let mut config = base_config();
        config.http_token = Some("a".repeat(MIN_HTTP_TOKEN_LEN));
        let token_app = test_app_with(config);
        headers.insert(
            header::HOST,
            axum::http::HeaderValue::from_static("mcp.example.com:8080"),
        );
        assert!(host_allowed(&headers, &token_app));

        let mut config = base_config();
        config.allowed_hosts = vec!["mcp.example.com".to_string()];
        let host_app = test_app_with(config);
        assert!(host_allowed(&headers, &host_app));
        headers.insert(
            header::HOST,
            axum::http::HeaderValue::from_static("evil.example"),
        );
        assert!(!host_allowed(&headers, &host_app));

        let mut headers = HeaderMap::new();
        assert!(!is_json_content_type(&headers));
        headers.insert(
            header::CONTENT_TYPE,
            axum::http::HeaderValue::from_static("text/plain"),
        );
        assert!(!is_json_content_type(&headers));
        headers.insert(
            header::CONTENT_TYPE,
            axum::http::HeaderValue::from_static("application/json; charset=utf-8"),
        );
        assert!(is_json_content_type(&headers));
    }

    #[test]
    fn bearer_and_api_key_validation() {
        let expected = "a".repeat(MIN_HTTP_TOKEN_LEN);
        let mut headers = HeaderMap::new();
        assert!(!http_token_valid(&headers, &expected));
        headers.insert(
            header::AUTHORIZATION,
            axum::http::HeaderValue::from_str(&format!("Bearer {expected}")).unwrap(),
        );
        assert!(http_token_valid(&headers, &expected));
        headers.insert(
            "x-api-key",
            axum::http::HeaderValue::from_str(&expected).unwrap(),
        );
        assert!(http_token_valid(&headers, &expected));
    }
}
