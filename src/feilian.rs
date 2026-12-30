use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{json, Map, Value};
use tokio::sync::Mutex;

pub fn version() -> &'static str {
    option_env!("FEILIAN_MCP_VERSION").unwrap_or(env!("CARGO_PKG_VERSION"))
}

pub fn is_cjk(c: char) -> bool {
    matches!(c as u32, 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF)
}

pub fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max).collect();
    out.push_str("\n...[内容过长，已截断]");
    out
}

const EMBEDDED_DOCS: &str = include_str!("../assets/feilian_openapi.md");

pub const TOKEN_PATH: &str = "/api/open/v1/token";

#[derive(Clone, Debug)]
pub struct Config {
    /// 飞连服务端地址，例如 https://feilian.example.com（不含末尾 /）
    pub base_url: Option<String>,
    pub access_key_id: Option<String>,
    pub access_key_secret: Option<String>,
    /// 直接指定 access_token（可选，设置后不再调用 token 接口刷新）
    pub static_token: Option<String>,
    /// 可选：保护 HTTP MCP 端点的 Bearer Token
    pub http_token: Option<String>,
    /// 允许的浏览器 Origin（逗号分隔）；为空时拒绝任何携带 Origin 的请求
    pub allowed_origins: Vec<String>,
    /// 允许的 Host 主机名（逗号分隔）；为空时在无 token 的本地模式只允许回环主机名
    pub allowed_hosts: Vec<String>,
    /// 允许对非回环地址使用明文 http:// 的 FEILIAN_BASE_URL（仅建议本地测试）
    pub allow_insecure_http: bool,
    /// 只读模式：默认 true，拒绝所有非 GET 的飞连接口调用
    pub read_only: bool,
    pub timeout_secs: u64,
}

impl Config {
    pub fn from_env() -> Self {
        fn get(names: &[&str]) -> Option<String> {
            for name in names {
                if let Ok(value) = std::env::var(name) {
                    let value = value.trim().to_string();
                    if !value.is_empty() {
                        return Some(value);
                    }
                }
            }
            None
        }

        let base_url = get(&["FEILIAN_BASE_URL", "FEILIAN_API_BASE", "FEILIAN_ENDPOINT"])
            .map(|url| url.trim_end_matches('/').to_string());
        let timeout_secs = get(&["FEILIAN_TIMEOUT_SEC"])
            .and_then(|value| value.parse::<u64>().ok())
            .map(|value| value.clamp(1, 300))
            .unwrap_or(30);
        let split_list = |names: &[&str]| -> Vec<String> {
            get(names)
                .map(|value| {
                    value
                        .split(',')
                        .map(|item| item.trim().to_ascii_lowercase())
                        .filter(|item| !item.is_empty())
                        .collect()
                })
                .unwrap_or_default()
        };
        let allowed_origins = split_list(&["MCP_ALLOWED_ORIGINS"])
            .into_iter()
            .map(|origin| origin.trim_end_matches('/').to_string())
            .collect();
        let allowed_hosts = split_list(&["MCP_ALLOWED_HOSTS"]);
        let allow_insecure_http = matches!(
            get(&["FEILIAN_ALLOW_INSECURE_HTTP"])
                .map(|value| value.to_ascii_lowercase())
                .as_deref(),
            Some("1") | Some("true") | Some("yes") | Some("on")
        );
        // 默认只读：只有显式设置 false/0/no/off 时才允许 POST 写操作
        let read_only = !matches!(
            get(&["FEILIAN_READ_ONLY"])
                .map(|value| value.to_ascii_lowercase())
                .as_deref(),
            Some("false") | Some("0") | Some("no") | Some("off")
        );

        Self {
            base_url,
            access_key_id: get(&["FEILIAN_ACCESS_KEY_ID", "FEILIAN_APP_KEY"]),
            access_key_secret: get(&["FEILIAN_ACCESS_KEY_SECRET", "FEILIAN_APP_SECRET"]),
            static_token: get(&["FEILIAN_ACCESS_TOKEN"]),
            http_token: get(&["MCP_HTTP_TOKEN", "MCP_AUTH_TOKEN"]),
            allowed_origins,
            allowed_hosts,
            allow_insecure_http,
            read_only,
            timeout_secs,
        }
    }
}

// ---------------------------------------------------------------------------
// API catalog parsed from the embedded 飞连 OpenAPI Markdown documentation
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize)]
pub struct ApiSummary {
    pub name: String,
    pub category: String,
    pub method: String,
    pub path: String,
    pub description: String,
}

#[derive(Clone, Debug)]
pub struct ApiDoc {
    pub summary: ApiSummary,
    pub section: String,
    name_lower: String,
    path_lower: String,
    category_lower: String,
    desc_lower: String,
    section_lower: String,
}

pub struct Catalog {
    apis: Vec<ApiDoc>,
    doc_bytes: usize,
}

impl Catalog {
    pub fn from_embedded() -> Self {
        Self::parse(EMBEDDED_DOCS)
    }

    pub fn parse(markdown: &str) -> Self {
        let mut apis = Vec::new();
        let mut category = String::new();
        let mut current: Option<(String, String, Vec<String>)> = None;

        for line in markdown.lines() {
            if let Some(rest) = line.strip_prefix("### ") {
                if let Some((name, cat, lines)) = current.take() {
                    finish_section(&name, &cat, &lines, &mut apis);
                }
                current = Some((rest.trim().to_string(), category.clone(), vec![line.to_string()]));
            } else if let Some(rest) = line.strip_prefix("## ") {
                if let Some((name, cat, lines)) = current.take() {
                    finish_section(&name, &cat, &lines, &mut apis);
                }
                category = rest.trim().to_string();
            } else if let Some(rest) = line.strip_prefix("# ") {
                if let Some((name, cat, lines)) = current.take() {
                    finish_section(&name, &cat, &lines, &mut apis);
                }
                category = rest.trim().to_string();
            } else if let Some((_, _, lines)) = current.as_mut() {
                lines.push(line.to_string());
            }
        }
        if let Some((name, cat, lines)) = current.take() {
            finish_section(&name, &cat, &lines, &mut apis);
        }

        Self {
            apis,
            doc_bytes: markdown.len(),
        }
    }

    pub fn len(&self) -> usize {
        self.apis.len()
    }

    pub fn is_empty(&self) -> bool {
        self.apis.is_empty()
    }

    pub fn doc_bytes(&self) -> usize {
        self.doc_bytes
    }

    pub fn apis(&self) -> &[ApiDoc] {
        &self.apis
    }

    /// 关键词搜索：匹配名称、路径、分类、接口描述和整节正文（含参数名）。
    /// 支持中文按字覆盖率兜底，例如 “部门列表” 能匹配 “部门 - 获取部门列表”。
    pub fn search(&self, query: &str, category: Option<&str>, limit: usize) -> Vec<&ApiDoc> {
        let terms: Vec<String> = query
            .to_lowercase()
            .split_whitespace()
            .map(|term| term.trim().to_string())
            .filter(|term| !term.is_empty())
            .collect();
        let category_filter = category
            .map(|value| value.trim().to_lowercase())
            .filter(|value| !value.is_empty());
        let limit = limit.max(1);

        let mut scored: Vec<(f64, usize)> = Vec::new();
        for (index, api) in self.apis.iter().enumerate() {
            if let Some(filter) = &category_filter {
                if !api.category_lower.contains(filter.as_str()) {
                    continue;
                }
            }
            if terms.is_empty() {
                scored.push((1.0, index));
                continue;
            }

            let mut total = 0.0_f64;
            let mut matched_all = true;
            for term in &terms {
                let mut score = 0.0_f64;
                if api.name_lower.contains(term.as_str()) {
                    score += if api.name_lower == *term { 30.0 } else { 15.0 };
                }
                if api.path_lower.contains(term.as_str()) {
                    score += 9.0;
                }
                if api.category_lower.contains(term.as_str()) {
                    score += 5.0;
                }
                if api.desc_lower.contains(term.as_str()) {
                    score += 5.0;
                }
                if score == 0.0 && api.section_lower.contains(term.as_str()) {
                    score += 2.5;
                }
                // 中文连续词（如“部门列表”）在名称中可能被 “ - 获取” 隔开，按字符覆盖率兜底
                if score == 0.0 && term.chars().any(is_cjk) {
                    let chars: Vec<char> = term
                        .chars()
                        .filter(|c| c.is_alphanumeric() || is_cjk(*c))
                        .collect();
                    if chars.len() >= 2 {
                        let hits = chars
                            .iter()
                            .filter(|c| {
                                let ch = **c;
                                api.name_lower.contains(ch) || api.section_lower.contains(ch)
                            })
                            .count();
                        let fraction = hits as f64 / chars.len() as f64;
                        if fraction >= 0.8 {
                            score += 1.5 * fraction;
                        }
                    }
                }
                if score == 0.0 {
                    matched_all = false;
                    break;
                }
                total += score;
            }
            if matched_all {
                scored.push((total, index));
            }
        }

        scored.sort_by(|a, b| {
            b.0.partial_cmp(&a.0)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.1.cmp(&b.1))
        });
        scored.truncate(limit);
        scored.into_iter().map(|(_, index)| &self.apis[index]).collect()
    }

    /// 根据 API 名称、路径或 “METHOD 路径” 查找文档。
    /// 找到唯一结果返回 Ok；未找到返回空 Vec；有歧义返回候选列表。
    pub fn find_doc<'a>(&'a self, key: &str) -> Result<&'a ApiDoc, Vec<&'a ApiDoc>> {
        let key = key.trim();
        if key.is_empty() {
            return Err(Vec::new());
        }
        let mut method_filter: Option<String> = None;
        let mut target = key.to_string();
        if let Some((method, rest)) = key.split_once(char::is_whitespace) {
            let upper = method.to_uppercase();
            if upper == "GET" || upper == "POST" {
                method_filter = Some(upper);
                target = rest.trim().to_string();
            }
        }
        let key_lower = key.to_lowercase();
        let target_lower = target.to_lowercase();
        let target_path = if target.starts_with('/') {
            normalize_path(&target)
        } else {
            target.clone()
        };
        let method_ok = |api: &ApiDoc| match &method_filter {
            Some(method) => &api.summary.method == method,
            None => true,
        };

        let exact: Vec<&ApiDoc> = self
            .apis
            .iter()
            .filter(|api| {
                if !method_ok(api) {
                    return false;
                }
                api.name_lower == key_lower
                    || api.name_lower == target_lower
                    || api.path_lower == target_lower
                    || api.summary.path == target_path
            })
            .collect();
        if exact.len() == 1 {
            return Ok(exact[0]);
        }
        if exact.len() > 1 {
            return Err(exact);
        }

        let fuzzy: Vec<&ApiDoc> = self
            .apis
            .iter()
            .filter(|api| {
                if !method_ok(api) {
                    return false;
                }
                api.name_lower.contains(target_lower.as_str())
                    || api.path_lower.contains(target_lower.as_str())
            })
            .collect();
        if fuzzy.len() == 1 {
            Ok(fuzzy[0])
        } else {
            Err(fuzzy)
        }
    }

    /// 校验请求路径是否为文档中存在的接口，并推断/确认 HTTP 方法。
    pub fn resolve_request(&self, method: Option<&str>, path: &str) -> Result<(String, String), String> {
        let path = normalize_path(path);
        let matched: Vec<&ApiDoc> = self
            .apis
            .iter()
            .filter(|api| path_pattern_matches(&api.summary.path, &path))
            .collect();
        if matched.is_empty() {
            return Err(format!(
                "路径 {path} 不在内置的飞连 API 文档目录中。请先使用 feilian_search_apis 或 feilian_get_api_doc 查询正确的接口路径；路径参数（如 :type）请替换为实际值。"
            ));
        }
        let mut methods: Vec<String> = matched.iter().map(|api| api.summary.method.clone()).collect();
        methods.sort();
        methods.dedup();

        let chosen = match method.map(|value| value.trim().to_uppercase()).filter(|value| !value.is_empty()) {
            Some(method) => {
                if method != "GET" && method != "POST" {
                    return Err(format!(
                        "不支持的 HTTP 方法 {method}：飞连 OpenAPI 仅支持 GET / POST。"
                    ));
                }
                if methods.iter().any(|item| item == &method) {
                    method
                } else {
                    return Err(format!(
                        "路径 {path} 不支持方法 {method}，文档中的方法为: {}。",
                        methods.join(", ")
                    ));
                }
            }
            None => {
                if methods.len() == 1 {
                    methods[0].clone()
                } else {
                    return Err(format!(
                        "路径 {path} 对应多个方法（{}），请通过 method 参数指定。",
                        methods.join(", ")
                    ));
                }
            }
        };
        Ok((chosen, path))
    }
}

fn finish_section(name: &str, category: &str, lines: &[String], apis: &mut Vec<ApiDoc>) {
    let section = lines.join("\n");
    let path = extract_field(&section, "**Path：**");
    let method = extract_field(&section, "**Method：**");
    let (Some(path), Some(method)) = (path, method) else {
        return;
    };
    if path.is_empty() || method.is_empty() {
        return;
    }
    let description = extract_field(&section, "**接口描述：**").unwrap_or_default();
    let summary = ApiSummary {
        name: name.to_string(),
        category: category.to_string(),
        method: method.to_uppercase(),
        path: path.clone(),
        description: description.clone(),
    };
    let doc = ApiDoc {
        summary,
        section_lower: section.to_lowercase(),
        section,
        name_lower: name.to_lowercase(),
        path_lower: path.to_lowercase(),
        category_lower: category.to_lowercase(),
        desc_lower: description.to_lowercase(),
    };
    apis.push(doc);
}

fn extract_field(section: &str, prefix: &str) -> Option<String> {
    section.lines().find_map(|line| {
        let line = line.trim();
        line.strip_prefix(prefix)
            .map(|rest| rest.trim().trim_matches('`').trim().to_string())
    })
}

pub fn normalize_path(path: &str) -> String {
    let mut path = path.trim().to_string();
    if !path.starts_with('/') {
        path.insert(0, '/');
    }
    while path.len() > 1 && path.ends_with('/') {
        path.pop();
    }
    path
}

/// 文档中的路径参数段只允许安全字符，禁止点段、编码斜杠、片段和控制字符。
fn is_safe_path_param(segment: &str) -> bool {
    if segment.is_empty() || segment.len() > 256 || segment == "." || segment == ".." {
        return false;
    }
    segment
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.' | '~'))
}

fn path_pattern_matches(pattern: &str, path: &str) -> bool {
    let pattern_parts: Vec<&str> = pattern.trim_end_matches('/').split('/').collect();
    let path_parts: Vec<&str> = path.trim_end_matches('/').split('/').collect();
    if pattern_parts.len() != path_parts.len() {
        return false;
    }
    pattern_parts
        .iter()
        .zip(path_parts.iter())
        .all(|(pattern_part, path_part)| {
            if let Some(name) = pattern_part.strip_prefix(':') {
                !name.is_empty() && is_safe_path_param(path_part)
            } else {
                pattern_part == path_part
            }
        })
}

// ---------------------------------------------------------------------------
// Feilian OpenAPI client
// ---------------------------------------------------------------------------

struct TokenState {
    token: Option<String>,
    expires_at: Option<Instant>,
}

#[derive(Clone, Debug)]
pub struct HttpOutcome {
    pub status: u16,
    pub ok: bool,
    pub body_text: String,
}

#[derive(Clone)]
pub struct FeilianClient {
    http: reqwest::Client,
    config: Config,
    token: Arc<Mutex<TokenState>>,
}

impl FeilianClient {
    pub fn new(config: Config) -> Self {
        let http = reqwest::Client::builder()
            .user_agent(format!("feilian-mcp/{}", version()))
            .timeout(Duration::from_secs(config.timeout_secs))
            .connect_timeout(Duration::from_secs(10))
            .build()
            .expect("构建 HTTP 客户端失败");
        Self {
            http,
            config,
            token: Arc::new(Mutex::new(TokenState {
                token: None,
                expires_at: None,
            })),
        }
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    fn require_base_url(&self) -> Result<String, String> {
        let Some(raw_url) = &self.config.base_url else {
            return Err(
                "未配置 FEILIAN_BASE_URL。请把它设为飞连服务端地址，例如 https://feilian.example.com"
                    .to_string(),
            );
        };
        let url = raw_url.trim_end_matches('/');
        let parsed = reqwest::Url::parse(url)
            .map_err(|error| format!("FEILIAN_BASE_URL 不是合法的 URL（{url}）: {error}"))?;
        if parsed.query().is_some() || parsed.fragment().is_some() {
            return Err("FEILIAN_BASE_URL 不能包含查询字符串或 URL 片段".to_string());
        }
        match parsed.scheme() {
            "https" => Ok(url.to_string()),
            "http" => {
                let host = parsed.host_str().unwrap_or_default();
                let loopback = host.eq_ignore_ascii_case("localhost")
                    || host
                        .parse::<std::net::IpAddr>()
                        .map(|ip| ip.is_loopback())
                        .unwrap_or(false);
                if loopback || self.config.allow_insecure_http {
                    Ok(url.to_string())
                } else {
                    Err(
                        "FEILIAN_BASE_URL 必须使用 https:// 以避免 access_token 和业务数据明文传输；仅在本地测试时可使用 localhost/127.0.0.1，或显式设置 FEILIAN_ALLOW_INSECURE_HTTP=1"
                            .to_string(),
                    )
                }
            }
            other => Err(format!(
                "FEILIAN_BASE_URL 仅支持 http:// 或 https://，当前协议为: {other}"
            )),
        }
    }

    fn has_key_credentials(&self) -> bool {
        self.config.access_key_id.is_some() && self.config.access_key_secret.is_some()
    }

    async fn access_token(&self, force_refresh: bool) -> Result<String, String> {
        if let Some(token) = &self.config.static_token {
            return Ok(token.clone());
        }

        let mut guard = self.token.lock().await;
        if !force_refresh {
            if let Some(token) = &guard.token {
                let valid = match guard.expires_at {
                    Some(expires_at) => Instant::now() + Duration::from_secs(30) < expires_at,
                    None => true,
                };
                if valid {
                    return Ok(token.clone());
                }
            }
        }

        let key_id = self.config.access_key_id.as_deref().ok_or_else(missing_credentials_message)?;
        let key_secret = self
            .config
            .access_key_secret
            .as_deref()
            .ok_or_else(missing_credentials_message)?;
        let base_url = self.require_base_url()?;
        let url = format!("{base_url}{TOKEN_PATH}");

        let response = self
            .http
            .post(&url)
            .header("Accept", "application/json")
            .json(&json!({
                "access_key_id": key_id,
                "access_key_secret": key_secret,
            }))
            .send()
            .await
            .map_err(|error| format!("请求获取 access_token 失败（{url}）: {error}"))?;
        let status = response.status();
        let text = response
            .text()
            .await
            .map_err(|error| format!("读取 access_token 响应失败: {error}"))?;
        let value: Value = serde_json::from_str(&text).map_err(|_| {
            format!(
                "获取 access_token 返回非 JSON（HTTP {status}）: {}",
                truncate_chars(text.trim(), 300)
            )
        })?;
        let code = value.get("code").and_then(Value::as_i64).unwrap_or(-1);
        if code != 0 || !status.is_success() {
            let message = value
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let detail = if message.is_empty() {
                String::new()
            } else {
                format!(": {message}")
            };
            return Err(format!(
                "获取 access_token 失败（HTTP {status}, code={code}）{detail}"
            ));
        }
        let token = value
            .pointer("/data/access_token")
            .and_then(Value::as_str)
            .filter(|token| !token.is_empty())
            .ok_or_else(|| "获取 access_token 失败：响应 data.access_token 为空".to_string())?
            .to_string();
        let expires_in = value
            .pointer("/data/expires_in")
            .and_then(Value::as_u64)
            .unwrap_or(7200)
            .max(60);
        // 提前刷新，留出 5 分钟余量（最短 30 秒）
        let refresh_after = expires_in.saturating_sub(300).max(30);
        guard.token = Some(token.clone());
        guard.expires_at = Some(Instant::now() + Duration::from_secs(refresh_after));
        Ok(token)
    }

    pub async fn auth_status(&self) -> Value {
        let guard = self.token.lock().await;
        let token_mode = if self.config.static_token.is_some() {
            "static_env_token"
        } else if self.has_key_credentials() {
            "access_key"
        } else {
            "none"
        };
        let expires_in = guard
            .expires_at
            .map(|expires_at| expires_at.saturating_duration_since(Instant::now()).as_secs());
        json!({
            "base_url": self.config.base_url,
            "base_url_configured": self.config.base_url.is_some(),
            "token_mode": token_mode,
            "credentials_configured": token_mode != "none",
            "token_cached": guard.token.is_some(),
            "token_expires_in_seconds": expires_in,
            "read_only": self.config.read_only,
            "timeout_secs": self.config.timeout_secs,
        })
    }

    pub async fn request(
        &self,
        method: &str,
        path: &str,
        query: &[(String, String)],
        body: Option<&Value>,
        force_refresh_token: bool,
    ) -> Result<HttpOutcome, String> {
        let base_url = self.require_base_url()?;
        let base = reqwest::Url::parse(&format!("{base_url}/"))
            .map_err(|error| format!("FEILIAN_BASE_URL 不是合法的 URL: {error}"))?;
        let url = reqwest::Url::parse(&format!("{base_url}{path}"))
            .map_err(|error| format!("构造请求 URL 失败（{path}）: {error}"))?;
        if url.origin() != base.origin() || url.fragment().is_some() {
            return Err(format!(
                "拒绝请求：目标 URL 与 FEILIAN_BASE_URL 不同源或包含片段（{path}）"
            ));
        }
        let mut need_refresh = force_refresh_token;
        let mut retried = false;

        loop {
            let token = self.access_token(need_refresh).await?;

            let mut request = match method {
                "GET" => self.http.get(url.clone()),
                "POST" => self.http.post(url.clone()),
                other => return Err(format!("不支持的 HTTP 方法: {other}")),
            };
            if !query.is_empty() {
                request = request.query(query);
            }
            if method == "POST" {
                if let Some(body) = body {
                    request = request.json(body);
                }
            }
            request = request
                .header("Authorization", &token)
                .header("Accept", "application/json");

            let response = request.send().await.map_err(|error| {
                if error.is_timeout() {
                    format!("调用飞连接口超时（{} 秒）: {error}", self.config.timeout_secs)
                } else {
                    format!("调用飞连接口失败: {error}")
                }
            })?;
            let status = response.status();
            let text = response
                .text()
                .await
                .map_err(|error| format!("读取飞连接口响应失败: {error}"))?;

            // access_token 失效时自动刷新并重试一次
            if matches!(status.as_u16(), 401 | 403)
                && !retried
                && self.config.static_token.is_none()
                && self.has_key_credentials()
            {
                retried = true;
                need_refresh = true;
                continue;
            }

            return Ok(HttpOutcome {
                status: status.as_u16(),
                ok: status.is_success(),
                body_text: text,
            });
        }
    }
}

fn missing_credentials_message() -> String {
    "未配置飞连凭证：请设置 FEILIAN_ACCESS_KEY_ID 与 FEILIAN_ACCESS_KEY_SECRET（或直接设置 FEILIAN_ACCESS_TOKEN）"
        .to_string()
}

/// 把 query 对象转换为 URL 查询参数对；数组按逗号连接，null 跳过。
pub fn query_pairs(query: &Map<String, Value>) -> Vec<(String, String)> {
    let mut pairs = Vec::new();
    for (key, value) in query {
        if let Some(text) = value_to_query_string(value) {
            pairs.push((key.clone(), text));
        }
    }
    pairs
}

fn value_to_query_string(value: &Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::String(text) => Some(text.clone()),
        Value::Bool(flag) => Some(flag.to_string()),
        Value::Number(number) => Some(number.to_string()),
        Value::Array(items) => {
            let parts: Vec<String> = items.iter().filter_map(value_to_query_string).collect();
            if parts.is_empty() {
                None
            } else {
                Some(parts.join(","))
            }
        }
        Value::Object(_) => Some(value.to_string()),
    }
}

// ---------------------------------------------------------------------------
// Shared application state
// ---------------------------------------------------------------------------

pub struct App {
    pub config: Config,
    pub catalog: Catalog,
    pub client: FeilianClient,
}

impl App {
    pub fn new(config: Config) -> Self {
        let catalog = Catalog::from_embedded();
        let client = FeilianClient::new(config.clone());
        Self {
            config,
            catalog,
            client,
        }
    }

    pub fn with_catalog(config: Config, catalog: Catalog) -> Self {
        let client = FeilianClient::new(config.clone());
        Self {
            config,
            catalog,
            client,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_catalog_is_parsed() {
        let catalog = Catalog::from_embedded();
        assert!(catalog.len() >= 360, "api count = {}", catalog.len());
        assert!(catalog.apis().iter().any(|api| api.summary.path == TOKEN_PATH));
        assert!(catalog
            .apis()
            .iter()
            .any(|api| api.summary.name == "部门 - 获取部门列表"));
        // 2026-11 文档新增的分类与接口
        assert!(catalog.apis().iter().any(|api| {
            api.summary.name == "代理访问 - 获取代理应用列表"
                && api.summary.category == "开放平台-代理访问管理"
        }));
        assert!(catalog
            .apis()
            .iter()
            .any(|api| api.summary.path == "/api/open/v1/swg/devices/bypass/token"));
        assert!(catalog
            .apis()
            .iter()
            .any(|api| api.summary.category == "开放平台-数据安全"));
    }

    #[test]
    fn search_matches_chinese_and_english() {
        let catalog = Catalog::from_embedded();
        let results = catalog.search("部门列表", None, 5);
        assert!(!results.is_empty());
        assert!(results
            .iter()
            .any(|api| api.summary.name.contains("部门") && api.summary.name.contains("列表")));

        let token = catalog.search("access_token", None, 5);
        assert!(token.iter().any(|api| api.summary.path == TOKEN_PATH));

        let vpn = catalog.search("VPN 访问日志", Some("开放平台-VPN"), 5);
        assert!(!vpn.is_empty());
        assert!(vpn.iter().all(|api| api.summary.category.contains("VPN")));

        let swg = catalog.search("临时放行令牌", Some("开放平台-安全 Web 网关"), 5);
        assert!(!swg.is_empty());
        assert!(swg
            .iter()
            .any(|api| api.summary.path == "/api/open/v1/swg/devices/bypass/token"));

        let none = catalog.search("zzzz-not-exist-qqq", None, 5);
        assert!(none.is_empty());
    }

    #[test]
    fn doc_lookup_by_name_path_and_ambiguity() {
        let catalog = Catalog::from_embedded();
        let by_name = catalog.find_doc("部门 - 获取部门列表").unwrap();
        assert_eq!(by_name.summary.method, "GET");
        assert_eq!(by_name.summary.path, "/api/open/v1/department/list");
        assert!(by_name.section.contains("#### 返回数据"));

        let by_path = catalog.find_doc("/api/open/v1/department/list").unwrap();
        assert_eq!(by_path.summary.name, "部门 - 获取部门列表");

        let by_method_path = catalog.find_doc("GET /api/open/v1/department/list").unwrap();
        assert_eq!(by_method_path.summary.path, "/api/open/v1/department/list");

        let ztna = catalog.find_doc("/api/open/v1/ztna/application/list").unwrap();
        assert_eq!(ztna.summary.category, "开放平台-代理访问管理");

        assert!(catalog.find_doc("").is_err());
    }

    #[test]
    fn resolve_request_checks_documented_paths_and_methods() {
        let catalog = Catalog::from_embedded();
        let (method, path) = catalog
            .resolve_request(None, "/api/open/v1/department/list/")
            .unwrap();
        assert_eq!(method, "GET");
        assert_eq!(path, "/api/open/v1/department/list");

        let (method, _) = catalog
            .resolve_request(Some("post"), "/api/open/v1/department/create")
            .unwrap();
        assert_eq!(method, "POST");

        let err = catalog
            .resolve_request(Some("GET"), "/api/open/v1/department/create")
            .unwrap_err();
        assert!(err.contains("不支持方法 GET"));

        let err = catalog
            .resolve_request(None, "/api/open/v1/not-exists")
            .unwrap_err();
        assert!(err.contains("不在内置"));

        // 带路径参数的接口
        let (method, path) = catalog
            .resolve_request(None, "/api/open/v1/security/edlp/events/evidence/file")
            .unwrap();
        assert!(!method.is_empty());
        assert_eq!(path, "/api/open/v1/security/edlp/events/evidence/file");

        let (method, _) = catalog
            .resolve_request(Some("POST"), "/api/open/v1/resource/url/category/custom/domains/add")
            .unwrap();
        assert_eq!(method, "POST");

        let err = catalog
            .resolve_request(Some("PUT"), "/api/open/v1/department/list")
            .unwrap_err();
        assert!(err.contains("仅支持 GET / POST"));
    }

    #[test]
    fn query_pairs_serialization() {
        let value = json!({
            "limit": 20,
            "offset": 0,
            "name": "张三",
            "flag": true,
            "tags": ["a", "b"],
            "empty": null
        });
        let map = value.as_object().unwrap();
        let pairs = query_pairs(map);
        assert!(pairs.iter().any(|(k, v)| k == "limit" && v == "20"));
        assert!(pairs.iter().any(|(k, v)| k == "name" && v == "张三"));
        assert!(pairs.iter().any(|(k, v)| k == "flag" && v == "true"));
        assert!(pairs.iter().any(|(k, v)| k == "tags" && v == "a,b"));
        assert!(!pairs.iter().any(|(k, _)| k == "empty"));
    }

    #[test]
    fn path_parameters_reject_unsafe_segments() {
        let catalog = Catalog::from_embedded();
        for bad in [
            "/api/open/v1/security/edlp/events/evidence/file#x",
            "/api/open/v1/security/edlp/events/evidence/..",
            "/api/open/v1/security/edlp/events/evidence/.",
            "/api/open/v1/security/edlp/events/evidence/..%2Ftoken",
            "/api/open/v1/security/edlp/events/evidence/a\\b",
            "/api/open/v1/security/edlp/events/evidence/file?x=1",
        ] {
            assert!(
                catalog.resolve_request(None, bad).is_err(),
                "unsafe path should be rejected: {bad}"
            );
        }
        assert!(catalog
            .resolve_request(None, "/api/open/v1/security/edlp/events/evidence/screenshot")
            .is_ok());
    }

    fn test_config(base_url: Option<&str>) -> Config {
        Config {
            base_url: base_url.map(str::to_string),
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

    #[test]
    fn base_url_requires_https_for_remote_hosts() {
        let remote_http = FeilianClient::new(test_config(Some("http://feilian.example.com")));
        let err = remote_http.require_base_url().unwrap_err();
        assert!(err.contains("https://"), "{err}");

        let remote_https = FeilianClient::new(test_config(Some("https://feilian.example.com/")));
        assert_eq!(
            remote_https.require_base_url().unwrap(),
            "https://feilian.example.com"
        );

        let local_http = FeilianClient::new(test_config(Some("http://127.0.0.1:8080")));
        assert!(local_http.require_base_url().is_ok());

        let mut insecure = test_config(Some("http://feilian.example.com"));
        insecure.allow_insecure_http = true;
        assert!(FeilianClient::new(insecure).require_base_url().is_ok());

        let with_query = FeilianClient::new(test_config(Some("https://feilian.example.com/?x=1")));
        assert!(with_query.require_base_url().is_err());
    }
}
