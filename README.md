# New kiro

由 [Heykode/New-kiro](https://github.com/Heykode/New-kiro) 独立维护，以 [ZyphrZero/kiro.rs v0.9.11](https://github.com/ZyphrZero/kiro.rs/tree/v0.9.11) 为基线。查看[最新版本](https://github.com/Heykode/New-kiro/releases/latest)、[更新日志](CHANGELOG.md)和[合并执行表](docs/integration-matrix.md)。

**该项目基于 [hank9999/kiro.rs](https://github.com/hank9999/kiro.rs) 进行的二次开发**

Telegram 讨论群组：[kiro.rs](https://t.me/+SXAjVkZDWFUyMWVl)

`kiro-rs` 是一个用 Rust 编写的 Anthropic Messages API 与 OpenAI Chat Completions / Responses API 兼容代理。它把 `/v1/messages`、`/v1/chat/completions`、`/v1/responses` 等请求转换为 Kiro / Amazon Q 后端请求，并提供一个可选的 Web Admin 面板来管理凭据、客户端 Key、用量、代理池、请求日志和在线更新。

项目当前的核心目标是：让 Claude Code、Codex CLI、Anthropic / OpenAI SDK 或其它兼容客户端，通过统一的本地 / 自托管服务访问 Kiro 账号能力，同时在服务端集中处理多凭据、token 刷新、故障转移、用量统计和可观测性。

## 🔎 快速引导

- [声明](#notice)
- [功能](#features)
- [快速开始](#quick-start)
- [调用 API](#api-usage)
- [API 路由](#api-routes)
- [配置](#configuration)
- [凭据](#credentials)
- [模型](#models)
- [Thinking、工具与 WebSearch](#thinking-tools-websearch)
- [图片处理](#images)
- [用量、缓存与日志](#usage-cache-logs)
- [Admin UI](#admin-ui)
- [代理和 Region](#proxy-region)
- [负载均衡与故障转移](#load-balancing-failover)
- [在线更新和发布](#updates-release)
- [开发](#development)
- [目录结构](#project-structure)
- [License](#license)
- [社区支持](#community)
- [致谢](#acknowledgements)

<a id="notice"></a>
## 📚 声明

本项目仅供研究和自用。使用本项目产生的任何后果由使用者自行承担。本项目与 AWS、Kiro、Amazon Q、Anthropic、Claude 等官方实体无关，不代表任何官方立场。

<a id="features"></a>
## ✨ 功能

- **Anthropic Messages API 兼容**：`/v1/messages`、`/v1/models`、`/v1/messages/count_tokens`。
- **OpenAI API 兼容**：`/v1/chat/completions` 和 `/v1/responses`，支持非流式响应与逐事件转换的增量 SSE，可供 OpenAI SDK 和新版 Codex CLI 使用。
- **Claude Code 兼容端点**：`/cc/v1/messages`、`/cc/v1/messages/count_tokens`。
- **GPT-5.6 模型族**：`gpt-5.6-sol`、`gpt-5.6-terra`、`gpt-5.6-luna`。
- 流式和非流式响应：支持 Anthropic SSE 与 OpenAI SSE 事件格式。
- **多凭据管理**：OAuth、Builder ID、Social、Enterprise / IdC、企业 SSO（Microsoft Entra ID / Azure AD）、Kiro API Key。
- 自动 token 刷新：支持刷新后回写 `credentials.json`。
- **多凭据调度**：`priority` 固定优先级和 `balanced` 均衡分配。
- **故障转移**：凭据失败、额度用尽、账号级 429 限流冷却、token 失效强制刷新。
- **profileArn 策略**：流式端点与 MCP（WebSearch）按账号类型注入真实 ARN 或 Builder ID 占位 ARN；列表查询单独识别 Builder ID；`kiro` 域名下，来源明确且无专属 Profile 的 Builder ID 使用服务 Profile 查询额度，查询区域仍按账号选择。
- **可切换上游域名**：对话 / MCP 可发往 `q.{region}.amazonaws.com`（默认）或新版 Kiro 客户端使用的 `runtime.{region}.kiro.dev`，Admin 面板热切换。
- **端点抽象**：按凭据选择 `ide` 或 `cli` endpoint。
- **工具调用**：支持 `tool_use` / `tool_result` 配对、工具名缩短与反向映射。
- **Thinking / Reasoning 兼容**：支持 `thinking.type=enabled` / `adaptive`、Claude Code 默认 thinking 请求、Kiro 原生 `reasoningContentEvent` 到 Anthropic thinking / signature / redacted thinking 事件的转换。
- **WebSearch**：支持纯 `web_search` 请求和混合工具场景下的本地 agentic web_search loop。
- **图像处理**：入站图片按环境变量自动缩放 / 重编码，降低 AWS Q 单字段大小限制导致的 400 风险。
- **Prompt cache 计量**：模拟 Anthropic cache_control 的 `cache_creation` / `cache_read` token 统计。
- **用量统计**：按客户端 Key、模型、凭据、日期聚合 input/output/cache token 和 credits。
- **请求链路追踪**：SQLite `traces.db`，记录成功 / 失败请求、尝试链路和错误类型。
- 客户端 Key 分发：Admin 面板生成 `sk-...` Key，支持独立启停、轮换、分组、统计，以及按积分或有效调用次数计费；鉴权不强制 Key 前缀。
- **Admin UI**：概览、凭据管理、客户端 Key、请求日志四个主视图。
- 代理能力：全局代理、凭据级代理、代理池、健康检查、轮询分配、在用代理自动检测与不可用时自动轮换。
- **在线更新**：下载本仓库 GitHub Release 中的二进制文件，校验后暂存，支持回退到本地备份。私有 Release 需配置有读取权限的 GitHub Token。
- **多平台发布**：GitHub Release 提供 Windows、Linux 和 macOS 二进制包及 SHA256 校验清单。

<a id="quick-start"></a>
## 🚀 快速开始

### Docker

当前 `docker-compose.yml` 从本仓库源码构建，请在仓库根目录执行。

```yaml
build: .
image: ${KIRO_RS_IMAGE:-kiro-rs-self:local}
ports:
  - "8990:8990"
volumes:
  - ./data/:/app/config/
```

部署：

```bash
docker compose up -d --build
```

首次启动时，程序会在挂载目录中自动生成：

```text
data/
├── config.json
└── credentials.json
```

`config.json` 会包含随机生成的 `apiKey` 和 `adminApiKey`。查看日志：

```bash
docker compose logs --tail=200 kiro-rs
```

也可以直接打开 `data/config.json` 查看：

```json
{
  "host": "0.0.0.0",
  "port": 8990,
  "apiKey": "sk-kiro-rs-...",
  "adminApiKey": "sk-admin-...",
  "region": "us-east-1",
  "tlsBackend": "rustls",
  "defaultEndpoint": "ide"
}
```

访问：

- API: `http://<host>:8990/v1/messages`
- Admin UI: `http://<host>:8990/admin`

构建时指定本地镜像标签：

```bash
KIRO_RS_IMAGE=kiro-rs-self:local docker compose build
```

### 下载二进制

[自维护 Release](https://github.com/Heykode/New-kiro/releases) 仅在发布后提供以下平台产物：

- Windows x64
- Linux x64 / arm64
- Linux musl x64 / arm64
- macOS x64 / arm64

下载后把二进制放到工作目录，首次启动会自动生成 `config.json` 和 `credentials.json`。

```bash
./kiro-rs
```

Windows:

```powershell
.\kiro-rs.exe
```

指定配置文件：

```bash
./kiro-rs --config /path/to/config.json --credentials /path/to/credentials.json
```

### 从源码构建

前端 Admin UI 会通过 `rust-embed` 嵌入到最终二进制。前端使用 Node.js 24 LTS（最低 22.12）和 pnpm 12.11.2；如未安装 pnpm，可执行 `npm install --global pnpm@12.11.2`。构建后端前先构建前端：

```bash
cd admin-ui
pnpm install --frozen-lockfile
pnpm run build
cd ..
cargo build --release --locked
```

测试：

```bash
cargo test
```

<a id="api-usage"></a>
## 调用 API

`/v1` 路由支持 `x-api-key` 和 `Authorization: Bearer` 两种鉴权方式。Key 可以是 `config.json` 中用户自定义的 `apiKey`，也可以是 Admin 面板生成的 `sk-...` 客户端 Key。鉴权只比较完整 Key，不限制自定义 `apiKey` 的前缀或格式。

### Anthropic Messages

```bash
curl http://127.0.0.1:8990/v1/messages \
  -H "Content-Type: application/json" \
  -H "x-api-key: sk-kiro-rs-..." \
  -d '{
    "model": "claude-sonnet-4-5-20250929",
    "max_tokens": 1024,
    "stream": true,
    "messages": [
      { "role": "user", "content": "Hello" }
    ]
  }'
```

Claude Code 兼容端点：

```bash
curl http://127.0.0.1:8990/cc/v1/messages \
  -H "Content-Type: application/json" \
  -H "Authorization: Bearer sk-kiro-rs-..." \
  -d '{
    "model": "claude-sonnet-4-8",
    "max_tokens": 1024,
    "stream": true,
    "messages": [
      { "role": "user", "content": "Hello from Claude Code style endpoint" }
    ]
  }'
```

列出模型：

```bash
curl http://127.0.0.1:8990/v1/models \
  -H "Authorization: Bearer sk-kiro-rs-..."
```

估算 token：

```bash
curl http://127.0.0.1:8990/v1/messages/count_tokens \
  -H "Content-Type: application/json" \
  -H "x-api-key: sk-kiro-rs-..." \
  -d '{
    "model": "claude-sonnet-4-5-20250929",
    "messages": [
      { "role": "user", "content": "Count this." }
    ]
  }'
```

### OpenAI Chat Completions

`POST /v1/chat/completions` 接受 OpenAI 消息、函数工具、`tool_choice`、`reasoning_effort`、`max_tokens` / `max_completion_tokens`：

```bash
curl http://127.0.0.1:8990/v1/chat/completions \
  -H "Content-Type: application/json" \
  -H "Authorization: Bearer sk-kiro-rs-..." \
  -d '{
    "model": "gpt-5.6-sol",
    "reasoning_effort": "high",
    "stream": false,
    "messages": [
      { "role": "user", "content": "Hello from an OpenAI client" }
    ]
  }'
```

`stream: true` 会复用 Anthropic 的实时流式链路，将正文分片转换为 `choices[0].delta.content`，工具参数分片转换为 `delta.tool_calls[].function.arguments`；正常结束时发送最终用量、结束原因和 `[DONE]`。流中错误会返回错误事件，不伪装成正常完成。需要完整参数改写的旧工具兼容模式仍存在缓冲边界，见「Tool Use」。

测试流式显示时，使用 `curl -N` 并将请求中的 `stream` 改为 `true`，避免客户端自身缓存输出；网关也发送 `X-Accel-Buffering: no`。SSE 事件与 TCP 包不是一一对应关系，不能仅凭 TCP 包数量判断是否流式；若上游暂时没有正文、只在推理，或最终只提供一个正文片段，网关不会凭空制造文本增量。外层代理还需允许 SSE 透传、关闭响应缓冲。

### OpenAI Responses / Codex CLI

`POST /v1/responses` 接受字符串或 input item 数组形式的 `input`，并支持 `instructions`、`reasoning.effort`、`max_output_tokens` 和非流式 / SSE 响应：

```bash
curl http://127.0.0.1:8990/v1/responses \
  -H "Content-Type: application/json" \
  -H "Authorization: Bearer sk-kiro-rs-..." \
  -d '{
    "model": "gpt-5.6-sol",
    "instructions": "Answer concisely.",
    "input": "What can you do?",
    "reasoning": { "effort": "high" },
    "stream": false
  }'
```

新版 Codex CLI 使用 Responses API。可在 `~/.codex/config.toml` 中添加：

```toml
model = "gpt-5.6-sol"
model_provider = "kiro-rs"

[model_providers.kiro-rs]
name = "kiro-rs"
base_url = "http://127.0.0.1:8990/v1"
env_key = "KIRO_RS_API_KEY"
wire_api = "responses"
```

启动 Codex 前设置与 `config.apiKey` 或客户端 Key 相同的环境变量：

```bash
export KIRO_RS_API_KEY='sk-kiro-rs-...'
codex
```

两个 OpenAI 端点都会复用现有的模型映射、凭据故障转移和用量计量链路。`/v1/responses` 在 `stream: true` 时会复用 Anthropic 流式链路，将上游 SSE 事件增量转换为 Responses SSE，而不是等待完整响应后再合成；WebSearch 多轮调用期间也会持续发送搜索进度和保活事件。Responses 端点会将 Codex 声明的 function、custom 和 namespace 工具（包括 `additional_tools`）转换后转发给 Kiro，并将工具调用还原为对应的 Responses 事件；hosted `web_search` 则由服务端的 Kiro MCP WebSearch 处理。

<a id="api-routes"></a>
## API 路由

### Anthropic 兼容

| 方法 | 路径 | 说明 |
|---|---|---|
| `GET` | `/v1/models` | 返回本服务声明支持的模型列表 |
| `POST` | `/v1/messages` | Anthropic Messages API 兼容入口 |
| `POST` | `/v1/messages/count_tokens` | Anthropic count_tokens 兼容入口 |
| `POST` | `/cc/v1/messages` | Claude Code 兼容入口，流式事件顺序针对 Claude Code 调整 |
| `POST` | `/cc/v1/messages/count_tokens` | Claude Code 兼容 count_tokens |

### OpenAI 兼容

| 方法 | 路径 | 说明 |
|---|---|---|
| `POST` | `/v1/chat/completions` | OpenAI Chat Completions 兼容入口，支持消息、函数工具和 reasoning effort |
| `POST` | `/v1/responses` | OpenAI Responses 兼容入口，适用于新版 Codex CLI |

### Admin

启用 `adminApiKey` 后会挂载：

| 路径 | 说明 |
|---|---|
| `/admin` | 嵌入式 Web 管理界面 |
| `/api/admin/credentials` | 凭据列表、新增、编辑、删除 |
| `/api/admin/credentials/{id}/balance` | 查询单个凭据订阅 / 用量 |
| `/api/admin/credentials/{id}/models` | 查询该凭据的上游模型目录；目录与对话成功是两项独立检查 |
| `/api/admin/credentials/{id}/models/test` | POST，指定凭据的单次真实测试，失败不切换账号，可能产生用量 |
| `/api/admin/models` | 使用账号池当前选中的可用凭据实时查询模型 |
| `/api/admin/models/test` | POST，账号池调度的真实测试，返回实际凭据 ID、响应、耗时和 credit；不验证客户端 Key |
| `/api/admin/client-keys` | 客户端 Key 管理 |
| `/api/admin/stats/*` | 用量统计 |
| `/api/admin/stats/model-catalog` | 只读本地目录；可传 `credentialId` 读取单个账号的缓存详情 |
| `/api/admin/stats/period-report` | 按服务端自然日汇总 JSONL 和日归档；`startDate`、`endDate` 均包含，最多 31 天，`by=account` 或 `by=key`，可筛选 `keyId` 和调用时的 `group` |
| `/api/admin/traces` | 请求链路追踪查询 |
| `/api/admin/proxy-pool` | 代理池 |
| `/api/admin/proxy-pool/check-all` | 一轮完整巡检：检测在用代理、健康探测、凭据代理轮换 |
| `/api/admin/proxy-pool/rotate` | 按当前代理池状态立即轮换凭据代理（不重新探测） |
| `/api/admin/config/proxy-failover` | 代理自动轮换与直连回退开关 |
| `/api/admin/config/*` | 运行时配置（含 `GET/PUT /api/admin/config/api-domain` 上游域名） |
| `/api/admin/auth/*` | Social / IdC 登录流程 |
| `/api/admin/system/update/*` | 在线更新、回退、版本检查 |

Admin API 鉴权同样支持：

- `x-api-key: <adminApiKey>`
- `Authorization: Bearer <adminApiKey>`

<a id="configuration"></a>
## ⚙️ 配置

默认配置文件名是 `config.json`。首次启动如果文件不存在，会自动生成最小配置。

### 最小配置

```json
{
  "host": "0.0.0.0",
  "port": 8990,
  "apiKey": "sk-kiro-rs-change-me",
  "adminApiKey": "sk-admin-change-me",
  "region": "us-east-1",
  "tlsBackend": "rustls",
  "defaultEndpoint": "ide"
}
```

### 常用字段

| 字段 | 默认值 | 说明 |
|---|---:|---|
| `host` | `127.0.0.1` | 监听地址。自动生成配置时为 `0.0.0.0` |
| `port` | `8080` | 监听端口。自动生成配置时为 `8990` |
| `apiKey` | 无 | 配置的 `id=0` 系统 Key；可使用任意非空自定义值，不限制前缀。`/v1` 和 `/cc/v1` 也可使用 Admin 面板创建的客户端 Key |
| `adminApiKey` | 无 | 设置后启用 `/admin` 和 `/api/admin` |
| `balanceRefreshIntervalSecs` | `300` | 每轮后台余额刷新完成后的等待秒数；`0` 完全关闭后台余额刷新，仍支持面板/API 按需查询 |
| `region` | `us-east-1` | 全局默认 Region |
| `authRegion` | 无 | token 刷新用 Region，未配置时回退 `region` |
| `apiRegion` | 无 | Kiro API 请求用 Region，未配置时回退 `region` |
| `defaultEndpoint` | `ide` | 凭据未指定 endpoint 时使用的端点 |
| `apiDomain` | `amazonaws` | 对话 / MCP 上游域名：`amazonaws` → `q.{region}.amazonaws.com`，`kiro` → `runtime.{region}.kiro.dev`。见[上游域名](#api-domain) |
| `tlsBackend` | `rustls` | `rustls` 或 `native-tls` |
| `proxyUrl` | 无 | 全局代理，支持 `http://`、`https://`、`socks5://` |
| `proxyUsername` / `proxyPassword` | 无 | 全局代理认证 |
| `proxyAutoRotateEnabled` | `true` | 是否自动检测凭据在用代理，并在代理不可用时轮换受影响的凭据 |
| `proxyDirectFallbackEnabled` | `false` | 无可用代理时是否允许凭据临时回退直连 |
| `loadBalancingMode` | `priority` | `priority` 或 `balanced` |
| `accountThrottleFailover` | `true` | 账号级 429 是否冷却并切换凭据；覆盖 USER/CREDIT 请求限流和 suspicious activity |
| `accountThrottleCooldownSecs` | `1800` | 账号级 429 限流冷却秒数 |
| `accountThrottleMinHits` | `1` | 同一凭据在窗口内累计多少次账号级 429 才冷却；`1` 为首次即冷却（原行为），大于 1 时前几次只退避重试 |
| `accountThrottleRetryDelayMs` | `800` | 未达 `accountThrottleMinHits` 时重试前的退避毫秒数，范围 0–60000 |
| `accountThrottleHitWindowSecs` | `60` | 账号级 429 命中计数的滑动窗口秒数，范围 1–3600；成功或窗口过期清零 |
| `modelApi429RetryEnabled` | `true` | 无需换号的容量类模型 API 429 是否由中转自动重试 |
| `suspendedDetectionEnabled` | `true` | 是否识别 403 账号封禁文案（`suspended` + `locked your account`）并立即禁用该凭据、不参与自愈 |
| `selfHealEnabled` | `true` | 全部凭据被自动禁用时是否重置失败计数并重新启用（自愈） |
| `selfHealMinIntervalSecs` | `300` | 两次自愈的最小冷却间隔（秒），打断持续 403 死循环的关键 |
| `selfHealMaxConsecutiveRounds` | `5` | 连续自愈且无成功的最大轮数（`0`=不限），超限即停并提示人工介入 |
| `modelCacheTtlSecs` | `3600` | 每个凭据的上游可用模型缓存 TTL（秒） |
| `extractThinking` | `true` | 非流式响应是否把旧 `<thinking>` 文本提取成 thinking block |
| `gatewayStreamSignatures` | `false` | 普通 Messages 流式响应是否封装上游思考签名。后台「系统设置 → 模型 → 思考签名」可即时切换 |
| `cacheMeteringCapacity` | `262144` | prompt cache 计量条目上限，钳到 `[1024, 8388608]`；见下方「计量容量选型」 |
| `cacheMeteringPersistEnabled` | `false` | 是否把计量快照落到 `cache_metering.json`（**0.9.x 起默认关闭**） |
| `cacheMeteringFlushIntervalSecs` | `300` | 快照落盘间隔（秒），钳到 `[10, 3600]`，仅在落盘开启时有意义 |
| `cacheMeteringMissDiagnostics` | `true` | 是否开启 miss 归因墓碑表（约 3MB 封顶），关闭后 `missEvicted` 退化为 `missNoEntry` |
| `traceEnabled` | `true` | 是否写入 `traces.db` |
| `costTrackingEnabled` | `false` | 启用账号成本采集和 `costs.db`，详见 [账号成本](docs/ACCOUNT-COSTS.md) |
| `traceRetentionDays` | `7` | trace 保留天数 |
| `usageLogRetentionDays` | `31` | `usage_log.*.jsonl` 保留天数 |
| `countTokensApiUrl` | 无 | 外部 count_tokens API 地址 |
| `countTokensApiKey` | 无 | 外部 count_tokens API Key |
| `countTokensAuthType` | `x-api-key` | `x-api-key` 或 `bearer` |
| `githubToken` | 无 | 在线更新访问 GitHub API 时使用，降低 rate limit 风险 |
| `updateAutoApply` | `false` | 是否每天自动检查并应用新版本 |
| `updateAutoApplyTime` | `03:00` | 自动更新时间，本地时区 `HH:MM` |

非空的 `config.apiKey` 每次启动都会同步为不可删除、可轮换的系统 Key `id=0`。手动修改配置后，旧系统 Key 立即失效，新值自动启用；已有名称、描述、分组和累计统计会保留。Admin 面板新建或轮换的客户端 Key 统一以 `sk-` 开头，但请求鉴权不会对任何已存储 Key 强制检查前缀。`adminApiKey` 独立用于 Admin UI / Admin API 登录，不参与 `/v1` 业务流量鉴权。

### 后台余额刷新

启用 Admin API 后，默认在启动约 3 秒后执行首次余额刷新，随后每轮刷新完成后等待 300 秒再开始下一轮。可在 `config.json` 设置 `"balanceRefreshIntervalSecs": 1800`（30 分钟）或 `3600`（1 小时）；设为 `0` 时不创建后台任务，也不执行首次刷新。

也支持环境变量 `KIRO_RS_BALANCE_REFRESH_INTERVAL_SECS`：

```bash
KIRO_RS_BALANCE_REFRESH_INTERVAL_SECS=1800 ./kiro-rs
```

优先级为 **`config.json` 显式值 > 环境变量 > 默认 300 秒**，修改后需重启。使用环境变量时请省略配置文件中的该字段（包括从 `config.example.json` 复制的值）。值必须是非负整数；配置文件类型错误或实际使用的环境变量值无效时，启动会报错，不会静默回退。

间隔不包含每轮刷新耗时：一轮耗时 2 分钟、间隔设为 30 分钟时，相邻两轮开始时间约相隔 32 分钟。余额缓存 TTL 仍为 5 分钟，面板/API 按需查询和手动刷新不受影响。关闭后台余额刷新也会停止由该任务执行的 `quotaResetRecoveryEnabled` 月度额度恢复检查，不影响其它后台任务。

### 额度阈值告警（飞书）

在 Admin UI 的 **系统设置 → 额度告警** 中配置。单账号和账号池整体模式可分别启用，默认均关闭，阈值默认 `80, 90, 100`（每种模式可配置 1–10 档、1–100 的递增整数）。首次开启会检查最近完成且仍有效的刷新轮次，已达阈值的账号也会通知。

**渠道与安全：** 创建[飞书自定义机器人](https://open.feishu.cn/document/client-docs/bot-v3/add-custom-bot)，通过部署环境的安全注入机制设置 `KIRO_RS_FEISHU_WEBHOOK` 和可选的 `KIRO_RS_FEISHU_SECRET`，重启生效。仅接受飞书 / Lark 官方 HTTPS 机器人地址，拒绝重定向。面板也支持通过密码输入框临时更新渠道，**只保存在服务端内存**，重启后恢复环境变量值；留空保留原值，也可以显式清除。Webhook 和密钥不回显、不写入配置、数据库或应用日志。远程管理请使用 HTTPS；不要把敏感值放进命令参数、仓库或截图。机器人启用关键词校验时，请允许关键词 `Kiro`。

**统计口径：**

- 所有已禁用账号均排除；启用 overage 的账号仍正常参与。
- 仅计算 CREDIT 项的订阅额度、有效试用和有效奖励额度及其对应消耗，不计超额付费额度。整体使用率为汇总已用 / 汇总额度，不平均账号百分比。
- 消息包含触发账号或池整体信息、账号池概况、两组配置阈值并集的累计人数、overage 已开启和未知数量，并说明达到 100% 不一定无法继续使用。
- 只使用同一完整后台刷新轮次的结果；失败不会复用旧缓存充当本轮成功。缺失、失败、过期、额度无效均单独列出；存在此类账号时暂停整体判断，正常账号仍可触发单账号告警。
- 默认数据有效期为 900 秒，可在面板调整。大型账号池应覆盖整轮查询耗时；调大刷新间隔后也应按需调整。没有可靠下次重置时间的账号标记“周期未知”，参与有效池统计，但暂停其单账号告警；不会猜测月份作为额度周期。消息的重置时间为 UTC+8，面板时间使用浏览器本地时区。

**发送与去重：**

- 复用后台余额刷新，轮次结束后提交给独立发送任务；不会等待飞书网络响应，不阻塞模型请求。关闭 `balanceRefreshIntervalSecs` 时自动告警也停止，测试发送仍可使用；手动单账号余额查询不触发告警。
- 单账号以“凭据 ID + 上游下次重置时间 + 阈值”去重；一次跨越多档只发送最高档，并覆盖低档。已确认发送的状态跨重启保留，额度周期变化后可再次通知。
- 整体告警只在未覆盖的阈值被达到时发送；完整数据确认回落后重新允许跨越，默认全池冷却 3600 秒。冷却内的新跨越若仍持续，会在冷却后的完整轮次发送；持续高位不会重复通知，数据不完整也不会被误当作回落。
- 单次 HTTP 超时 10 秒，网络错误、429、5xx 等最多尝试 3 次；签名等业务错误不会盲目重试。只有 HTTP 成功且飞书业务码为 0 才记为成功。失败保留档位供后续轮次重试，并展示最近结果。测试在后台发送，不消耗告警档位。
- 请求超时或“已投递、落盘前崩溃”仍可能重复投递，不能保证 exactly-once。若持久化损坏或写入失败，停止自动发送并明确报错，不静默清空去重状态；修复存储后重启。

设置、去重状态、池冷却及最近发送结果保存在凭据目录的 `quota_alerts.db`（SQLite，包含 WAL 边车文件），部署时须持久化该目录。**多副本请仅指定一个通知实例**：其它副本设置 `KIRO_RS_QUOTA_ALERT_NOTIFIER=false`（或 `0`）；默认 `true`。本实现不提供跨进程选主，不应让多个通知实例共用同一个状态文件。

Admin API（均使用现有 Admin 鉴权）：

- `GET /api/admin/config/quota-alerts`：脱敏配置、完整轮次统计、异常账号及最近发送结果。
- `PUT /api/admin/config/quota-alerts`：完整 `settings` 对象（`account`、`pool` 各含 `enabled`、`thresholds`；以及 `poolCooldownSecs`、`maxDataAgeSecs`）；可选只写字段 `webhook`、`signingSecret` 为内存覆盖，省略保留、空字符串清除。
- `POST /api/admin/config/quota-alerts/test`：排队发送测试，返回 `202`；通过 GET 查看最终结果。已有发送任务时返回 `429`。

<a id="credentials"></a>
## 🔐 凭据

默认凭据文件名是 `credentials.json`。推荐通过 Admin UI 添加、登录和重登凭据；直接编辑文件时建议使用数组格式。

```json
[
  {
    "id": 1,
    "refreshToken": "xxx",
    "expiresAt": "2026-12-31T00:00:00Z",
    "authMethod": "idc",
    "provider": "BuilderId",
    "clientId": "xxx",
    "clientSecret": "xxx",
    "priority": 0
  }
]
```

### 支持的凭据类型

#### Builder ID / IdC

```json
{
  "refreshToken": "xxx",
  "expiresAt": "2026-12-31T00:00:00Z",
  "authMethod": "idc",
  "provider": "BuilderId",
  "clientId": "xxx",
  "clientSecret": "xxx"
}
```

#### Enterprise IAM Identity Center

```json
{
  "refreshToken": "xxx",
  "expiresAt": "2026-12-31T00:00:00Z",
  "authMethod": "idc",
  "provider": "Enterprise",
  "startUrl": "https://example.awsapps.com/start",
  "region": "us-east-1",
  "clientId": "xxx",
  "clientSecret": "xxx"
}
```

Enterprise / IdC 账号在流式调用前会按需调用 `ListAvailableProfiles` 解析真实 `profileArn`，成功后写回凭据。纯 Builder ID/free 账号没有 Enterprise profile 时，会回退到官方 IDE 使用的 Builder ID 占位 ARN，以避免流式端点缺少 `profileArn` 返回 400。

上游对 `ListAvailableProfiles` 返回 403 `AWS Builder ID is not supported for this operation` 时，该结果按「无 Enterprise profile」处理：不再请求另一区域，并在进程内标记已解析，后续请求不再重复查询。该结果不能用来判断额度或对话是否可用。

在 `kiro` 管理域名查询余额时，来源明确且无专属 Profile 的 Builder ID 账号直接使用 `GetUsageLimits` JSON 接口，无需先查企业 Profile。仅当服务端返回 404、405 或 415 时尝试原 REST 接口；权限拒绝和限流不会触发协议切换。`amazonaws` 域名仍从 REST 查询开始。REST 仅在这类 Builder ID 遇到特定 400 Profile 参数错误时，才在同一区域补发带服务 Profile 的请求。已有专属 Profile 或只有 IdC 自动占位值的账号不套用此规则。

#### Social 登录

```json
{
  "refreshToken": "xxx",
  "expiresAt": "2026-12-31T00:00:00Z",
  "authMethod": "social",
  "provider": "Github"
}
```

`provider` 可为 `Github` 或 `Google`。Social 登录会使用固定 Social profile ARN。

#### 企业 SSO（Microsoft Entra ID / Azure AD）

```json
{
  "refreshToken": "xxx",
  "accessToken": "xxx",
  "expiresAt": "2026-12-31T00:00:00Z",
  "authMethod": "external_idp",
  "provider": "AzureAD",
  "clientId": "11111111-2222-3333-4444-555555555555",
  "tokenEndpoint": "https://login.microsoftonline.com/<tenant>/oauth2/v2.0/token",
  "issuerUrl": "https://login.microsoftonline.com/<tenant>/v2.0",
  "scopes": "openid profile offline_access <resource-scope>"
}
```

适用于 Microsoft 365 / Entra ID / Azure AD 企业租户账号（既不是 AWS Builder ID 也不是 IAM Identity Center）。Token 刷新走 IdP 的 OAuth2 `refresh_token` grant（公共客户端，表单编码，无 `clientSecret`）：`clientId` 与 `tokenEndpoint` 必填，`scopes` 需含 `offline_access` 才能拿到 refresh token。数据面与 Profile 请求会自动携带 `TokenType: EXTERNAL_IDP` 头，真实 `profileArn` 由 `ListAvailableProfiles` 懒解析回填。

`authMethod` 除 `external_idp` 外也接受 `azuread` / `azure` / `entra` / `microsoft` / `m365` 等别名（统一归一化）；未写 `authMethod` 但带 `tokenEndpoint` 时会自动判定为 `external_idp`。出于防 SSRF / refresh token 外泄考虑，`tokenEndpoint`（及 `issuerUrl`）必须为 `https` 且 host 命中允许列表（`*.microsoftonline.com` / `.us` / `.cn`），否则拒绝导入。

> 核心逻辑参考 [Quorinex/Kiro-Go#131](https://github.com/Quorinex/Kiro-Go/pull/131)。本版仅支持以 JSON 导入（不含浏览器门户登录），按需手动获取 Azure 凭据后导入即可。

#### Kiro API Key

```json
{
  "kiroApiKey": "ksk_xxx",
  "authMethod": "api_key",
  "endpoint": "cli"
}
```

也可以通过环境变量补充 API Key 凭据。只有文件中不存在相同完整 Key 时才新增，初始优先级为 `0` 并记录添加时间；已有 Key 沿用原 ID、分组、代理、优先级与禁用状态，不在每次启动时复制，也不会因环境变量重新启用已禁用的凭据。

```bash
KIRO_API_KEY=ksk_xxx ./kiro-rs
```

### 历史重复凭据清理

早期版本可能在配置 `KIRO_API_KEY` 后，每次启动都将同一 Key 作为新记录写入文件。升级后不再继续新增这些副本；已有重复项不会被静默删除，启动日志会提示。单条添加、批量导入仍统一检查完整 API Key / refreshToken 并明确拒绝重复。

请先停止所有共享此凭据文件的服务、容器和其他写入进程，再运行离线预览（不会启动网关或访问上游）：

```bash
./kiro-rs --credentials /path/to/credentials.json --deduplicate-credentials
```

检查输出中的保留 / 移除 ID 和文件条目位置，确认后才执行：

```bash
./kiro-rs --credentials /path/to/credentials.json --deduplicate-credentials --apply-credential-dedup
```

- 仅按同一认证类型的完整 `kiroApiKey` 或 `refreshToken` 识别重复，不按邮箱、余额或脱敏尾号合并；不同 API Key、不同 refreshToken 仍保留。
- 优先保留 `kiro_stats.json` 中有使用记录的条目，再优先有合法添加时间、成功次数较多、原 ID 较小的条目。只保留所选记录的原始字段，包括未知扩展字段；不会合并分组或代理配置，也不会伪造历史添加时间。若预览结果不是你想保留的配置，请先手动整理文件，不要执行清理。
- 写入前在同目录生成 `credentials.json.pre-dedup-<随机标识>.bak`，有统计文件时也备份 `kiro_stats.json`；这些备份包含敏感凭据 / 统计，请按原文件的安全要求保管，Unix 下以仅所有者可读写权限创建。
- 清理采用临时文件加原子替换，并生成 `credentials.json.id-watermark` 保留已使用的 ID 上界，避免删除高 ID 副本后新账号重用这些 ID。请随凭据文件一同保留、迁移该侧车文件。
- 原始统计文件、用量日志和 trace 不自动重写，也不把多个 ID 的累计统计合并成一个 ID；保留项继续沿用原 ID 的统计，其他旧 ID 的历史保持原归属。多进程共享写入不受此命令保护，不能在服务仍写入时执行。

### 凭据字段

| 字段 | 说明 |
|---|---|
| `id` | 凭据 ID，Admin 管理时自动分配 |
| `refreshToken` / `accessToken` | OAuth token |
| `expiresAt` | RFC3339 过期时间 |
| `authMethod` | `idc`、`social`、`external_idp`、`api_key`。旧值 `builder-id`、`iam` 会规范化为 `idc`；`azuread` / `entra` 等别名归一化为 `external_idp` |
| `provider` | `BuilderId`、`Enterprise`、`Github`、`Google`、`IAM_SSO`、`AzureAD` 等 |
| `clientId` / `clientSecret` | IdC 刷新 token 所需 OIDC client；`external_idp` 仅需 `clientId`（公共客户端，无 `clientSecret`） |
| `startUrl` | Enterprise IAM Identity Center Start URL |
| `tokenEndpoint` / `issuerUrl` / `scopes` | 企业 SSO（Entra ID / Azure AD）专用：IdP 刷新端点 / OIDC issuer（备注）/ 已授权 scope（需含 `offline_access`） |
| `profileArn` | 真实 profile ARN 或已知固定 ARN；通常由程序维护 |
| `priority` | 数字越小优先级越高 |
| `region` | 凭据级 Region，兼容旧配置 |
| `authRegion` | 凭据级 token 刷新 Region |
| `apiRegion` | 凭据级 API 请求 Region |
| `machineId` | 凭据级 machine id，未填时自动派生 |
| `email` / `subscriptionTitle` | Admin 查询后回填的展示信息 |
| `proxyUrl` | 凭据级代理；填 `direct` 表示绕过全局代理 |
| `proxyUsername` / `proxyPassword` | 凭据级代理认证 |
| `proxyAutoAssigned` | 当前代理状态是否由自动轮换设置；由程序维护，手动改代理时清除 |
| `proxyTemporaryDirect` | 是否因代理不可用而临时直连；保留原代理及认证，恢复后自动切回 |
| `disabled` | 是否禁用 |
| `kiroApiKey` | `ksk_*` Kiro API Key |
| `endpoint` | `ide` 或 `cli`，未填使用 `config.defaultEndpoint` |

<a id="models"></a>
## 模型

`GET /v1/models` 会查询当前客户端 Key 所属分组可访问的凭据，返回这些凭据上游模型列表的去重并集，不额外生成 `-thinking` 模型。列表按凭据缓存，默认 TTL 为一小时；刷新部分失败时继续使用最后一次成功缓存。为兼容已有客户端，请求中仍可使用 `-thinking` 后缀自动开启 Thinking。

请求模型按以下顺序解析：

1. 优先匹配 `customModels` 中的显式别名。
2. 规范化常见 Claude ID，包括日期后缀、`latest`、`-thinking`、点号/连字符版本和旧式 `claude-3-5-sonnet` 顺序。
3. 其余非空合法模型 ID 原样发给 Kiro，例如 `glm-5`、`minimax-m2.5`、`deepseek-3.2`。最终可用性由上游判断。

动态模型缓存也用于凭据路由：已确认包含目标模型的凭据优先，已加载缓存且明确不包含目标模型的凭据会跳过；尚未加载缓存的凭据仍允许尝试，因此模型列表接口暂时不可用不会形成新的本地白名单。

上下文窗口估算：

- `gpt-5.6-sol`、`gpt-5.6-terra`、`gpt-5.6-luna`：`1_000_000`（静态模型声明最大输出为 `64_000`）
- 其它 `gpt-5.*`：`272_000`
- `claude-sonnet-4.6`、`claude-sonnet-4.8`、`claude-sonnet-5`、`claude-sonnet-5.5`、`claude-opus-4.6`、`claude-opus-4.7`、`claude-opus-4.8`、`claude-opus-5`、`claude-opus-5.5`、`claude-haiku-5.5`、`claude-fable-5`：`1_000_000`
- `grok-4.7`：`500_000`
- 其它模型：`200_000`

### 自定义模型

可在 `config.json` 增加 `customModels` 数组，把任意客户端模型别名映射到 Kiro 后端模型 ID。自定义条目**优先于**内置 Claude 格式规范化和开放透传，既能新增模型，也能覆盖模型的后端指向。

```jsonc
{
  "customModels": [
    {
      "id": "my-opus",                 // 客户端请求用的模型名（大小写不敏感精确匹配）
      "backendId": "claude-opus-4.8",  // 实际下发给 Kiro 的后端模型 ID（必填）
      "displayName": "My Opus",        // 可选，/v1/models 展示名，缺省用 id
      "contextWindow": 1000000,         // 可选，上下文窗口，缺省 200000
      "maxTokens": 64000,               // 可选，/v1/models 展示的最大输出，缺省 64000
      "supportsReasoning": true,        // 可选，是否放行原生 reasoning，缺省 false
      "ownedBy": "custom"               // 可选，/v1/models 的 owned_by，缺省 "custom"
    }
  ]
}
```

行为说明：

- **匹配**：按 `id` 大小写不敏感精确匹配；客户端传 `my-opus-thinking` 时，若无同名精确条目，会自动剥离 `-thinking` 后缀回退到 `my-opus`。
- **优先级**：命中自定义表直接返回其 `backendId`，不再走内置关键词映射，因此可用同名 `id` 覆盖内置模型的后端指向。
- **展示**：所有 `customModels` 条目会合并到 `GET /v1/models`，同名时自定义展示名、所有者和最大输出 token 元数据优先；最终列表按模型 ID 稳定排序。
- **上下文窗口**：设了 `contextWindow` 时以其为准，否则回退到内置估算。
- **reasoning**：`supportsReasoning: true` 会让该 `backendId` 放行 `additionalModelRequestFields`（`output_config` 等）；后端不接受时上游会返回 400，此时置 false 即可。
- **兼容性**：默认空数组，现有配置无需迁移；`/v1/chat/completions` 与 `/v1/responses` 因复用同一映射链路自动生效。

<a id="thinking-tools-websearch"></a>
## Thinking、工具与 WebSearch

### Thinking

客户端可以显式发送 Anthropic `thinking` 字段，也可以直接使用带 `-thinking` 后缀的模型名。Claude Code 当前也可能在普通模型名下默认发送 `thinking.type=enabled`；服务端会按请求体实际 thinking 配置处理，不依赖模型名是否带后缀。

普通 thinking：

```json
{
  "model": "claude-sonnet-4-8-thinking",
  "max_tokens": 4096,
  "thinking": {
    "type": "enabled",
    "budget_tokens": 20000
  },
  "messages": [
    { "role": "user", "content": "推理一下这个问题" }
  ]
}
```

`budget_tokens` 会限制在 `24576` 以内。

模型名带 `-thinking` 后缀时会自动覆写 thinking 配置：

- Opus 4.6：`thinking.type=adaptive`，并默认设置 `output_config.effort=high`。
- 其它 thinking 模型：`thinking.type=enabled`，`budget_tokens=20000`。

Adaptive thinking：

```json
{
  "model": "claude-opus-4-6-thinking",
  "max_tokens": 4096,
  "thinking": {
    "type": "adaptive"
  },
  "output_config": {
    "effort": "high"
  },
  "messages": [
    { "role": "user", "content": "给出完整分析" }
  ]
}
```

`additionalModelRequestFields.output_config` 是 Kiro 上游的窄兼容字段。当前只会在已知可接受该字段的 Opus 4.6 adaptive thinking 路径上传递；Sonnet 4.5 / 4.8、Opus 4.6 非 adaptive thinking 等路径会跳过该字段，避免上游返回 `additionalModelRequestFields is not supported for this model`。`effort` 会先归一化大小写和空格；已知 4.5 / 4.6 系列不接受 `xhigh`，会降级为最接近的 `high`；Opus 4.7 / 4.8、Fable 5、Mythos 5 会保留 `xhigh`；其它未知模型的已知 effort 值也会保持原样，避免维护一张容易过期的模型白名单；未知 effort 值会回退到 `high`。

Kiro 上游可能返回原生 `reasoningContentEvent`。`kiro-rs` 会把它转换为 Anthropic 兼容内容：

- `text` → 流式 `thinking_delta`，非流式 `thinking` block。
- 同一块的上游签名分片会按顺序拼接。流式在 `content_block_stop` 之前发送一次完整的 `signature_delta`，非流式在 `thinking.signature` 返回。默认透传原签名，即使思考正文为空。
- 已产生思考块但上游未签名时，网关用当前进程的临时密钥为模型名和正文生成带 `new-kiro:gateway:v1:` 前缀的兼容签名。该签名只用于展示。
- `redactedContent` → `redacted_thinking` block。
- Anthropic Messages 请求关闭思考输出时，网关会隐藏原生思考、签名和加密内容。

非流式响应优先使用原生 reasoning 事件；只有没有原生 reasoning 时，才回退到旧的 `<thinking>...</thinking>` 文本提取路径。

在管理后台「系统设置 → 模型 → 思考签名」打开「网关思考签名」。保存成功后写入 `config.json`，仅对新请求生效，无需重启。手动编辑文件时仍需重启。管理接口为 `GET/PUT /api/admin/config/gateway-stream-signatures`，需要 Admin API Key，请求体为 `{"enabled":true}` 或 `{"enabled":false}`。保存失败时保持原设置。

开启后，`/v1/messages` 和 `/cc/v1/messages` 普通流式响应使用 `new-kiro:gateway:v2:` 封装上游原签名。非流式输出、独立 WebSearch 流程和 OpenAI 适配层不换签。两种网关签名都不能证明模型身份。

客户端应原样回传 `thinking` 块。普通 Messages 续轮（含非流式）在同一进程中校验入口 Key、分组、会话、请求模型、目标模型和正文。仅对原本允许回放的单个完整块还原原签名。若在两轮之间关闭开关、重启进程、切换副本，或校验失败、正文为空、同轮有多个思考块，网关会跳过无法还原的思考历史，保留工具调用和工具结果。网关签名本身不会传给 Kiro。多副本未配置会话粘性时建议保留默认值。

结束原因优先采用上游 `metadataEvent.stopReason`。只有 thinking 的响应不会被自动改写成 `max_tokens`，也不会补造空格正文；真实的输出上限仍按上游事件报告。

上游返回 `CONTENT_FILTERED` 时按拒答处理：Anthropic 响应 `stop_reason` 为 `refusal`（Chat Completions 为 `content_filter`，Responses 为 `incomplete`）。它表示 Kiro 上游终止了生成，不表示客户端用完了输出 Token，也不会被后续的 `max_tokens` 或上下文窗口事件覆盖。

### 模型身份和 PDF 附件

请求有系统提示时，网关会在独立的 `gateway_context` 中注明映射后的模型 ID。没有系统提示时，仅对常见的中英文模型身份问句补充这段上下文。回退时按目标模型重新生成。该提示描述本次请求的路由，自动路由和无法识别的 ID 不补充具体身份。

Messages 的用户消息、历史和 `tool_result` 支持 `source.type=base64`、`media_type=application/pdf` 的 PDF。网关逐页提取文字。没有文字层或提取失败的页面会尝试转成 JPEG，交给支持视觉的模型读取。已有文字的页面只发送文字，同页图表可能遗漏。识别效果取决于上游模型，网关不做本地 OCR。解析失败时会尝试旧文本扫描器，无法读取的内容保留省略提示。

每次请求共用 16 MiB 原始 PDF 文件预算，最多处理 256 页、附加 10 张图片。提取文字和 JPEG 数据合计最多 8 MiB，图片长边最多 1536 像素。常见非图片 Flate 流预检与旧扫描器共用 16 MiB 解压预算，该预算不覆盖第三方解析器的全部内部内存。网关最多同时处理两个 PDF 请求，逐页处理预算为 30 秒，排队和等待处理结果合计最多 45 秒。`count_tokens` 也会对 PDF 做同样的预处理。

### 结构化输出（`output_config.format`）

`/v1/messages` 和 `/cc/v1/messages` 接受 `output_config.format = {"type":"json_schema","schema":{...}}`。网关把 schema 指令追加到系统提示末尾，保留已有的缓存断点，不向 Kiro 转发 `format`。`/v1/messages/count_tokens` 的估算包含这段指令。Chat Completions 和 Responses 适配层不在该格式的支持范围内。

正常结束时，网关用最后一个符合 schema 的 JSON 替换正文。可以与 WebSearch 和客户端工具合用，工具调用、思考块、拒答和截断终态均保留。流式响应会缓冲到结束后再改写。若整个回答是一个不合规的 JSON 值（包括外层有代码围栏的情况），非流式返回 HTTP 502，流式返回 `error` 事件。纯文本或带解释且没有合规候选的回复仍原样返回，客户端需要自行处理。

每个请求编译一次 schema，支持数值范围、正则、数组、组合条件和本地 JSON Pointer 引用。schema 最大 64 KiB，不加载网络或文件引用。递归预检最多执行 100,000 步，候选值共享该预算。

### Tool Use

`toolCompatibilityMode` 默认是 `raw`：保留客户端工具名、描述和参数，不替换为硬编码的 Kiro 内置工具 schema，也不注入旧的分块写入策略。上游要求的工具名长度限制、描述长度限制与 schema 规范化仍然生效。

在管理后台「系统设置 → 模型 → 工具兼容模式」点击 `raw` 或 `claude-code` 即可切换。保存成功后写入 `config.json` 并立即对后续请求生效，已经开始的请求保持原模式，无需重启。管理接口为 `GET/PUT /api/admin/config/tool-compatibility`，更新请求体为 `{"mode":"raw"}` 或 `{"mode":"claude-code"}`；需要 Admin API Key，保存失败不会切换运行时模式。

未设置该字段的配置升级后使用 `raw`；已有显式 `"toolCompatibilityMode": "claude-code"` 的配置保持不变。旧模式仍会将 Write/Edit/Bash/Read 等映射为内置工具，并可能丢弃客户端新增字段，建议仅在确认需要该映射时启用。

普通流式响应中，不需要参数改写的原生工具调用会逐片发送 `input_json_delta`，最后才校验完整 JSON；非法 JSON、传输中断或已开始工具调用后的拒答，不会把半截调用标记为可执行的完整结果。旧模式中必须重写参数的工具、从文本识别的 `<invoke>` 调用仍需等参数完整后发送；结构化输出的缓冲行为见上一节。

服务端会把 Anthropic tools 转成 Kiro 工具定义，并处理以下兼容逻辑：

- `tool_choice` 支持 `auto`、`none`、`any` 和按名称指定 `tool`。`none` 禁止本轮工具和联网搜索。指定未声明的工具返回 HTTP 400。历史工具调用和结果保留配对，已禁用的工具只保留历史引用所需的占位定义。要求必选工具但正常结束时未调用，网关返回 HTTP 502 或流式错误。完成指定的 WebSearch 后，内部续轮可以直接作答。
- 网关没有服务端代码执行或网页抓取环境。仅声明或强制选择 `code_execution`、`bash_code_execution`、`text_editor_code_execution`、`web_fetch` 类型（含日期版本）时返回 HTTP 400；混合请求保留可用工具。按 `type` 判断，同名的自定义客户端工具仍可用。原本混合的搜索请求仍由模型决定是否搜索。
- 上游明确以 `TOOL_USE` 结束，但既无回答正文、也没有可交付的工具调用时，非流式返回 HTTP 502，流式发出 `error`。已经返回的正常正文、从正文恢复的合法工具调用和已完成的内部搜索不受影响。
- `disable_parallel_tool_use=true` 或 OpenAI 兼容接口的 `parallel_tool_calls=false` 限制每轮最多发出一次工具调用。
- 长工具名会被缩短，并在响应流中恢复原始名称。
- 历史 `tool_use.id` 与配对的 `tool_result.tool_use_id` 采用同一映射：长度 1–64 且只含 `[A-Za-z0-9_-]` 的 ID 原样保留，其它 ID 映射为确定性的合法 ID，兼容 Kiro 不同模型路径的共同约束。发生映射时记录 INFO 日志，只包含原长度、映射后 ID 和 `empty` / `too_long` / `invalid_characters` 原因，不记录客户端原始 ID。
- 孤立的 `tool_use` / `tool_result` 会被过滤或修复，避免上游因消息配对错误返回不可恢复错误；历史 user 消息中的 tool result 只保留能匹配紧邻前一条 assistant 工具调用的首个结果，孤立和重复结果会记录 WARN 后删除。
- tool_result 中的图片会提升到 Kiro 顶层图片字段，并走同一套图片缩放逻辑。
- Claude Code ToolSearch 返回的 `tool_reference` 会保留为结构化 tool result，并与对应工具定义使用同一个名称映射；引用缺少 `tool_name` 或当前轮未携带对应 schema 时返回客户端请求错误，历史轮次保持原映射透传。

可运行忽略的真实上游测试验证当前凭据与模型：设置 `KIRO_RS_LIVE_CONFIG`、`KIRO_RS_LIVE_CREDENTIALS` 为已有配置/凭据文件路径，设置 `KIRO_RS_LIVE_MODEL`，再运行 `cargo test live_tool_modes_preserve_input_and_measure_streaming_without_execution -- --ignored --nocapture`。该测试直接连接 Kiro，不经 Magpie，会消耗真实上游额度；凭据刷新仅在内存中进行，不修改配置/凭据文件，也不执行模型返回的工具。不要为此开启会记录请求头和请求体的全量 debug 日志。

### WebSearch

支持 Anthropic web_search tool：

```json
{
  "model": "claude-sonnet-4-8",
  "max_tokens": 2048,
  "stream": true,
  "tools": [
    {
      "type": "web_search_20250305",
      "name": "web_search",
      "max_uses": 5
    }
  ],
  "messages": [
    { "role": "user", "content": "搜索今天的相关信息" }
  ]
}
```

在 `/v1/messages` 和 `/cc/v1/messages` 上，纯搜索请求默认直接调用 MCP。发送请求头 `x-web-search-mode: model` 或指定 JSON Schema 时，模型会根据上下文决定是否搜索、搜索词和最终回答，可能产生额外模型用量。混合工具场景下，如果上游返回只包含 `web_search` 的工具调用，`kiro-rs` 会内部调用同一套 MCP 搜索接口，把结果作为 tool_result 喂回上游，直到上游停止搜索或达到轮数限制；其它工具调用会原样返回给客户端。

- 在原生搜索工具中设置 `allowed_domains` 和 `blocked_domains`，网关按结果网址过滤域名和子域名，黑名单优先。模型和客户端均只能看到过滤后的搜索结果。
- 普通流式回答会提前发送可确定的正文。需要校验 JSON、解析工具标签或等待拒答回退时会缓冲。按轮保留 Kiro 返回的原生签名，缺少签名时保留原有摘要行为。
- 直接搜索时，优先从最后一条用户消息中提取以 `Perform a web search for the query:` 开头的查询，未指定时使用第一个非空文本块。结果列表为有有效网址、摘要和本地记录的条目附上来源引用。
- 模型搜索只为正文中用 Markdown 链接明确引用的本轮结果附加来源和摘要。两种搜索的非流式引用都在文本块的 `citations` 中，流式通过 `citations_delta` 发送。引用索引和搜索结果的 `encrypted_content` 是本实例生成的记录标识。
- 后续请求带回原有助手搜索结果块时，网关核对入口 Key、账号分组、网址和标题，再向模型提供历史摘要。记录仅保存在本实例内存中，最多 1024 条，有效期 24 小时。服务重启、容量淘汰或校验失败时忽略该记录，仍保留普通对话内容。
- MCP 返回工具失败、错误的请求 ID 或损坏的结果时会报错。明确的无结果响应按空搜索处理。

MCP 搜索请求通过 `x-amzn-kiro-profile-arn` 头携带 profileArn，取值规则与对话请求相同（真实 ARN，或 Builder ID / Social 占位 ARN；API Key 凭据不发送）。上游 `/mcp` 缺少该头会返回 400 `profileArn is required for this request.`，表现为客户端收到 502 `Upstream API request failed.`。

<a id="images"></a>
## 图片处理

入站图片会在本地 CPU 上按需压缩，默认策略：

- 长边上限：`1568px`
- base64 字段大小上限：`400000`
- JPEG 质量：`85`
- PNG / JPEG / WebP 大图会重编码为 JPEG
- GIF 保留原格式，避免破坏动画
- 解码失败时保留原图并记录 warning，不会让整个请求失败

环境变量：

| 变量 | 默认值 | 说明 |
|---|---:|---|
| `KIRO_RS_IMAGE_RESIZE` | `1` | `0`、`false`、`no`、`off` 可关闭 |
| `KIRO_RS_IMAGE_MAX_LONG_SIDE` | `1568` | 长边像素上限 |
| `KIRO_RS_IMAGE_MAX_BYTES` | `400000` | base64 字段大小阈值 |
| `KIRO_RS_IMAGE_JPEG_QUALITY` | `85` | JPEG 输出质量 |

<a id="usage-cache-logs"></a>
## 用量、缓存与日志

运行数据默认落在 `credentials.json` 所在目录。Docker 部署时就是 `./data/`。

```text
data/
├── config.json
├── credentials.json
├── client_api_keys.json
├── kiro_stats.json
├── kiro_balance_cache.json
├── proxy_pool.json
├── cache_metering.json
├── traces.db
└── usage_log.YYYY-MM-DD.jsonl
```

说明：

- `client_api_keys.json`：系统 Key 和 Admin 生成的 `sk-...` 客户端 Key，明文存储，用于鉴权。
- `kiro_stats.json`：凭据成功 / 失败 / 额度 / 冷却等统计。
- `kiro_balance_cache.json`：凭据订阅、额度、邮箱等缓存。
- `proxy_pool.json`：代理池与健康状态。
- `cache_metering.json`：prompt cache 计量快照，**默认不再读写**（需显式 `cacheMeteringPersistEnabled: true`）。
- `traces.db`：SQLite 请求链路追踪数据库，WAL 模式。
- `usage_log.*.jsonl`：按日滚动请求用量日志。

`CacheMeter` 会基于 `cache_control` 和会话信息模拟 Anthropic prompt cache 口径，输出互斥的：

- `input_tokens`
- `cache_creation_input_tokens`
- `cache_read_input_tokens`
- `output_tokens`

这里的缓存计量是网关根据请求前缀和会话信息做的本地估算，不能据此确认上游实际
KV cache 命中或推算 Kiro 积分折扣。Redis 远端存储共享的是计量条目，也不代表共享上游缓存。

本地模拟按映射后的模型检查**每个缓存断点之前（含该断点）的累计估算 Token 数**：

| 模型 | 最小前缀 |
|---|---:|
| Opus 5 / 5.5、Sonnet 5.5、Haiku 5.5、Fable 5 / 5.1 / 5.2 | 512 |
| Opus 4.7 | 2,048 |
| Opus 4.5 / 4.6、Haiku 4.5 | 4,096 |
| 其他模型（含 Opus 4.8、Sonnet 4.6） | 1,024 |

恰好达到门槛即可缓存。短断点不单独读写，但仍计入后续达标的前缀。例如门槛为 1,024 时，
前 900 个 Token 标记 1 小时，再追加 124 个标记 5 分钟，首次创建的 1,024 个均按 5 分钟计。
分档参考 `TsinHzl/kiro2cc-proxy` 的断点模拟规则，不用于改写上游返回的精确用量。

`/v1/messages` 和 `/cc/v1/messages` 在能够确定模拟写入时长时，会在最终 `usage.cache_creation`
中返回 `ephemeral_5m_input_tokens` 与 `ephemeral_1h_input_tokens`。流式请求以 `message_delta`
为准。两项之和等于 `cache_creation_input_tokens`，不要再把明细加到输入总量里。
`cache_control: {"type":"ephemeral"}` 默认 5 分钟，指定 `"ttl":"1h"` 为 1 小时；
混用时 1 小时断点要排在 5 分钟断点之前。只有未命中的新增部分参与拆分。

模型驱动的 Web Search 按轮计算后累加；若某轮上游返回正数写入量却没有时长明细，
整次请求只返回创建总量，不用本地估计填补上游时长。仅调用搜索工具的直搜不模拟模型缓存。
管理后台的请求日志显示已知的两档写入量，旧记录有写入但没有明细时显示「未分时长」。

模拟计量同时区分实际选中的上游凭据 ID、客户端 Key、会话、模型与前缀。请求从 A 重试到 B 时，
会重新查 B 的记录；切回 A 时仍可复用 A 在有效期内的记录。多个实例共用 Redis 时，应使用
相同的凭据 ID 与账号映射。升级后，旧版未区分账号的记录不会被复用，首次读取为 0 属正常现象。

请求成功后才写入或续期。失败、中断、拒答不会更新记录；上游返回精确用量的轮次直接采用该用量，
也不会写入模拟记录。多轮模型搜索可在同一请求内复用已完成轮次的记录，整次成功后才对其他请求可见。

如果 DSH 等客户端一直显示缓存命中率为 0%，先确认运行版本已包含 [#145](https://github.com/ZyphrZero/kiro.rs/pull/145)
（v0.9.7 已包含），并确认 `cacheMeteringEnabled` 未被关闭（默认开启）。当前实现中，
`id=0` 系统 Key 缺少可识别的 `metadata.user_id` 会话标识时，会根据系统提示和第一条
user 消息派生隔离种子；缺少会话标识本身不会再导致跳过估算。仍需请求带有有效的
`cache_control` 断点，并在 TTL 内重复使用可匹配的前缀，才有机会记为命中；首次请求
读缓存为 0 属于正常现象。持续为 0 时，可结合下方 miss 原因排查。

### Prompt cache 计量容量选型

`CacheMeter` 是一张定容表。写入速率为 `W` 条/秒时，一条 entry 的实际存活期是

```text
T_eff = min(C / W, TTL)
```

`C < W × TTL` 时 TTL 完全失效，命中率由容量而不是 TTL 决定，表现为 `cache_read`
随负载**无声衰减**。上游每请求最多写 4 条断点、默认 TTL 300 秒，所以容量应满足：

```text
C >= peak_req_per_sec × entries_per_req × TTL_secs
```

默认 `262144` 支撑约 `262144 / (4 × 300) ≈ 218 req/s`，内存约 16–24MB
（单条按 64 字节估算）。上界 `8388608` 约 512MB —— 那是「再大就该上 Redis
共享层而不是堆内存」的界线，不是推荐值。改过切段策略、`entries_per_req`
远大于 4 的部署，按公式自行调高。

容量、落盘开关、落盘间隔、miss 诊断开关**启动时固定，运行时不可改**：
改容量会立即触发一次大规模淘汰，不适合做热调旋钮。改这些 = 改 `config.json`
（或环境变量）+ 重启。Admin API `GET /api/admin/cache-metering` 只读暴露当前生效值。

环境变量（优先级：`config.json` 显式值 > 环境变量 > 内置默认）：

| 环境变量 | 对应字段 | 默认 |
|---|---|---:|
| `KIRO_RS_CACHE_CAPACITY` | `cacheMeteringCapacity` | `262144` |
| `KIRO_RS_CACHE_PERSIST` | `cacheMeteringPersistEnabled` | `false` |
| `KIRO_RS_CACHE_FLUSH_INTERVAL_SECS` | `cacheMeteringFlushIntervalSecs` | `300` |
| `KIRO_RS_CACHE_MISS_DIAGNOSTICS` | `cacheMeteringMissDiagnostics` | `true` |

数值解析失败、为 `0` 或为空串都视为「未表态」并打一条 warn，回落到下一优先级，不会中止启动。

#### 怎么判断该不该调容量

后台任务每 60 秒输出一行（本周期无任何增量时不输出）：

```text
cache_meter stats entries_len=13421 capacity=262144 hits=90120 misses=10213 evicted=0 expired=240311
  miss_no_entry=8120 miss_expired=1900 miss_evicted=13 miss_no_breakpoint=180 miss_no_seed=0 tombstone_clears=0
```

- `miss_evicted` 持续非零 + `entries_len` 贴着 `capacity` → **容量不够**，按上面的公式调高。
- `miss_expired` 占多数、`evicted=0` → 是真实 TTL 过期，调容量没用。
- `miss_no_breakpoint` 占多数 → 请求没有有效的 `cache_control` 断点，与容量无关。
- `miss_no_seed` → 保留的隔离种子缺失诊断。当前实现的种子生成路径均有回退，
  系统 Key 缺少会话标识也会使用派生种子，正常不应增加此计数；若仍增加，先核对
  实际运行版本和日志所属实例，调大容量不能解决。

单条 miss 的归因还会在 `RUST_LOG=debug` 下输出：有断点的请求按断点逐条打
`cache_meter miss block_idx=.. reason=Absent|Expired|Evicted`（一个断点最多一条，
单请求最多 4 条）；整条请求级的两种原因打 `cache_meter miss reason=no_breakpoint`
与 `cache_meter miss reason=no_seed`。五种原因都可在 debug 日志里看到。

> 计数口径：**一个断点只记一次账**。lookback 会向后探最多 20 个 hash，
> 「深层没有、浅层命中」是正常的部分前缀命中，只记 1 次 `hits`，不会同时产生
> 一堆 `misses` —— 否则命中率报表会被探测次数稀释。

#### 升级提示：快照默认不再落盘

`cacheMeteringPersistEnabled` 默认为 `false`，即**默认不再读写 `cache_metering.json`**。
依据：计量 TTL 只有 300 秒，快照只在重启后 5 分钟内有价值，而容量调大后单次全量
JSON 重写的代价线性放大。关闭时启动不读该文件、运行与退出都不写该文件，
也**不会删除**已有文件（留给回滚）。需要原行为显式写：

```json
{ "cacheMeteringPersistEnabled": true }
```

快照格式仍是 JSON（未换二进制）：默认关闭后这条路径不再是热点，换格式要带
迁移与兼容分支，收益不抵复杂度。旧版本写的快照文件可直接被新版本加载。

<a id="admin-ui"></a>
## 🖥️ Admin UI

启用 `adminApiKey` 后访问 `/admin`。当前页面：

- 概览：整体请求量、token、模型分布、凭据贡献。
- 凭据管理：添加、登录、重登、删除、禁用、优先级、余额、模型列表、超额开关、代理绑定。
- 客户端 Key：创建、编辑、禁用、轮换、删除、分组绑定和重置统计；系统 Key 不可删除但可轮换。
- 请求日志：查询 `traces.db`，查看失败原因、状态码、凭据尝试链路和 token 用量。

凭据管理工具栏提供“隐私”开关，默认关闭，选择会保存在当前浏览器。开启后，卡片、列表及悬浮提示会隐藏邮箱、API Key、代理地址、Profile ARN、分组、来源和自定义备注，搜索内容也会遮蔽；需要显示账号明文的单账号编辑、重登、Token 导入和失败日志入口需先关闭防护。该功能仅用于页面展示脱敏，不修改凭据、接口返回或导出内容，也不替代访问控制；其他页面和管理弹窗不在此开关的保护范围内。

凭据卡片和列表同时展示“今日请求数”和“实时 RPM”，每 5 秒批量刷新一次。统计沿用用量日志的请求完成口径，包含成功和失败，归属最终记录的凭据，不重复计算同一请求的重试次数；“今日”按服务端本地日期计算，RPM 为最近 60 秒完成的请求数，与 RPM 限流开关无关。运行中的长请求会在结束后计入，重启时从保留的用量日志恢复。加载中或查询失败显示“—”，失败时提供重试提示，不会冒充零请求。此功能需要同步更新并重启后端，以提供 `/api/admin/stats/credential-activity` 接口。

### 客户端 Key 计费

在「客户端 Key」的新建或编辑弹窗选择计费方式：

- **按积分计费**（默认）：使用 `totalCredits` 与 `maxCredits` 比较，保持旧版行为。
- **按有效调用次数计费**：请求成功完成并结算后，`totalSuccessfulCalls` 增加 1，与 `maxCalls` 比较。鉴权失败、参数错误、上游错误、生成过程中断，以及模型列表查询、Token 计数不计费。普通的工具调用回复属于成功请求；内部重试、多轮 WebSearch 和压缩恢复不会重复计次，压缩必须最终生成有效摘要才计次。
- 两种模式只按各自的额度拦截，不叠加限制；Token 和上游 credits 统计仍保留。`totalCalls` 仍表示鉴权放行次数，**不能当作有效调用量**。
- 上限留空 / `null` 表示不限制，`0` 表示禁止调用。达到上限返回 HTTP 429。检查发生在请求进入时，已放行的并发请求仍会结算，可能超过上限；这不是预占式硬限额，也不提供多进程共享额度。
- 切换模式或轮换 Key 不清零统计；「重置统计」会清零有效调用数及原有用量。旧数据默认使用积分模式，有效调用数从升级后开始累积，不根据历史 `totalCalls` 推算。系统 Key `id=0` 同样累计成功用量。

Admin API 创建示例（`POST /api/admin/client-keys` 请求体）：

```json
{"name":"团队 A 次数包","billingMode":"calls","maxCalls":1000}
```

`PUT /api/admin/client-keys/{id}` 可使用 `{"billingMode":"calls","maxCalls":2000}` 修改次数额度；提供 `billingMode` 时，`maxCalls` 为 `null` 或省略均表示取消次数上限。仅更新名称、描述或分组时不改变计费配置。切换回积分模式传 `billingMode: "credits"`，积分额度仍由 `/api/admin/client-keys/{id}/max-credits` 设置。这里只管理计费用量和额度，不处理货币单价或支付。

Admin 还提供：

- Social 登录和 IdC / Enterprise 登录流程。
- 全局代理设置和代理池健康检查。
- 负载均衡模式配置。
- 账号级 429 限流故障转移配置。
- 按请求作用域和凭据隔离的自愈治理（403 封禁识别 / 冷却 / 连续上限，状态跨重启保留）。
- trace / usage log 保留策略。
- 在线更新、自动更新和回退。

<a id="proxy-region"></a>
## 代理和 Region

### Region 优先级

Token 刷新：

```text
credential.authRegion -> credential.region -> config.authRegion -> config.region
```

API 请求：

```text
credential.apiRegion -> credential.region -> config.apiRegion -> config.region
```

仅配置凭据 `region` 时，Token 刷新和 API 请求都默认使用该区域。需要分开设置时，使用凭据级 `authRegion` 和 `apiRegion`；`authRegion` 本身不作为 API 请求区域的回退值。

部分 REST / 管理类上游接口只在 `us-east-1` 和 `eu-central-1` 提供服务，代码会按账号区域选择候选端点并在必要时回退。

<a id="api-domain"></a>
### 上游域名

`apiDomain` 决定对话（`generateAssistantResponse`）和 MCP（WebSearch）请求的 host：

| 值 | host | 说明 |
|---|---|---|
| `amazonaws`（默认） | `q.{apiRegion}.amazonaws.com` | 原有行为 |
| `kiro` | `runtime.{apiRegion}.kiro.dev` | 新版 Kiro IDE / Kiro CLI 使用的域名；官方客户端只内置 `us-east-1`、`eu-central-1` 等少数区域 |

用量、模型列表、Profile 查询及偏好设置随域名选择切换：`kiro` 使用 `management.{region}.kiro.dev`，`amazonaws` 使用 `q.{region}.amazonaws.com`，只保留域内区域回退。Token 刷新不受影响。切换及失败回滚均清空模型缓存，旧的在途请求不会回填缓存，但原调用仍可能收到旧域响应。已有持久化 Profile ARN 保留，不会自动重新选取；首次发现则使用当前域。可在 Admin 面板「调度设置 → 上游域名」切换，或调用 `PUT /api/admin/config/api-domain`（Body：`{"domain":"kiro"}`），立即生效并写回 `config.json`，无需重启。

### 代理优先级

```text
credential.proxyUrl -> config.proxyUrl -> direct
```

凭据级 `proxyUrl` 填 `direct` 表示即使配置了全局代理也直连。

支持：

- `http://host:port`
- `https://host:port`
- `socks5://host:port`

### 代理自动检测与轮换

代理池巡检每 5 分钟执行一轮，也可在代理池弹窗点「全部检测」手动触发。一轮巡检包含三步：

1. **自动检测**：把凭据实际在用、但未登记到代理池的代理（含全局代理）登记进池，标记为
   `autoDetected`，纳入后续探测范围。未登记的代理没有探测记录，不会被判定为不可用。
2. **健康探测**：并发探测所有已启用条目，以及此前被自动禁用的条目。连续失败达 3 次的
   代理自动禁用；自动禁用的代理恢复连通后自动重新启用。手动禁用的条目不参与探测，
   也不会被自动启用。
3. **自动轮换**：使用被判定不可用代理的凭据改用池内其它可用代理。已禁用的凭据不
   参与调度，因此跳过不轮换。

自动发现的代理按其实际认证信息分别探测；认证信息只保存在运行时，不复制到代理池文件。
自动发现且需要认证的代理只用于其原有凭据，不会作为可分配代理复制给其他凭据；若要共享，
请在代理池中显式配置可共享的代理。

`proxyAutoRotateEnabled` 关闭时只做探测，不改写任何凭据。

无可用代理时的行为由 `proxyDirectFallbackEnabled` 决定：

- `false`（默认）：凭据保持原代理配置，请求继续失败直至代理恢复，避免真实出口 IP 意外暴露。
- `true`：凭据临时直连并保留原代理配置及认证；原代理恢复或池内出现其它可用代理后自动改回代理。管理页面会标记临时直连状态。

手动修改某个凭据的代理会清除自动轮换标记，此后自动轮换不再回收改写该凭据，直到它的
代理再次被判定不可用。

如果 `rustls` 环境下代理或证书行为异常，可以在 `config.json` 中切到：

```json
{
  "tlsBackend": "native-tls"
}
```

<a id="load-balancing-failover"></a>
## 负载均衡与故障转移

`loadBalancingMode` 支持：

- `priority`：优先使用 priority 数字最小的可用凭据。
- `balanced`：在可用凭据之间均衡分配。

故障处理：

- 单凭据连续 API 失败会增加失败计数，达到阈值后跳过。
- 402 / quota exhausted 会禁用该凭据并切换。
- 401 / 403 中识别到 bearer token 失效时，会对该凭据强制刷新一次 token 后重试。
- USER/CREDIT 请求限流和 suspicious activity 429 可触发账号级冷却并切换凭据。默认首次命中即冷却；`accountThrottleMinHits` 设为 2 以上时，同一凭据在 `accountThrottleHitWindowSecs` 窗口内累计达到该次数才冷却，前几次按 `accountThrottleRetryDelayMs` 退避重试，成功或窗口过期会清零计数。
- `INSUFFICIENT_MODEL_CAPACITY` 等容量类 429 不切换凭据，可配置是否在当前凭据上退避重试。
- 400 客户端请求错误不会切换凭据。
- 网关超时和部分不可恢复错误会快速失败，避免一次请求内无限放大重试。

<a id="updates-release"></a>
## 在线更新和发布

发布 tag `vX.Y.Z` 会触发 Release workflow：

- 校验 `Cargo.toml` 版本和 tag 一致。
- 构建 Admin UI。
- 构建多平台二进制。
- 生成 `SHA256SUMS.txt`，从 `CHANGELOG.md` 提取该版本说明并创建 GitHub Release。

Docker Hub 推送默认关闭。仅当维护者配置好 Docker Hub 发布凭据并将仓库变量 `PUBLISH_DOCKERHUB` 设为 `true` 时，发布流程才会推送多架构镜像。原项目的 Docker Hub 标签不包含本仓库的改动。只读容器应通过替换镜像升级，保持容器内自动更新关闭。

容器内在线更新会下载对应平台二进制并替换当前可执行文件；替换后进程退出，由 Docker `restart: unless-stopped` 拉起新进程。回退依赖本地 `<exe>.backup`。

<a id="development"></a>
## 开发

常用命令：

```bash
# 后端测试
cargo test

# 前端构建
pnpm --dir admin-ui run build

# 后端 release 构建
cargo build --release --locked

# 开启 debug 日志
RUST_LOG=debug ./target/release/kiro-rs
```

发布前建议：

```bash
cargo test
pnpm --dir admin-ui run build
git diff --check
```

<a id="project-structure"></a>
## 目录结构

```text
.
├── src/
│   ├── anthropic/      # Anthropic API 兼容层
│   ├── kiro/           # Kiro / Amazon Q 上游、token、endpoint、event-stream
│   ├── admin/          # Admin API、用量、trace、代理池、在线更新
│   ├── admin_ui/       # 嵌入式 Admin UI 静态资源路由
│   ├── model/          # CLI 参数和 config.json 模型
│   ├── common/         # 通用鉴权工具
│   ├── image_resize.rs # 图片缩放与 token 估算
│   ├── token.rs        # count_tokens 估算和远程 count_tokens 调用
│   └── main.rs         # 入口
├── admin-ui/           # React Admin UI
├── .github/workflows/  # build、docker、release workflows
├── docker-compose.yml
├── Cargo.toml
└── CHANGELOG.md
```

<a id="license"></a>
## License

见 [LICENSE](LICENSE)。

<a id="community"></a>
## 💬 社区支持

欢迎到 [linux.do](https://linux.do/) 交流、分享和反馈。

也欢迎加入 [Telegram 讨论群组：kiro.rs](https://t.me/+SXAjVkZDWFUyMWVl)。

<a id="acknowledgements"></a>
## 🙏 致谢

本项目的实现离不开社区项目和反馈的帮助：

- [hank9999/kiro.rs](https://github.com/hank9999/kiro.rs)
- [kiro2api](https://github.com/caidaoli/kiro2api)
- [proxycast](https://github.com/aiclientproxy/proxycast)
- [Kiro-account-manager](https://github.com/chaogei/Kiro-account-manager)

感谢所有 issue、PR、测试和部署反馈的贡献者。
