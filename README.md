# feilian-mcp

用 Rust 编写的飞连 OpenAPI MCP 服务器，让 AI 客户端可以搜索飞连接口文档、读取参数说明，并直接调用飞连 OpenAPI。

- **内置 API 目录**：内嵌 368 个飞连 OpenAPI 接口（21 个分类，来自 2026-11 修订版文档 `assets/feilian_openapi.md`）
  - 2026-11 更新新增/扩充了：代理访问管理（`/api/open/v1/ztna/...`）、数据安全（DLP，`/api/open/v1/dlp/...`）、安全 Web 网关（SWG，`/api/open/v1/swg/...`）、MDM 管控（应用分发、文件管理、固件锁、远程脚本/命令等）、资源管理（自定义应用/网站分类、标签库、网络区域）以及用户增量更新、VPN V2 资源接口等
- **传输方式**：本地 `stdio`，以及无状态 **Streamable HTTP**（`POST /mcp`，适合容器和远程 Agent）
- **自动鉴权**：使用 `FEILIAN_ACCESS_KEY_ID` / `FEILIAN_ACCESS_KEY_SECRET` 调用 `/api/open/v1/token` 获取 `access_token`，自动缓存、过期前刷新、401/403 自动重试一次
- **安全默认值**：
  - HTTP 监听非回环地址时必须设置至少 32 个字符的 `MCP_HTTP_TOKEN`（否则启动失败）
  - 校验 `Origin` / `Host` / `Content-Type: application/json`，防止浏览器跨站请求和 DNS rebinding
  - `FEILIAN_READ_ONLY=true` 默认只读，仅允许 GET；需要 POST 写操作时显式设为 `false`
  - `FEILIAN_BASE_URL` 对非回环地址强制要求 `https://`
  - `feilian_request` 只允许调用内置文档中的 `/api/open/...` 路径，并校验 HTTP 方法和路径参数，不支持任意 URL 代理
- **可复现构建**：提交 `Cargo.lock` 并使用 `--locked`；GitHub Actions 固定为 commit SHA；基础镜像固定为 digest
- **发布方式**：不在本地编译，由 GitHub Actions 测试、构建并发布 Linux AMD64 静态二进制与 GHCR 容器镜像

仓库：<https://github.com/Songxwn/feilian-mcp>

## 工具

| 工具 | 作用 |
| --- | --- |
| `feilian_search_apis` | 按关键词搜索接口目录，匹配 API 名称、路径、分类、描述和参数名；支持中文按字匹配和 `category` 过滤 |
| `feilian_get_api_doc` | 按 API 名称、路径或 `METHOD 路径` 读取完整 Markdown 文档（请求参数、返回数据、请求/返回示例） |
| `feilian_request` | 调用文档中的飞连接口；自动获取/刷新 token 并附带 `Authorization` 请求头，格式化返回 JSON。默认只读，仅允许 GET |
| `feilian_auth_status` | 查看服务端地址、凭证类型、token 缓存状态、是否只读（不返回密钥明文） |

推荐调用流程：

1. `feilian_search_apis` 找到目标接口
2. `feilian_get_api_doc` 阅读参数、返回值和示例
3. `feilian_request` 构造 `path`、`query`、`body` 发起请求

### feilian_search_apis 参数

| 参数 | 类型 | 说明 |
| --- | --- | --- |
| `query` | string | 关键词，可为空；为空时配合 `category` 列出该分类下的接口 |
| `category` | string | 可选，分类过滤，如 `开放平台-部门与成员`、`开放平台-VPN`、`开放平台-Wi-Fi` |
| `limit` | integer | 可选，1–30，默认 8 |

### feilian_get_api_doc 参数

| 参数 | 类型 | 说明 |
| --- | --- | --- |
| `api` | string | API 名称（`部门 - 获取部门列表`）、路径（`/api/open/v1/department/list`）或 `GET /api/open/v1/department/list` |

### feilian_request 参数

| 参数 | 类型 | 说明 |
| --- | --- | --- |
| `path` | string | 必填，文档中的接口路径（以 `/` 开头，不带 `?` 查询字符串或 `#` 片段，不传完整 URL）。路径参数如 `:type` 只允许字母、数字、`-`、`_`、`.`、`~`，且不能为 `.` 或 `..` |
| `method` | string | 可选，`GET` 或 `POST`；不填时根据文档自动推断。默认只读模式下 POST 会被拒绝 |
| `query` | object | 可选，URL 查询参数，如 `{"limit": 20, "offset": 0}` |
| `body` | any | 可选，POST 请求体（通常为 JSON 对象） |
| `force_refresh_token` | boolean | 可选，强制重新获取 `access_token` 后重试 |

示例：调用“部门 - 获取部门列表”：

```json
{
  "path": "/api/open/v1/department/list",
  "method": "GET",
  "query": { "id": "od_xxx" }
}
```

> 飞连 OpenAPI 的业务错误通常以 HTTP 200 + 非 0 `code` 返回，请检查响应里的 `code` 和 `message`。

> 写操作默认关闭。需要调用 POST 接口时，请显式设置 `FEILIAN_READ_ONLY=false`，并为 MCP 单独申请最小权限的飞连 AccessKey；开启写操作后建议在 MCP 客户端为 `feilian_request` 保留人工确认。

## 环境变量

| 变量 | 必填 | 说明 |
| --- | --- | --- |
| `FEILIAN_BASE_URL` | 调用 API 时必填 | 飞连服务端地址，如 `https://feilian.example.com`。非回环地址必须使用 `https://`；本地 `localhost`/`127.0.0.1` 可用 `http://` |
| `FEILIAN_ACCESS_KEY_ID` | 是* | 管理后台申请的 AccessKey ID（别名 `FEILIAN_APP_KEY`） |
| `FEILIAN_ACCESS_KEY_SECRET` | 是* | 管理后台申请的 AccessKey Secret（别名 `FEILIAN_APP_SECRET`） |
| `FEILIAN_ACCESS_TOKEN` | 否 | 直接指定 `access_token`；设置后不再调用 token 接口获取或刷新 |
| `FEILIAN_READ_ONLY` | 否 | 默认 `true`（只读，仅允许 GET）；设为 `false` 才允许 POST 写操作 |
| `FEILIAN_ALLOW_INSECURE_HTTP` | 否 | 设为 `1` 允许对非回环地址使用明文 `http://` 的飞连地址（仅建议本地测试） |
| `FEILIAN_TIMEOUT_SEC` | 否 | 调用飞连接口的超时秒数，默认 30，范围 1–300 |
| `MCP_LISTEN` | 否 | 设置后启动 Streamable HTTP 并监听该地址，如 `0.0.0.0:8080`、`:8080`；未设置时使用 stdio |
| `MCP_HTTP_TOKEN` | HTTP 非回环必填 | HTTP `/mcp` 鉴权 Bearer Token，至少 32 个字符（别名 `MCP_AUTH_TOKEN`）。监听非回环地址时若未设置或过短会直接启动失败；仅回环监听可不设置 |
| `MCP_ALLOWED_ORIGINS` | 否 | 允许的浏览器 `Origin` 精确值，逗号分隔，如 `https://mcp.example.com`。为空时拒绝任何携带 `Origin` 头的请求；非浏览器 MCP 客户端不要发送 `Origin` |
| `MCP_ALLOWED_HOSTS` | 否 | 允许的 `Host` 主机名，逗号分隔（不含端口），如 `mcp.example.com,192.168.1.10`。未设置时：无 token 的本地模式只允许 `localhost`/`127.0.0.1`/`[::1]`；配置了 token 时允许任意 Host（仍受 token 和 Origin 校验保护） |

\* 未设置 `FEILIAN_ACCESS_TOKEN` 时需要 AccessKey；只使用搜索/文档工具不配置凭证也可以启动。

## 获取与使用

### 1. Linux AMD64 二进制（GitHub Release）

从 [Releases](https://github.com/Songxwn/feilian-mcp/releases) 下载 `feilian-mcp_vX.Y.Z_linux_amd64.tar.gz`（musl 静态编译，无需系统依赖）：

```bash
# 以 v0.3.0 为例，其他版本替换版本号即可
curl -fLO https://github.com/Songxwn/feilian-mcp/releases/download/v0.3.0/feilian-mcp_v0.3.0_linux_amd64.tar.gz
tar -xzf feilian-mcp_v0.3.0_linux_amd64.tar.gz
sudo install -m 0755 feilian-mcp_v0.3.0_linux_amd64/feilian-mcp /usr/local/bin/feilian-mcp
feilian-mcp --version
```

`SHA256SUMS.txt` 随 Release 一起发布，可用于校验。

#### stdio 模式（本地客户端）

在 Cursor / Claude Desktop 等 MCP 客户端中配置：

```json
{
  "mcpServers": {
    "feilian": {
      "command": "/usr/local/bin/feilian-mcp",
      "env": {
        "FEILIAN_BASE_URL": "https://feilian.example.com",
        "FEILIAN_ACCESS_KEY_ID": "your-access-key-id",
        "FEILIAN_ACCESS_KEY_SECRET": "your-access-key-secret"
      }
    }
  }
}
```

stdio 模式下标准输出只用于 MCP 协议，日志写到标准错误。默认只读；需要写操作时在 `env` 中增加 `"FEILIAN_READ_ONLY": "false"`。

#### Streamable HTTP 模式

```bash
export FEILIAN_BASE_URL="https://feilian.example.com"
export FEILIAN_ACCESS_KEY_ID="your-access-key-id"
export FEILIAN_ACCESS_KEY_SECRET="your-access-key-secret"
export MCP_HTTP_TOKEN="$(openssl rand -hex 24)"   # 至少 32 个字符

feilian-mcp --listen 0.0.0.0:8080
# 或 MCP_LISTEN=0.0.0.0:8080 feilian-mcp
```

仅本机回环使用时可省略 token（仍会强制校验 Host/Origin/Content-Type）：

```bash
feilian-mcp --listen 127.0.0.1:8080
```

- MCP 端点：`POST http://<主机>:8080/mcp`
- 健康检查：`GET http://<主机>:8080/healthz`
- 请求必须带 `Authorization: Bearer <MCP_HTTP_TOKEN>`（或 `X-API-Key: <token>`）以及 `Content-Type: application/json`
- 非浏览器 MCP 客户端不要发送 `Origin`；浏览器客户端必须把其 Origin 加入 `MCP_ALLOWED_ORIGINS`
- HTTP 为明文协议，远程访问应放在 HTTPS 反向代理之后，或只监听回环地址

请求示例：

```bash
curl -sS http://127.0.0.1:8080/mcp \
  -H "Authorization: Bearer ${MCP_HTTP_TOKEN}" \
  -H "Content-Type: application/json" \
  -d '{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}'
```

### 2. 容器（GHCR）

镜像地址：`ghcr.io/songxwn/feilian-mcp:latest`（`linux/amd64`）。

容器默认以 HTTP 模式监听 `0.0.0.0:8080`，**必须提供 `MCP_HTTP_TOKEN`**，否则容器启动后立即退出（fail-closed）。

```bash
export MCP_HTTP_TOKEN="$(openssl rand -hex 24)"

docker run -d --name feilian-mcp \
  -p 8851:8080 \
  -e MCP_LISTEN=0.0.0.0:8080 \
  -e MCP_HTTP_TOKEN="${MCP_HTTP_TOKEN}" \
  -e FEILIAN_BASE_URL="https://feilian.example.com" \
  -e FEILIAN_ACCESS_KEY_ID="your-access-key-id" \
  -e FEILIAN_ACCESS_KEY_SECRET="your-access-key-secret" \
  --restart unless-stopped \
  ghcr.io/songxwn/feilian-mcp:latest
```

或使用 `docker-compose.yml`（会读取同目录 `.env`，可参考 `.env.example`）：

```bash
cp .env.example .env
# 编辑 .env：至少设置 MCP_HTTP_TOKEN、FEILIAN_BASE_URL、FEILIAN_ACCESS_KEY_ID、FEILIAN_ACCESS_KEY_SECRET
docker compose up -d
curl -fsS http://127.0.0.1:8851/healthz
```

远程 MCP 客户端填写 `http://<主机>:8851/mcp`，并附带 `Authorization: Bearer <MCP_HTTP_TOKEN>` 请求头；客户端必须支持自定义 Header，且请求使用 `Content-Type: application/json`。HTTP 传输为无状态模式，不签发会话 ID，容器重启不会出现会话过期问题。

- 默认只读：`FEILIAN_READ_ONLY` 未设置时为 `true`，POST 写接口会被拒绝；需要写操作时在 `.env` 中设置 `FEILIAN_READ_ONLY=false`
- 浏览器型 MCP 客户端：设置 `MCP_ALLOWED_ORIGINS`，例如 `MCP_ALLOWED_ORIGINS=https://your-client.example.com`
- 建议配置 `MCP_ALLOWED_HOSTS` 并放在 HTTPS 反向代理后
- 如需在容器中使用 stdio：`docker run -i --rm -e MCP_LISTEN= -e FEILIAN_BASE_URL=... -e FEILIAN_ACCESS_KEY_ID=... -e FEILIAN_ACCESS_KEY_SECRET=... ghcr.io/songxwn/feilian-mcp:latest --stdio`

## 开发、CI 与发布

本项目不在本地编译，所有编译、测试和发布都由 GitHub Actions 在 Ubuntu 上完成。`Cargo.lock` 已提交，CI 和容器构建使用 `cargo --locked`。

- `.github/workflows/ci.yml`：推送到 `main` 或 PR 时运行 `cargo test --all --locked` 和 release 构建
- `.github/workflows/release.yml`：推送 `v*` 标签后，在 `ubuntu-24.04` 上交叉编译 `x86_64-unknown-linux-musl` 静态二进制，生成 `feilian-mcp_vX.Y.Z_linux_amd64.tar.gz` 与 `SHA256SUMS.txt`，并创建 GitHub Release
- `.github/workflows/image.yml`：推送 `main` 或 `v*` 标签后构建并推送 `linux/amd64` 镜像到 GHCR，执行容器安全冒烟测试（无 token 拒绝启动、401/200/403/415 校验）并尝试将包设为公开

所有 GitHub Actions 固定为 commit SHA，`Dockerfile` 基础镜像固定为 digest。

发布新版本只需在 GitHub 上创建一个 `v*` 标签（版本号与 `Cargo.toml` 保持一致）：

```bash
git tag v0.3.0
git push origin v0.3.0
```

随后 Actions 会自动产出 Release 附件和 GHCR 镜像。

### 本地目录结构

```text
├── assets/feilian_openapi.md     # 内嵌的飞连 OpenAPI 文档（由原 PDF 转换）
├── src/main.rs                   # CLI 入口（--listen / --stdio / --version）
├── src/mcp.rs                    # MCP JSON-RPC、工具定义、stdio 与 HTTP 传输、安全校验
├── src/feilian.rs                # 文档目录解析/搜索、飞连客户端、token 缓存
├── Cargo.toml / Cargo.lock       # 依赖与锁定版本
├── Dockerfile                    # 多阶段构建 musl 静态二进制 + 精简运行镜像
├── docker-compose.yml
├── .env.example
└── .github/workflows/            # CI / Release / Container Image
```

### 重新生成内置文档

`assets/feilian_openapi.md` 是由《飞连_Open API说明文档》PDF 转换得到的 Markdown（当前对应 2026-11 修订版：1,215 页、368 个 API 接口、21 个分类）。更新文档后替换该文件并更新 `src/feilian.rs` 中接口数量相关断言即可，服务启动时会自动重新解析接口目录。
