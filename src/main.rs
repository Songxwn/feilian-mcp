mod feilian;
mod mcp;

use std::sync::Arc;

use feilian::{version, App, Config};

struct Cli {
    listen: Option<String>,
}

fn print_help() {
    println!(
        r#"feilian-mcp {version}
飞连 OpenAPI MCP 服务器（stdio / Streamable HTTP）

用法:
  feilian-mcp [选项]

选项:
  --listen <地址>   启动 Streamable HTTP 模式并监听该地址，例如 0.0.0.0:8080 或 :8080
  --stdio           强制使用 stdio 模式（默认；即使设置了 MCP_LISTEN）
  --version, -V     打印版本号
  --help, -h        打印本帮助

环境变量:
  MCP_LISTEN                  HTTP 监听地址；未设置时使用 stdio。与 --listen 等价
  MCP_HTTP_TOKEN              HTTP /mcp 鉴权 Bearer Token（至少 32 个字符）；监听非回环地址时必填
  MCP_ALLOWED_ORIGINS         可选，允许的浏览器 Origin（逗号分隔）；为空时拒绝任何携带 Origin 的请求
  MCP_ALLOWED_HOSTS           可选，允许的 Host 主机名（逗号分隔）；无 token 的本地模式默认只允许 localhost/127.0.0.1/[::1]
  FEILIAN_BASE_URL            飞连服务端地址（必填才能调用 API），非回环地址必须使用 https://，例如 https://feilian.example.com
  FEILIAN_ACCESS_KEY_ID       管理后台申请的 AccessKey ID
  FEILIAN_ACCESS_KEY_SECRET   管理后台申请的 AccessKey Secret
  FEILIAN_ACCESS_TOKEN        可选，直接指定 access_token（设置后不再自动刷新）
  FEILIAN_READ_ONLY           可选，默认 true（只读，仅允许 GET）；设为 false 才允许 POST 写操作
  FEILIAN_ALLOW_INSECURE_HTTP 可选，设为 1 允许对非回环地址使用明文 http://（仅建议本地测试）
  FEILIAN_TIMEOUT_SEC         调用飞连接口的超时秒数，默认 30，范围 1-300

示例:
  # stdio（供本地 MCP 客户端启动）
  feilian-mcp

  # Streamable HTTP（容器默认）；非回环监听必须设置足够长的 MCP_HTTP_TOKEN
  MCP_LISTEN=0.0.0.0:8080 MCP_HTTP_TOKEN="$(openssl rand -hex 24)" feilian-mcp

  # 仅本机回环使用 HTTP，可不设置 token（仍会校验 Origin/Host/Content-Type）
  feilian-mcp --listen 127.0.0.1:8080
"#,
        version = version()
    );
}

fn parse_cli() -> Cli {
    let mut listen = std::env::var("MCP_LISTEN")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--version" | "-V" => {
                println!("feilian-mcp {}", version());
                std::process::exit(0);
            }
            "--help" | "-h" => {
                print_help();
                std::process::exit(0);
            }
            "--listen" => match args.next() {
                Some(value) if !value.trim().is_empty() => listen = Some(value),
                _ => {
                    eprintln!("错误: --listen 需要一个监听地址，例如 0.0.0.0:8080");
                    std::process::exit(2);
                }
            },
            "--stdio" => listen = None,
            other => {
                if let Some(value) = other.strip_prefix("--listen=") {
                    if value.trim().is_empty() {
                        eprintln!("错误: --listen= 后面需要监听地址，例如 --listen=0.0.0.0:8080");
                        std::process::exit(2);
                    }
                    listen = Some(value.to_string());
                } else {
                    eprintln!("未知参数: {other}（使用 --help 查看帮助）");
                    std::process::exit(2);
                }
            }
        }
    }

    Cli { listen }
}

#[tokio::main]
async fn main() {
    let cli = parse_cli();
    let config = Config::from_env();
    let app = Arc::new(App::new(config));

    eprintln!(
        "[feilian-mcp] v{} 已加载 {} 个飞连 OpenAPI 接口（内置文档 {} 字节）",
        version(),
        app.catalog.len(),
        app.catalog.doc_bytes()
    );

    let result = match cli.listen {
        Some(addr) => mcp::run_http(app, &addr).await,
        None => {
            eprintln!("[feilian-mcp] 使用 stdio 传输（stdout 仅输出 MCP JSON-RPC）");
            mcp::run_stdio(app).await
        }
    };

    if let Err(error) = result {
        eprintln!("[feilian-mcp] 错误: {error}");
        std::process::exit(1);
    }
}
