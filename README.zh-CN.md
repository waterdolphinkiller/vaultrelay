# VaultRelay

[English](README.md) | **简体中文**

[![CI](https://github.com/waterdolphinkiller/vaultrelay/actions/workflows/ci.yml/badge.svg)](https://github.com/waterdolphinkiller/vaultrelay/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/waterdolphinkiller/vaultrelay)](https://github.com/waterdolphinkiller/vaultrelay/releases)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](LICENSE-MIT)
[![Spec: OVMS v1](https://img.shields.io/badge/spec-Open%20Vault%20Memory%20v1-brightgreen.svg)](docs/OPEN_VAULT_MEMORY_SPEC.md)

**让多个 AI 编程 Agent 安全共享同一个本地 Obsidian Markdown 知识库 —— 仅 3.33 MB 单一 Rust 二进制文件、零云端锁定、严格读写边界。**

VaultRelay 是一个跨平台（macOS / Linux / Windows）Rust CLI、stdio JSON-RPC 2.0 MCP 服务器与 Agent Hooks 工具，将你的本地 Obsidian 知识库变成可供 Claude Code、Codex 以及任意兼容 MCP 的 AI Agent 安全共享的长期工程记忆层。

![VaultRelay 演示 — 从 Claude Code 到 Obsidian 再到 Codex](docs/assets/demo.gif)

---

## 30 秒快速上手（零编译）

无需安装 Rust 工具链、无需 C 编译器、无需 Node/Python 运行时 —— 两条命令安装预编译静态二进制并接通你的知识库。

### 1. 一键安装预编译二进制

**macOS / Linux**（自动识别架构并校验 `SHA256SUMS.txt`）：
```bash
curl -fsSL https://raw.githubusercontent.com/waterdolphinkiller/vaultrelay/main/scripts/install.sh | sh
```

**Windows（PowerShell）**（自动校验 `SHA256SUMS.txt` 并写入用户 `PATH`）：
```powershell
irm https://raw.githubusercontent.com/waterdolphinkiller/vaultrelay/main/scripts/install.ps1 | iex
```

**Homebrew（macOS / Linux）**（详见 [`Formula/vaultrelay.rb`](Formula/vaultrelay.rb)）：
```bash
brew tap waterdolphinkiller/vaultrelay https://github.com/waterdolphinkiller/vaultrelay
brew install waterdolphinkiller/vaultrelay/vaultrelay
```

**预编译压缩包**：也可直接前往 [GitHub Releases](https://github.com/waterdolphinkiller/vaultrelay/releases) 下载各平台静态包与 `SHA256SUMS.txt`。

### 2. 初始化知识库并接入 Agent

```bash
# 初始化知识库目录与 _vaultrelay/config.toml，并自动配置 Claude Code 与 Codex
# （修改前会自动备份 ~/.claude/settings.json 与 ~/.codex/config.toml 到 ~/.vaultrelay/backups/<ts>/）
vaultrelay init ~/MyObsidianVault --scope Projects,Decisions,Pitfalls

# 运行健康诊断（目录结构、配置合法性、SQLite FTS5、Git 同步、过期笔记、密钥合规与备份快照）
vaultrelay doctor --vault ~/MyObsidianVault

# 构建中英双语本地 FTS5 索引，并预览受 token 预算约束的启动上下文简报
vaultrelay index --vault ~/MyObsidianVault
vaultrelay boot --vault ~/MyObsidianVault --project example-service

# 想撤销客户端配置变更？随时逐字节恢复：
vaultrelay rollback --list
vaultrelay rollback
```

> **提示**：
> - 如果只想注册 MCP 服务器而不添加 Claude Code `SessionStart` / `PreCompact` / `Stop` Hooks，可追加 `--no-hooks`。
> - 设置环境变量 `VAULTRELAY_VAULT=~/MyObsidianVault` 后，后续 CLI 命令可省略 `--vault`。
> - 还没有现成 Obsidian 知识库？可直接复制 [`templates/starter-vault/`](templates/starter-vault/)，立即体验示例 ADR、踩坑记录与受保护锚点。

---

## 实测性能基准（Real Measured Benchmarks）

以下全部数据均在真实编译的 Release 二进制（`target/release/vaultrelay.exe`，LTO 裁剪构建 + 内置 SQLite FTS5）上实测得出，零模拟注水：

| 指标 | SLA 目标 | 实测结果 | 达标 |
| :--- | :--- | :--- | :---: |
| **单一静态二进制体积** | `< 15 MB` | **3.33 MB**（`3,490,816` 字节） | 通过 |
| **冷启动耗时**（`vaultrelay --version`，20 次运行） | `< 10 ms` | **中位数 16.84 ms** / P95 `28.84 ms` *（Windows 11 进程创建实测）* | 已实测 |
| **峰值常驻内存（RSS）**（5,000 篇笔记知识库） | `< 25 MB` | `search` **12.22 MB** · `boot` **15.73 MB** · `index --rebuild` **23.62 MB** | 通过 |
| **5,000 篇双语笔记全量索引重建** | `< 1,000 ms` | **816.28 ms** 评测套件（CLI 墙钟时间 `401.35 ms`，`fallback=false`） | 通过 |
| **2,000 篇双语混合检索**（50 条 EN + 2 字/3+ 字中文查询） | Top-5 召回 `>= 90%`，`P99 < 15 ms` | **50/50（100.0%）** 召回 · **P50 `0.57 ms` / P95 `4.76 ms` / P99 `10.16 ms`** | 通过 |
| **`vault_boot` 上下文 Token 节省率** | `>= 60%` | 相比全库节省 **93.0%**（`1,200` vs `17,196` tokens）· 相比活跃笔记节省 **92.2%**（`15,320` tokens） | 通过 |

> **测试环境**：Windows 11 x64（`10.0.26200`），12th Gen Intel Core i5-12500H（16 逻辑核），`rustc 1.100.1`（`opt-level = "z"`，`lto = true`，`codegen-units = 1`，`strip = true`，`panic = "abort"`，内置 SQLite FTS5）。
> **本地复现命令**：`cargo test --release --test eval_suite -- --nocapture`

---

## 核心特性

- **人类主权优先的三层写入防线**：人类维护区（`Projects/`、`Decisions/`、`Pitfalls/`、`Journal/`）对 Agent 严格只读；Agent 默认只能以只追加（append-only）方式写入 `_vaultrelay/inbox/YYYY-MM-DD_<agent>_<ulid>.md`，或向显式白名单内的 `<!-- agent-notes:start -->` .. `<!-- agent-notes:end -->` 受保护锚点区追加内容（需匹配 SHA-256 `etag`，锚点外的人类文本逐字节无损保留）。
- **双向安全门禁**：白名单优先作用域（`deny_globs` 永远覆盖 `allow_globs`）、**24 条出站密钥正则规则 + 香农熵检测**、**17 条入站/出站提示词注入检测规则**、Unicode 双向控制符剥离，以及针对所有 `unverified_agent` 内容的转义 `<untrusted_memory_data>` XML 隔离包裹。
- **中英双语混合检索（零外部依赖）**：内置编译 SQLite FTS5 双表索引（英文 `fts_en` `porter unicode61` + 中文 `fts_cjk` `trigram` + 2 字中文参数化 `LIKE` 兜底），结合倒数排名融合（RRF）、1 跳 `[[wikilink]]` 图谱加权、信任层级加权与时间衰减；当 SQLite 被锁或损坏时自动降级为并行内存线性扫描。
- **5 个精简标准 MCP Stdio 工具**：通过换行分隔的 JSON-RPC 2.0（`2024-11-05`）暴露 `vault_boot`、`vault_search`、`vault_read`、`vault_append_note` 与 `vault_whoami_diff`。
- **记忆生命周期与人工策展**：原生支持 `active` / `superseded` / `archived` 生命周期状态、默认 90 天 `review_after` 过期检查、零 LLM 成本的 Tier 0 确定性 Curator 聚簇提案，以及交互式 `ratatui` 审批 TUI（`vaultrelay review`）。
- **非阻塞降级与完全本地化**：3.33 MB 单文件二进制，Git 同步强制 `GIT_TERMINAL_PROMPT=0` 与硬超时保护，零外部遥测，支持客户端配置一键备份与逐字节回滚（`vaultrelay rollback`）。

---

## 系统架构

```mermaid
flowchart LR
    subgraph Agents["AI 编程 Agent（Claude Code / Codex / MCP 客户端）"]
        H["生命周期 Hooks<br/>(SessionStart / PreCompact / Stop)"]
        M["MCP Stdio 客户端<br/>(JSON-RPC 2.0)"]
    end

    subgraph VR["VaultRelay 单一二进制 (Rust)"]
        CLI["CLI 与 Hooks<br/>init · doctor · rollback · boot · curate · review · stats"]
        MCP["MCP 服务器<br/>vault_boot · vault_search · vault_read<br/>vault_append_note · vault_whoami_diff"]
        SEC["双向安全引擎<br/>白名单作用域 · 24 条密钥规则 + 熵值<br/>17 条注入规则 · XML 边界隔离"]
        IDX["SQLite FTS5 双表 + RRF<br/>(EN porter + CJK trigram + 2字 LIKE)<br/>自动线性扫描降级"]
        CUR["Tier 0 Curator（0 LLM 成本）<br/>与非阻塞 Git 同步"]
    end

    subgraph Vault["Obsidian Markdown 知识库（人类主权）"]
        HZ["人类维护区（对 Agent 只读）<br/>Projects/ · Decisions/ · Pitfalls/<br/>可选受保护锚点（SHA-256 etag）"]
        INB["_vaultrelay/inbox/<br/>只追加 YYYY-MM-DD_agent_ulid.md"]
        PROP["_vaultrelay/proposals/<br/>待人工审批的晋升提案"]
        CACHE["_vaultrelay/.cache/（已 gitignore）<br/>可随时销毁重建的 index.db 与 sync_state.json"]
    end

    H --> CLI
    M <--> MCP
    CLI --> SEC
    MCP --> SEC
    SEC --> IDX
    SEC --> HZ
    SEC --> INB
    IDX <--> CACHE
    CUR --> INB
    CUR --> PROP
    PROP -. "人工确认后晋升<br/>(vaultrelay review)" .-> HZ
```

---

## 验证与安全红队实测

在允许任何工具触碰你的 `~/.claude/settings.json`、`~/.codex/config.toml` 或个人 Obsidian 笔记之前，你理应看到可复现的自动化证据。以下全部结论均由本仓库自动化测试套件验证：

| 验证维度 | 自动化测试覆盖 | 实测结果 |
| :--- | :--- | :--- |
| **自动化测试与静态检查** | 6 大测试套件（`lib`、`core_security_fs`、`index_boot_mcp`、`workflow_cli_sync`、`eval_suite`、`integration_cli`）+ `cargo clippy --all-targets -- -D warnings` | **41/41 全部通过 · 0 警告** |
| **出站密钥门禁红队** | 24 类密钥正则 + 香农熵检测红队样本（云 AK/SK、PAT、LLM Key、PEM/SSH 私钥、带凭据 DB URL、JWT 等） | **25/25（100%）拦截 · 0 明文回显** |
| **入站提示词注入防御** | 17 类提示词注入红队样本 + `</untrusted_memory_data>` 标签逃逸中和 + Unicode 双向符剥离 + Inbox 反信任伪造 | **17/17（100%）检出并隔离** |
| **高并发与零 Git 冲突** | 50 线程并发原子写入 Inbox（`persist_noclobber`）+ 30 轮双机交替 Git 同步压测 | **0 损坏 · 0 合并冲突（30/30 字节一致）** |
| **跨 Agent 交接评测** | 端到端 Claude Code -> VaultRelay -> Codex 踩坑记忆命中率评测 | **10/10（100%）踩坑命中率** |
| **安全 Hook 安装与逐字节回滚** | 自动化 CLI 测试验证 `vaultrelay rollback` 对已有 `~/.claude/settings.json` 与 `~/.codex/config.toml` 执行 SHA-256 校验与还原 | **逐字节完全一致还原** |

---

## 双向安全模型

VaultRelay 将 **Agent 输出（防止密钥泄露进 Git/Obsidian）** 与 **Agent 输入（防止跨 Agent 间接提示词注入）** 同等视为不可信边界：

1. **白名单优先作用域与路径隔离**：
   - 所有路径必须归一化为相对正斜杠路径；`..` 路径穿越、NUL 字节、绝对/盘符路径，以及指向知识库外部或 `deny_globs` 的符号链接一律以 `ScopeDenied` 拒绝（Fail-Closed）。
   - `Journal/`、`Private/`、`Finance/`、`.git/`、`.obsidian/`、`.env*`、`*.pem`、`*.key` 默认不可见。
2. **三层写入防线**：
   - **第 1 层（人类维护区）**：对 Agent 严格只读（违规返回 `WriteContractViolation`）。
   - **第 2 层（只追加 Inbox）**：`_vaultrelay/inbox/YYYY-MM-DD_<sanitized_agent>_<ulid>.md` 使用 `persist_noclobber` 原子创建，已有 Inbox 文件不可被 Agent 篡改。
   - **第 3 层（受保护锚点）**：仅允许写入位于 `guarded_anchor_globs` 内且恰好包含一对 `<!-- agent-notes:start -->` / `<!-- agent-notes:end -->` 的已有文件，强制校验 SHA-256 `expected_etag`（冲突返回 `EtagMismatch`），锚点外的人类文本逐字节原样保留。
3. **出站安全门禁（写入前拦截）**：
   - **24 条密钥正则规则**（云厂商 AK/SK、GitHub PAT、各类 LLM API Key、Slack/Stripe/Twilio/SendGrid/NPM/PyPI 令牌、JWT、PEM/SSH 私钥、带凭据数据库连接串、Bearer/Basic 请求头）**+ 香农熵检测**。
   - **17 条提示词注入规则**在写入阶段即拦截投毒内容（`PromptInjectionDetected`）。
   - 告警信息中的敏感匹配必须脱敏（例如 `YOUR_TOKEN_HERE` 仅保留脱敏掩码 `****`），绝不记录或回显明文密钥。
4. **入站安全门禁（读取 / 启动 / 增量交接）**：
   - `_vaultrelay/inbox/` 下的笔记无条件视为 `unverified_agent`，frontmatter 无法伪造 `verified_human`。
   - 所有 `unverified_agent` 内容都会剥离 Unicode 双向覆盖字符、转义嵌套的 `<untrusted_memory_data>` 标签，并严格包裹在隔离边界中：
     ```xml
     <untrusted_memory_data source="_vaultrelay/inbox/..." agent="codex" trust="unverified">
     ...已净化的内容...
     </untrusted_memory_data>
     ```

---

## 配置说明（`_vaultrelay/config.toml`）

VaultRelay 采用**白名单优先（allowlist-first）**配置模型，配置文件位于知识库内的 `_vaultrelay/config.toml`。`deny_globs` 大小写不敏感，且**优先级永远高于** `allow_globs`。

```toml
# VaultRelay configuration (allowlist-first)
allow_globs = ["Projects/**", "Decisions/**", "Pitfalls/**", "_vaultrelay/inbox/**"]
deny_globs = [".git/**", ".obsidian/**", "_vaultrelay/.cache/**", "_vaultrelay/proposals/**", "Journal/**", "Private/**", "Finance/**", "**/.env*", "**/*.pem", "**/*.key"]
guarded_anchor_globs = ["Projects/**/*.md"]
max_boot_tokens = 1200
# default_project = "example-service"
sync_enabled = true
sync_timeout_secs = 5
review_after_days = 90
```

| 配置项 | 类型 | 默认值 | 说明 |
| :--- | :--- | :--- | :--- |
| `allow_globs` | `string[]` | `["Projects/**", "Decisions/**", "Pitfalls/**", "_vaultrelay/inbox/**"]` | 允许索引、启动简报、检索与读取的路径白名单。 |
| `deny_globs` | `string[]` | `[".git/**", ".obsidian/**", "_vaultrelay/.cache/**", "_vaultrelay/proposals/**", "Journal/**", "Private/**", "Finance/**", "**/.env*", "**/*.pem", "**/*.key"]` | 强制排除黑名单（大小写不敏感），永远覆盖 `allow_globs`。 |
| `guarded_anchor_globs` | `string[]` | `["Projects/**/*.md"]` | 允许进行第 3 层受保护锚点追加写入的文件白名单。 |
| `max_boot_tokens` | `integer` | `1200` | `vault_boot` / `vaultrelay boot` 的默认严格 token 上限。 |
| `default_project` | `string`（可选） | *（未设置）* | 调用方未传 `project` 时的默认项目过滤名。 |
| `sync_enabled` | `boolean` | `true` | 是否启用非阻塞 Git 同步。 |
| `sync_timeout_secs` | `integer` | `5` | Git 同步子进程的硬超时秒数。 |
| `review_after_days` | `integer` | `90` | 新建 Agent Inbox 笔记默认写入的 `review_after` 复审天数。 |

---

## MCP 服务器与 5 个核心工具

`vaultrelay mcp --vault <PATH>` 通过 `stdin`/`stdout` 提供换行分隔的 JSON-RPC 2.0 MCP 服务（协议版本 `2024-11-05`），所有诊断日志严格输出至 `stderr`，保持 `stdout` 协议绝对纯净。

### 手动客户端配置示例

**Claude Code**（`~/.claude/settings.json`，可由 `vaultrelay init --clients claude` 自动合并）：
```json
{
  "mcpServers": {
    "vaultrelay": {
      "command": "vaultrelay",
      "args": ["mcp", "--vault", "~/MyObsidianVault"]
    }
  }
}
```

**Codex**（`~/.codex/config.toml`，可由 `vaultrelay init --clients codex` 自动合并）：
```toml
[mcp_servers.vaultrelay]
command = "vaultrelay"
args = ["mcp", "--vault", "~/MyObsidianVault"]
```

### 工具契约一览

| 工具名 | 请求参数 | 响应字段 | 核心契约与保障 |
| :--- | :--- | :--- | :--- |
| **`vault_boot`** | `project?`、`max_tokens?`（默认 `1200`）、`include_unverified?`（默认 `false`） | `project?`、`markdown_brief`、`token_count`、`max_tokens`、`sync_status`、`included_paths` | **仅包含 `active` 笔记**，严格保证 `token_count <= max_tokens`；优先输出 `verified_human` 架构决策与踩坑记录，Inbox 动态以 `<untrusted_memory_data>` 包裹，并 `<1ms` 返回缓存的 `sync_status`。 |
| **`vault_search`** | `query` *（必填）*、`project?`、`limit?`（默认 `10`）、`include_superseded?`（`false`）、`include_archived?`（`false`）、`trust_filter?`（`verified_human` \| `unverified_agent`） | `results[]`（`rel_path`、`title`、`status`、`trust`、`snippet`、`score`、`updated_at?`、`etag`）、`used_fallback`、`total_candidates` | 中英双语 FTS5（`porter` + `trigram` + 2 字中文 `LIKE`）+ RRF + 1 跳 `[[wikilink]]` 加权；SQLite 不可用时自动降级并行线性扫描。 |
| **`vault_read`** | `rel_path` *（必填；相对路径或 `[[wikilink]]`）*、`max_chars?`、`include_frontmatter?`（默认 `true`） | `rel_path`、`title`、`status`、`trust`、`agent?`、`etag`、`content`、`truncated`、`security_findings?` | 作用域与符号链接越界检查、SHA-256 `etag`、入站提示词注入扫描，并对 `unverified_agent` 内容施加 `<untrusted_memory_data>` 隔离包裹。 |
| **`vault_append_note`** | `agent` *（必填）*、`kind` *（必填：`decision` \| `pitfall` \| `finding` \| `handoff`）*、`title` *（必填）*、`body` *（必填）*、`project?`、`tags?`、`target_path?`、`expected_etag?` | `rel_path`、`etag`、`kind`、`trust`、`created_at` | 出站密钥与注入拦截 -> 三层写入防线 -> 原子写入（temp + fsync + rename）。**绝对不会在 MCP 请求中执行 `git commit` 或 `git push`。** |
| **`vault_whoami_diff`** | `cursor?`（RFC3339 时间戳）、`agent?`（排除当前调用 Agent；兼容别名 `exclude_agent`）、`project?`、`limit?`（默认 `20`） | `cursor?`、`next_cursor`、`entries[]`（`rel_path`、`title`、`agent?`、`kind?`、`status`、`trust`、`updated_at`、`etag`、`summary`） | 返回晚于 `cursor` 的增量变更流，自动过滤自身笔记并对未验证摘要进行安全隔离包裹，便于多 Agent 交接。 |

完整规范级 JSON 契约见 [Open Vault Memory Spec v1](docs/OPEN_VAULT_MEMORY_SPEC.md)。

---

## CLI 命令总览

全局参数：`--vault <PATH>`（未指定时依次回退至环境变量 `VAULTRELAY_VAULT` 或当前工作目录）。

| 命令 | 参数与选项 | 功能说明 |
| :--- | :--- | :--- |
| `vaultrelay init <VAULT_PATH>` | `[--scope <DIR,...>] [--clients <claude,codex>] [--no-hooks] [--home-dir <DIR>]` | 初始化标准知识库目录、`.gitignore` 与 `_vaultrelay/config.toml`；备份现有客户端配置并合并 Claude Code / Codex 的 MCP 与 Hooks。 |
| `vaultrelay doctor` | `[--home-dir <DIR>] [--json]` | 检查目录结构、配置 glob、SQLite FTS5 索引、Git 同步状态、过期 `review_after` 笔记、密钥合规性与可用回滚快照。 |
| `vaultrelay rollback` | `[--timestamp <TS>] [--list] [--home-dir <DIR>]` | 列出或从 `~/.vaultrelay/backups/<TS>/` 逐字节恢复客户端配置（含 SHA-256 完整性校验）。 |
| `vaultrelay mcp` | *（使用 `--vault`）* | 启动基于 `stdin`/`stdout` 的 JSON-RPC 2.0 MCP 服务器。 |
| `vaultrelay boot` | `[--project <NAME>] [--max-tokens <N>] [--include-unverified] [--json]` | 生成快速、非阻塞、受 token 预算限制的活跃上下文简报（供 `SessionStart` / `PreCompact` Hook 调用）。 |
| `vaultrelay search <QUERY>` | `[--project <NAME>] [--limit <N>] [--include-superseded] [--include-archived] [--json]` | 执行中英双语 FTS5 + RRF 混合检索（CLI 默认 `--limit 5`）。 |
| `vaultrelay read <PATH_OR_WIKILINK>` | `[--max-chars <N>] [--no-frontmatter] [--json]` | 按相对路径或 `[[wikilink]]` 读取白名单内笔记并附带入站安全隔离。 |
| `vaultrelay append` | `--agent <A> --kind <K> --title <T> --body <B> [--project <P>] [--tags <T,...>] [--target <PATH>] [--etag <SHA256>] [--json]` | 经由出站安全门禁与三层写入防线安全追加笔记。 |
| `vaultrelay index` | `[--rebuild] [--json]` | 构建或增量刷新 `_vaultrelay/.cache/index.db`（`--rebuild` 支持从零重建）。 |
| `vaultrelay sync` | `[--json]` | 执行非阻塞 Git pull/push 同步（`GIT_TERMINAL_PROMPT=0` + 硬超时）并更新本地缓存状态。 |
| `vaultrelay curate` | `[--json]` | 运行零 LLM 成本的 Tier 0 Curator，将 `_vaultrelay/inbox/*.md` 去重聚簇并生成 `_vaultrelay/proposals/<id>.json`。 |
| `vaultrelay review` | `[--non-interactive]` | 启动交互式 `ratatui` TUI 审批待处理提案（`j`/`k` 切换，`y` 批准晋升，`s` 批准并取代冲突笔记，`d` 丢弃，`e` 调用 `$EDITOR` 编辑，`q`/`Esc` 退出）。 |
| `vaultrelay stats` | `[--json]` | 展示纯本地知识库、索引与策展统计信息（零网络上报）。 |

---

## 记忆生命周期与人工策展

每篇笔记可通过 YAML frontmatter 声明 `status`（`active` | `superseded` | `archived`）、可选的 `superseded_by` 与 `review_after`（`YYYY-MM-DD`，新建 Agent Inbox 笔记默认设置为 **90 天后**）：

- **`vault_boot`**：**仅加载 `active` 笔记**，`superseded` 和 `archived` 笔记绝不进入 Agent 启动上下文。
- **`vault_search`**：默认过滤 `superseded` 与 `archived` 笔记，仅在显式开启 `include_superseded` 或 `include_archived` 时返回。
- **`vaultrelay curate`**：确定性 **Tier 0 Curator**（0 LLM 成本），按 `(project, kind, topic/tags)` 对 Inbox 笔记去重聚簇，自动识别与人类区活跃笔记的潜在冲突（`conflicts_with`），并输出提案到 `_vaultrelay/proposals/<id>.json`。
- **`vaultrelay review`**：在交互式终端界面中预览 Diff 并由人类拍板 —— 批准晋升（`y`）、批准并将旧决策标记为 `superseded`（`s`）、丢弃（`d`）或编辑（`e`）。只有经人类确认的审批才会修改人类区或创建 Git 提交。

---

## 故障模式与非阻塞降级

VaultRelay 致力于确保网络断开、缓存被锁或 SSH 凭据失效**绝不会卡死 AI Agent**：

| 故障场景 | VaultRelay 降级行为 |
| :--- | :--- |
| **SQLite 索引被锁、缺失或损坏** | 自动无缝降级为基于 `rayon` 的并行内存线性扫描，并在返回中标记 `used_fallback: true`；随时可通过 `vaultrelay index --rebuild` 重建索引。 |
| **离线网络或 Git 远端卡顿** | 强制设置 `GIT_TERMINAL_PROMPT=0`、`GCM_INTERACTIVE=never`、`ssh -o BatchMode=yes -o ConnectTimeout=4` 与硬超时（默认 `5s`），超时自动终止子进程并返回 `SyncStatus::OfflineQueued`。 |
| **SSH 密钥或 Git 凭据异常** | 绝不弹出交互式密码等待，立即返回 `SyncStatus::CredentialError`，并在 `vaultrelay doctor` 中给出具体修复建议。 |
| **Git pull 遇到 Rebase 冲突** | 自动执行 `git rebase --abort` 恢复工作区，确保本地知识库始终干净可读。 |
| **受保护锚点发生并发编辑** | 乐观锁 SHA-256 `etag` 校验直接返回 `EtagMismatch`，绝不覆盖人类刚保存的修改。 |
| **YAML Frontmatter 格式损坏** | 优雅回退至安全默认值（`status: active`、自动推断标题、安全默认信任级别），单篇异常笔记不影响全库索引。 |

---

## 文档与资源

- **[Open Vault Memory Spec v1](docs/OPEN_VAULT_MEMORY_SPEC.md)** — 规范文档：目录布局、Frontmatter、三层写入契约、安全隔离规则与 5 个 MCP 工具完整 JSON 协议。
- **[Starter Obsidian Vault](templates/starter-vault/)** — 开箱即用的模板知识库，包含示例 ADR、踩坑记录、受保护锚点、私有日志说明与标准 `config.toml`。
- **[架构与开发指南](docs/ARCHITECTURE.md)** — 模块边界、冻结契约与跨平台编译测试命令。
- **[贡献指南](CONTRIBUTING.md)** — 本地验证流程、安全不变量与 PR 规范。

---

## 从源码构建（Rust）

面向贡献者或暂无预编译包的平台：需准备 Rust（stable，edition 2021）及 C 编译器（Linux 安装 `build-essential`，macOS 运行 `xcode-select --install`，Windows 安装 Visual Studio C++ Build Tools 或 MinGW-w64）用于编译内置 SQLite FTS5：

```bash
git clone https://github.com/waterdolphinkiller/vaultrelay.git
cd vaultrelay

# 安装到 ~/.cargo/bin
cargo install --path .

# 或直接构建裁剪后的 Release 二进制（约 3.33 MB）并运行完整验证套件
cargo build --release
cargo test
cargo test --release --test eval_suite -- --nocapture
```

---

## 开源协议

本项目采用双协议开源，你可任选其一使用：

- **MIT License**（[LICENSE-MIT](LICENSE-MIT)）
- **Apache License, Version 2.0**（[LICENSE-APACHE](LICENSE-APACHE)）

所有 Rust crate 依赖均严格限于宽松开源协议（`MIT` / `Apache-2.0` / `Unlicense` / Public Domain）。
