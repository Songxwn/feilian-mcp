# feilian-mcp

用 Rust 编写的飞连 OpenAPI MCP 服务器，让 AI 客户端可以搜索飞连接口文档、读取参数说明，并直接调用飞连 OpenAPI。

- **内置 API 目录**：内嵌 240 个飞连 OpenAPI 接口（18 个分类，来自 `assets/feilian_openapi.md`）
- **传输方式**：本地 `stdio`，以及无状态 **Streamable HTTP**（`POST /mcp`，适合容器和远程 Agent）
- **自动鉴权**：使用 `FEILIAN_ACCESS_KEY_ID` / `FEILIAN_ACCESS_KEY_SECRET` 调用 `/api/open/v1/token` 获取 `access_token`，自动缓存、过期前刷新、401/403 自动重试一次
- **安全限制**：`feilian_request` 只允许调用内置文档中的 `/api/open/...` 路径，并校验 HTTP 方法，不支持任意 URL 代理
- **发布方式**：不在本地编译，由 GitHub Actions 测试、构建并发布 Linux AMD64 静态二进制与 GHCR 容器镜像

仓库：<https://github.com/Songxwn/feilian-mcp>

## 工具

| 工具 | 作用 |
| --- | --- |
| `feilian_search_apis` | 按关键词搜索接口目录，匹配 API 名称、路径、分类、描述和参数名；支持中文按字匹配和 `category` 过滤 |
| `feilian_get_api_doc` | 按 API 名称、路径或 `METHOD 路径` 读取完整 Markdown 文档（请求参数、返回数据、请求/返回示例） |
| `feilian_request` | 调用文档中的飞连接口；自动获取/刷新 token 并附带 `Authorization` 请求头，格式化返回 JSON |
| `feilian_auth_status` | 查看服务端地址、凭证类型、token 是否已缓存及剩余有效秒数（不返回密钥明文） |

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
| `path` | string | 必填，文档中的接口路径（以 `/` 开头，不带查询字符串，不传完整 URL）。路径参数如 `:type` 请替换为实际值并做 URL 编码 |
| `method` | string | 可选，`GET` 或 `POST`；不填时根据文档自动推断 |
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

## 环境变量

| 变量 | 必填 | 说明 |
| --- | --- | --- |
| `FEILIAN_BASE_URL` | 调用 API 时必填 | 飞连服务端地址，如 `https://feilian.example.com`（星号占位符 `{endpoint}` 对应的真实地址） |
| `FEILIAN_ACCESS_KEY_ID` | 是* | 管理后台申请的 AccessKey ID（别名 `FEILIAN_APP_KEY`） |
| `FEILIAN_ACCESS_KEY_SECRET` | 是* | 管理后台申请的 AccessKey Secret（别名 `FEILIAN_APP_SECRET`） |
| `FEILIAN_ACCESS_TOKEN` | 否 | 直接指定 `access_token`；设置后不再调用 token 接口获取或刷新 |
| `FEILIAN_TIMEOUT_SEC` | 否 | 调用飞连接口的超时秒数，默认 30，范围 1–300 |
| `MCP_LISTEN` | 否 | 设置后启动 Streamable HTTP 并监听该地址，如 `0.0.0.0:8080`、`:8080`；未设置时使用 stdio |
| `MCP_HTTP_TOKEN` | 否 | 设置后 HTTP `/mcp` 需要 `Authorization: Bearer <token>` 或 `X-API-Key: <token>`（别名 `MCP_AUTH_TOKEN`） |

\* 未设置 `FEILIAN_ACCESS_TOKEN` 时需要 AccessKey；只使用搜索/文档工具不配置凭证也可以启动。

## 获取与使用

### 1. Linux AMD64 二进制（GitHub Release）

从 [Releases](https://github.com/Songxwn/feilian-mcp/releases) 下载 `feilian-mcp_vX.Y.Z_linux_amd64.tar.gz`（musl 静态编译，无需系统依赖）：

```bash
# 以 v0.1.0 为例，其他版本替换版本号即可
curl -fLO https://github.com/Songxwn/feilian-mcp/releases/download/v0.1.0/feilian-mcp_v0.1.0_linux_amd64.tar.gz
tar -xzf feilian-mcp_v0.1.0_linux_amd64.tar.gz
sudo install -m 0755 feilian-mcp_v0.1.0_linux_amd64/feilian-mcp /usr/local/bin/feilian-mcp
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

stdio 模式下标准输出只用于 MCP 协议，日志写到标准错误。

#### Streamable HTTP 模式

```bash
export FEILIAN_BASE_URL="https://feilian.example.com"
export FEILIAN_ACCESS_KEY_ID="your-access-key-id"
export FEILIAN_ACCESS_KEY_SECRET="your-access-key-secret"
feilian-mcp --listen 0.0.0.0:8080
# 或 MCP_LISTEN=0.0.0.0:8080 feilian-mcp
```

- MCP 端点：`POST http://<主机>:8080/mcp`
- 健康检查：`GET http://<主机>:8080/healthz`
- 如设置了 `MCP_HTTP_TOKEN`，MCP 请求需带 `Authorization: Bearer <token>`（或 `X-API-Key`）

### 2. 容器（GHCR）

镜像地址：`ghcr.io/songxwn/feilian-mcp:latest`（`linux/amd64`）

```bash
docker run -d --name feilian-mcp \
  -p 18080:8080 \
  -e MCP_LISTEN=0.0.0.0:8080 \
  -e FEILIAN_BASE_URL="https://feilian.example.com" \
  -e FEILIAN_ACCESS_KEY_ID="your-access-key-id" \
  -e FEILIAN_ACCESS_KEY_SECRET="your-access-key-secret" \
  --restart unless-stopped \
  ghcr.io/songxwn/feilian-mcp:latest
```

或使用 `docker-compose.yml`（通过 `.env` 或环境变量提供配置）：

```bash
docker compose up -d
curl -fsS http://127.0.0.1:18080/healthz
```

远程 MCP 客户端填写 `http://<主机>:18080/mcp`。HTTP 传输为无状态模式，不签发会话 ID，容器重启不会出现会话过期问题。

> 容器默认以 HTTP 模式运行（`MCP_LISTEN=0.0.0.0:8080`）。如需在容器中使用 stdio：`docker run -i --rm -e MCP_LISTEN= -e FEILIAN_BASE_URL=... ghcr.io/songxwn/feilian-mcp:latest --stdio`。

## 开发、CI 与发布

本项目不在本地编译，所有编译、测试和发布都由 GitHub Actions 在 Ubuntu 上完成：

- `.github/workflows/ci.yml`：推送到 `main` 或 PR 时运行 `cargo test --all` 和 release 构建
- `.github/workflows/release.yml`：推送 `v*` 标签后，在 `ubuntu-24.04` 上交叉编译 `x86_64-unknown-linux-musl` 静态二进制，生成 `feilian-mcp_vX.Y.Z_linux_amd64.tar.gz` 与 `SHA256SUMS.txt`，并创建 GitHub Release
- `.github/workflows/image.yml`：推送 `main` 或 `v*` 标签后构建并推送 `linux/amd64` 镜像到 GHCR，自动执行容器健康检查冒烟测试并尝试将包设为公开

发布新版本只需在 GitHub 上创建一个 `v*` 标签（版本号与 `Cargo.toml` 保持一致）：

```bash
git tag v0.1.0
git push origin v0.1.0
```

随后 Actions 会自动产出 Release 附件和 GHCR 镜像。

### 本地目录结构

```text
├── assets/feilian_openapi.md     # 内嵌的飞连 OpenAPI 文档（由原 PDF 转换）
├── src/main.rs                   # CLI 入口（--listen / --stdio / --version）
├── src/mcp.rs                    # MCP JSON-RPC、工具定义、stdio 与 HTTP 传输
├── src/feilian.rs                # 文档目录解析/搜索、飞连客户端、token 缓存
├── Dockerfile                    # 多阶段构建 musl 静态二进制 + 精简运行镜像
├── docker-compose.yml
└── .github/workflows/            # CI / Release / Container Image
```

### 重新生成内置文档

`assets/feilian_openapi.md` 是由《飞连_Open API说明文档》PDF 转换得到的 Markdown。更新文档后替换该文件即可，服务启动时会自动重新解析接口目录。
