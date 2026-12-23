# 更新记录

## 0.1.2

### 安装包与更新

- 新增 Windows ARM64 原生包。macOS、Linux（glibc）和 Windows 均提供 `amd64` 与 `arm64` 两种架构。
- 包名统一为 `pagacode_v0.1.2_系统_架构`。macOS（`darwin`）和 Linux 使用 `.tar.gz`，Windows 使用 `.zip`。解压后，程序和文档都在与压缩包同名的目录中。
- 六个压缩包共用一份 `checksums.txt`，其中列出每个包的 SHA-256。新版 `pagacode update` 已适配新的包名和目录结构。

### 升级说明

**从 v0.1.1 或更早版本升级时，请手动安装一次。** v0.1.1 的更新器只识别旧包名。下载对应系统和架构的压缩包，核对校验值后解压，用其中的 `pagacode` 或 `pagacode.exe` 替换旧程序。项目登记和授权保持不变，重新连接项目即可使用新版。此后可使用 `pagacode update`。

[安装与更新](https://github.com/mingdraw/PagaCode/blob/v0.1.2/README.md#检查与更新) · [完整变更 v0.1.1…v0.1.2](https://github.com/mingdraw/PagaCode/compare/v0.1.1...v0.1.2)

## 0.1.1

### 命令行更新与代码检索

- 新增 `pagacode update --check` 和 `pagacode update`，可在助手所在机器上检查并安装 GitHub 最新稳定版。安装前校验下载大小、SHA-256 和程序版本。
- 修复旧索引可能漏掉声明的问题，改进大写扩展名、TypeScript 可选链和 C++ 指针调用的识别。Windows 语言服务器返回的路径也能更准确地映射到项目内文件。
- 更新项目 MCP 接入说明。可从 PagaShell 的项目卡片复制本机标准输入输出配置。

### 升级说明

从 v0.1.0 升级时，请先手动下载适合本机的压缩包并安装 v0.1.1。此后可以使用 `update` 命令升级。项目登记和授权保持不变，断开并重新连接项目即可使用新版。

已有 SQLite 和 FTS 索引会按新版规则重新解析，首次检索可能需要更长时间。SSH 项目协议仍为版本 1，`pagacode serve` 不会触发更新检查。

[安装与更新](https://github.com/mingdraw/PagaCode/blob/v0.1.1/README.md#检查与更新) · [完整变更 v0.1.0…v0.1.1](https://github.com/mingdraw/PagaCode/compare/v0.1.0...v0.1.1)

## 0.1.0 — 2026-12-20

PagaCode 是 PagaShell 远端代码开发使用的项目级助手，通过 SSH stdio 提供受授权范围控制的代码检索、读取、修改和开发工具能力。

### 主要功能

- 注册远端项目并按项目权限管理连接。支持文件检索、正文搜索、符号与声明关系查询、读取、补丁审批、回滚和文件变更监听。
- 支持 memory、SQLite 和 FTS5 索引模式，覆盖 Rust、Go、Java、Dart、JavaScript、TypeScript、Python、C/C++、Vue 等常用语言和配置文件。
- 提供 Git 状态、差异、提交和预设任务，以及语言服务器的定义、引用、悬停和诊断查询。
- Windows 提供 OpenSSH 配置辅助脚本和 `pagacode.exe`，可通过 PagaShell 远端代码开发接入。
- PagaShell 可通过独立 SSH 通道连接助手，支持项目令牌、会话隔离和逐次写入审批。

### 发布包

每个压缩包都包含程序、协议文档、验证记录、许可证和第三方依赖声明，并附带 `.sha256` 校验文件。Windows 包额外包含 `Enable-SSH.cmd`。
