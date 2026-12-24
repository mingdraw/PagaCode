# PagaCode

[下载最新版](https://github.com/mingdraw/PagaCode/releases/latest) · [更新记录](CHANGELOG.md) · [协议文档](docs/protocol.md) · [验证记录](docs/validation.md)

PagaCode 是 [PagaShell](https://github.com/mingdraw/PagaShell) 远端代码开发使用的项目级后台助手，以 Rust 编写（静态内嵌 SQLite FTS5 与多语言 Tree-sitter 解析器）。它直接在项目所在主机（**Linux、macOS 或 Windows**）上执行文件与符号索引、声明引用图查询、源码读取、补丁预览/应用/回滚、Git 状态与差异检查，以及预设构建测试任务和语言服务器（LSP）调用。

## 目录

- [工作原理与核心特性](#工作原理与核心特性)
- [快速开始（安装、登记与接入 PagaShell）](#快速开始安装登记与接入-pagashell)
- [Windows 主机接入](#windows-主机接入)
- [权限与配置](#权限与配置)
- [索引模式、语言支持与资源边界](#索引模式语言支持与资源边界)
- [检查与更新](#检查与更新)
- [命令行速查](#命令行速查)
- [开发、验证与发布](#开发验证与发布)

---

## 工作原理与核心特性

```mermaid
flowchart LR
  U[PagaShell / 外部 MCP 客户端] -->|独立 SSH exec: pagacode serve| S[PagaCode 进程 stdio JSON Lines]
  S --> P[已登记远端目录 · 索引 / 补丁 / Git / LSP / 预设任务]
```

- **零监听端口 · 无需工作区副本**：PagaShell 通过已保存 SSH 服务的非交互执行通道直接运行固定命令 `pagacode serve`，使用有严格大小上限的 UTF-8 JSON Lines 经标准输入输出通信；**不监听网络端口、不建代理、不向本机克隆整份仓库**。
- **最小权限与数据边界**：仅在获准主机与项目上安装使用。只要开启 `code` 权限，返回的代码片段与差异就可能送入本机工具、外部客户端或选定的大模型上下文；若策略规定源码不得离开远端主机，请保持默认的 `status` 只读状态权限。
- **精准检索与声明关系图**：支持 `memory`、`sqlite`、`fts`（SQLite FTS5 trigram）三种索引与文件变更监听，为 19 种常用编程语言建立 Tree-sitter 声明/引用/调用关系图，帮助 AI 工具以更少上下文定位代码。
- **原子补丁与严格沙盒执行**：支持 `preview`、`apply` 与同连接 `rollback`（均带 SHA-256 防冲突复核及 PagaShell 逐次人工批准）；Git、语言服务器与测试构建任务只能通过远端事先登记的固定绝对路径与白名单名称触发，外部请求无法拼装任意 Shell 命令。

---

## 快速开始（安装、登记与接入 PagaShell）

### 1. 获取 `pagacode` 可执行文件

- **预编译发布包**：从 [GitHub Releases](https://github.com/mingdraw/PagaCode/releases/latest) 下载与远端操作系统/架构匹配的包（`pagacode_v0.1.2_<os>_<arch>`，`darwin` = macOS，`amd64` = x86_64，`arm64` = AArch64；macOS / Linux 为 `.tar.gz`，Windows 为 `.zip` 并附带 `Enable-SSH.cmd`）。将 `pagacode`（或 `pagacode.exe`）放入 SSH 登录用户可信且位于非交互 `PATH` 中的目录，**切勿放进可由项目补丁修改的目录**。
- **源码构建**：在目标机器安装稳定版 Rust、Cargo 与本机 C/C++ 工具链（SQLite 与解析器已直接编入二进制）：

```sh
cargo install --locked --path .
pagacode --version
```

### 2. 在远端登记项目并验证通道

以实际用于 SSH 登录的系统账号在远端执行登记（目录必须已存在；默认授予最低权限 `status` 与持久化 `sqlite` 索引，`register` 拒绝覆盖已有同名 ID）：

```sh
pagacode register demo "/srv/code/demo"                      # 默认仅状态 + sqlite
pagacode register app "/Users/dev/src/app" --view --sqlite   # 开放目录与符号
pagacode register ledger "C:\src\ledger" --code --write --fts
```

在客户端测试非交互 SSH 是否能直接找到程序且无多余输出（`serve` 要求标准输出纯净且仅包含协议帧）：

```sh
ssh -T user@host "pagacode --version"
```

### 3. 在 PagaShell 连接与接入工具

1. 确认 PagaShell「设置 → 实验性 → 远端代码开发」已开启（默认开启并沿用已保存偏好）。
2. 保存对应的 SSH 服务后，点击顶栏代码图标（`<>`）进入「远端代码开发」页签，点击 **添加项目**（建议优先填入远端登记 ID，避免本机保存远端绝对路径；本机只能申请远端允许权限的子集）。
3. 点击 **连接项目 → 查看项目**，核对首次 SSH 主机指纹与远端下发的能力边界。
4. **选择调用入口**：
   - **内置 AI 助手**：点击项目卡片 **在 Agent 中引用**，或在对话中输入 `@` / 点击 `+ → 远端项目` 选择单个项目。
   - **外部 MCP 客户端（Codex / Antigravity / Claude / MCP JSON）**：确保 PagaShell 已打开并解锁，点击项目卡片 **项目 MCP** 复制本机标准输入输出配置并粘贴至对应客户端（旧版升级时请删除原有 HTTP URL 与令牌环境变量）。写入、回滚、预设任务与 LSP 均需在 PagaShell 内逐次审批。
5. 关闭页签会保留项目连接；点击「断开」结束当前连接（仍可重连）；若需彻底阻断后续连接，请移除本机项目、关闭实验开关或在远端移除授权条目。

---

## Windows 主机接入

PagaCode 原生适配 Windows OpenSSH，**不依赖 WSL、Bash 或 Python**（仅有 RDP 时仍需管理员另行开通获准的 SSH 接入）。

### 内置辅助工具（`pagacode ssh` / `Enable-SSH.cmd`）

Windows 发布包内随附交互式脚本 `Enable-SSH.cmd`，底层等价调用 `pagacode.exe ssh enable`。仅限在**本机 Windows 桌面/本地控制台会话**下运行（出于安全设计，在 SSH 会话内部执行会被拒绝，协议 `serve` 也不包含提权安装操作）：

```powershell
# 查看当前 OpenSSH 安装、服务运行与防火墙状态
.\pagacode.exe ssh status

# 在本机发起安装并启动 OpenSSH Server（触发管理员 UAC 审批，默认仅放行 LocalSubnet）
.\pagacode.exe ssh enable

# 或限定仅允许指定单个控制端 IP（IPv4 或 IPv6）连接
.\pagacode.exe ssh enable --allow-from 192.0.2.5
```

该辅助工具自动启用 Windows OpenSSH Server 并配置开机自启，保留已有的防火墙规则与系统登录策略；随后将 `pagacode.exe` 所在可信目录加入目标 SSH 用户的 `PATH` 并收紧目录 ACL 即可。

### 手动启用与登记

若由管理员按[微软官方文档](https://learn.microsoft.com/zh-cn/windows-server/administration/openssh/openssh_install_firstuse)自行配置 OpenSSH Server（及[默认命令行或 Shell](https://learn.microsoft.com/zh-cn/windows-server/administration/openssh/openssh-server-configuration)，须确保登录脚本不向标准输出打印欢迎语），请在目标 SSH 用户 PowerShell 下验证并登记：

```powershell
Get-Service sshd
pagacode.exe --version
pagacode.exe register demo "C:\src\demo"
```

> 登记时使用盘符绝对路径；实际工具调用传参统一使用正斜杠相对路径（如 `src/main.cpp`）。编译器、Git 与语言服务器请提前安装于远端并使用可信绝对路径配置。

---

## 权限与配置

项目配置文件默认位于当前用户的 `~/.pagacode/projects.json`（Windows 为 `%USERPROFILE%\.pagacode\projects.json`），亦可通过绝对路径环境变量 **`PAGACODE_CONFIG`** 指定（登记命令与非交互 SSH 需读取同一份配置）。

- **配置文件与目录安全**：单份配置上限 `512 KiB`，严格拒绝未知字段；配置父目录专用于 PagaCode 且禁止与任何已登记项目目录互相包含。Unix 下建议配置目录设为 `0700`、文件设为 `0600`（强制拒绝组/其他可写与多硬链接）；Windows 兼容带 BOM 的 UTF-8 配置，拒绝重解析点（symlink/junction）与多硬链接，需由管理员限制 NTFS ACL 仅允许当前用户与可信管理员写入。

### 四级权限策略

| 远端策略 / CLI 参数 | 默认开放与返回能力 |
| --- | --- |
| `status`（默认） | 仅能力标记、已登记预设任务/语言名列表、任务运行状态、退出码与测试统计 |
| `view`（`--view`） | 增加目录与文件相对路径、大小、符号名与位置、声明关系图及已配置的 Git 状态 |
| `code`（`--code`） | 增加全文/正则源码搜索、代码片段读取、Git Diff、位置诊断及已配置的 LSP 查询 |
| `writable: true`（`--write`） | 仅在 `code` 下生效，允许 `preview` / `apply` 补丁及同一连接内的 `rollback` |

### 完整 `projects.json` 配置示例

登记时已自动写入 `root` 与可选别名 `registered_as` 并完成首份索引建立；如需启用 Git、构建测试任务或 LSP，直接编辑配置文件补充绝对路径（Windows 路径可写作 `C:/Program Files/Git/cmd/git.exe`；`register` 拒绝覆盖同名 ID，调整授权直接修改或移除对应条目）：

```json
{
  "projects": {
    "demo": {
      "root": "/srv/code/demo",
      "access": "code",
      "writable": true,
      "index": "fts",
      "git": "/usr/bin/git",
      "tasks": {
        "test": {
          "program": "/usr/bin/mvn",
          "args": ["-B", "test"],
          "timeout_secs": 900,
          "retain_messages": false
        }
      },
      "languages": {
        "c": {
          "program": "/usr/bin/clangd",
          "args": ["--background-index=false"],
          "timeout_secs": 15
        }
      }
    }
  }
}
```

### 预设程序限制与策略变更行为

- **配额限制**：每项目最多 **32 个任务** 与 **24 个语言映射**；任务名、语言对应的预设键及项目 ID 需为 `1–64` 位 ASCII 字母/数字/`_`/`-`；每个程序必须配置**绝对路径**（`args` 最多 64 项、单参数上限 4096 字节且不得含空字节；超时限制 `1–86400` 秒，默认 `600` 秒；Windows 推荐使用原生 `.exe`）。
- **沙盒边界**：外部请求只能传入预设任务名，无法注入命令、附加参数、环境变量或工作目录；Git / 构建工具 / LSP 均以远端 SSH 用户权限运行，可读取项目脚本与插件，请仅在可信目录与权限受限账号下启用，切勿在参数中写入凭据。
- **策略热检测**：配置变更时下一次请求校验会直接以 `policy_changed` 终止对应项目旧会话（不影响其他项目）；运行中任务约每秒复核一次策略，不同配置哈希对应独立的 `state-<ID>-<摘要>` 目录（旧状态目录按需由管理员清理）。

---

## 索引模式、语言支持与资源边界

### 三种索引模式

| 模式 | CLI 参数 | 行为与持久化位置 |
| --- | --- | --- |
| **Memory** | `--memory` | 仅在当前 `serve` 进程内存缓存文件表与按需符号，正文检索按候选文件扫描 |
| **SQLite（默认）** | `--sqlite` | 持久化文件路径、变更标记、校验摘要、符号与调用图至配置旁 `state-<ID>-<摘要>`，跨连接复用 |
| **SQLite FTS5** | `--fts` | 在 SQLite 基础上增加内容无存储的 trigram 全文索引（用于区分大小写且 ≥ 3 字符的 UTF-8 字面量），倒排索引须按源码同级保护 |

> 文件系统监听（不可用时降级轮询）配合元数据自动增量更新索引，必要时可调用 `refresh` 强制重扫；默认遵循 `.ignore` 与 `.gitignore` 并跳过常见构建产物目录（仅缩小检索范围，不作为敏感文件访问控制）。

### 多语言解析能力

- **Tree-sitter 声明与引用/调用图语言（19 种）**：Rust、Go、Java、Dart、JavaScript、TypeScript、TSX、Python、C、C++、Vue、C#、Kotlin、Swift、Ruby、Bash、PHP、Lua、Scala。
- **文件与正文索引支持**：HTML、CSS、JSON、YAML、TOML、XML、SQL、Markdown、Terraform、Protocol Buffers、PowerShell、Perl、R、Zig、Objective-C/C++、Groovy、Elixir、Erlang、Haskell、Julia、F#、Solidity、Verilog、Dockerfile、Makefile。
- **LSP 查询**：支持 `definition`、`references`、`hover` 与拉取式 `diagnostic`（取决于目标语言服务器支持）。

### 路径安全、编码与传输预算

| 维度 | 限制与规则 |
| --- | --- |
| **路径与敏感过滤** | 统一使用相对 `/` 路径；拒绝路径穿越、符号链接、硬链接及常见凭据路径/部分敏感内容（Windows 写入前校验目标所有者/组/DACL 与暂存文件一致） |
| **文件大小与编码** | 单文件上限 **`2 MiB`**；默认 UTF-8，可选显式指定 `gb18030`、`big5` 或 `windows-1252`（写入要求原文可无损往返） |
| **协议帧上限** | JSON Lines 单次请求上限 **`512 KiB`**，单次回复上限 **`128 KiB`** |
| **检索与遍历配额** | 每页默认 `30` 条（最多 `150` 条），支持 `if_result_sha256` 跳过重复结果；单次遍历至多 **10 万条目**，正文扫描上限 **`256 MiB`**（超限通过 `incomplete` 与游标续查） |
| **分段读取预算** | `read` 每批最多 **12 个范围/文件**，单批返回正文合计约 **16 KB**；行号与 UTF-16 列号从 `1` 开始，支持 `if_sha256` 条件缓存校验 |
| **补丁预览与回滚** | 内存最多保留 **4 份**预览（有效期 **10 分钟**，单次 Diff 上限 **24,000 字节**）；同连接保留最近 **8 批次**已应用变更供回滚（有效期 **1 小时**，均复核 SHA-256） |
| **后台任务上限** | 每项目最多 **4 个并发任务**，超时 `1–86400s`（默认 `600s`）；每输出流仅分析前 **`1 MiB`**，不落原始日志（默认仅保存统计与诊断位置，`retain_messages` 开启保存有限诊断文本）；始终以退出码为准 |

---

## 检查与更新

### v0.1.2 及更新版本命令行自更新

自 **v0.1.2** 起，直接在部署 `pagacode` 的远端主机执行以下命令即可检查或安装 GitHub Releases 稳定版本：

```sh
pagacode update --check   # 仅查看当前版本与最新稳定版
pagacode update           # 有新版时下载、校验并替换当前程序
pagacode --version
```

- 仅在显式调用 `update` 时访问 GitHub；按操作系统与架构匹配包（支持 macOS、Linux glibc 与 Windows 的 `amd64` / `arm64`），下载后校验字节数与 SHA-256 并试运行新版 `--version` 核对版本号。
- 更新保留已登记项目、策略与索引；已运行的 `serve` 会话不受影响，需在 PagaShell 断开并重连项目切换新版（Windows 如遇旧进程占用提示，退出后清理旧备份即可；项目协议 `serve` 不提供远程升级操作）。

### v0.1.1 及更早版本升级提示

**v0.1.1 及更早版本仅识别旧版包名**，请手动从 [GitHub Releases](https://github.com/mingdraw/PagaCode/releases/latest) 下载对应的 v0.1.2+ 压缩包及汇总 `checksums.txt`，校验 SHA-256 后解压并替换原 `pagacode` / `pagacode.exe`（之后即可使用 `pagacode update`）。

---

## 命令行速查

| 命令 | 说明 |
| --- | --- |
| `pagacode register ID ABS_DIR [--view\|--code] [--write] [--sqlite\|--fts\|--memory]` | 在配置中登记绝对路径项目并生成初始索引（默认 `status` + `sqlite`） |
| `pagacode serve` | 由 PagaShell 通过 SSH stdio 启动的 JSON Lines 服务进程（无网络监听） |
| `pagacode ssh status` | Windows 专用：查看本机 OpenSSH 服务与防火墙状态 |
| `pagacode ssh enable [--allow-from IP]` | Windows 本机专用：经管理员确认安装并启动 OpenSSH Server |
| `pagacode update [--check]` | 检查或从 GitHub Releases 自更新当前程序 |
| `pagacode --version` | 输出程序版本与协议号（如 `PagaCode 0.1.2 protocol 1`） |
| `pagacode --help` | 输出命令行用法摘要 |

---

## 开发、验证与发布

```sh
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
cargo test --locked --test stdio native_build_and_diagnostics -- --ignored
cargo build --release --locked
python3 scripts/benchmark.py --files 1000 --rounds 15
python3 -B -m unittest discover -s tests -p 'package_test.py'
python3 scripts/package.py
```

- **集成与基准测试**：集成测试依赖 Git 与 `rustc`；验证真实语言服务器可配置 `PAGACODE_CLANGD` 为可信 `clangd` 绝对路径后运行 `cargo test --locked --test stdio native_clangd -- --ignored`。`scripts/benchmark.py` 基于临时合成项目测算本机 JSON Lines 往返与字节开销（可选 `--tokens` 配合本机 Node.js + `js-tiktoken@1.0.21` 仅作离线 Token 估算，程序运行时无需此依赖）。
- **打包输出**：`scripts/package.py` 在 `target/artifacts/` 生成当前平台压缩包与 `checksums.txt`（打包程序、文档、许可证、第三方声明及 Windows 下的 `Enable-SSH.cmd`）；支持传入 `--target`、`--bin` 及重复传入 `--notice` 附带交叉编译运行库声明（如 LLVM-MinGW 工具链 `LICENSE.TXT` 与 `COPYING.MinGW-w64-runtime.txt`）。
- **发布规范**：GitHub Actions CI 仅按需手动触发；推送 `v*` 标签直接构建 6 个平台压缩包与汇总 `checksums.txt` 并发布 Release，发布说明自动提取自 [CHANGELOG.md](CHANGELOG.md) 顶部与 `Cargo.toml` 版本一致的二级标题章节。

协议规范参阅 [docs/protocol.md](docs/protocol.md)，完整测试与性能基准参阅 [docs/validation.md](docs/validation.md) · 本项目基于 [MIT](LICENSE) 许可证开源。

## 社区

欢迎前往 [LINUX DO](https://linux.do/) 社区分享与交流使用体验，或通过 [GitHub Issues](https://github.com/mingdraw/PagaCode/issues) 提交缺陷报告与功能建议。
