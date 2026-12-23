# PagaCode

[下载最新版](https://github.com/mingdraw/PagaCode/releases/latest) · [更新记录](CHANGELOG.md)

PagaCode 是 [PagaShell](https://github.com/mingdraw/PagaShell) 的远端代码助手。它在项目所在机器上检索、解析符号、校验补丁、调用 Git、运行预设任务和语言服务器。PagaShell 使用已有 SSH 连接的独立执行通道启动 `pagacode serve`，通过标准输入输出交换有大小限制的 JSON 行。助手不监听网络端口，不建立代理，也不向本机同步整个工作区。

仅在获准的主机与项目上使用。管理方需要允许安装助手和通过 SSH 执行该程序，并明确哪些内容可以返回客户端。只要开启 `code`，片段和差异就可能进入本机、外部 harness 或所选模型的上下文。如果规定源码不得出机，请保留默认的 `status` 权限，并确认状态数据也允许返回。

## 安装与登记

在目标平台用稳定版 Rust、Cargo 和本机 C/C++ 编译工具链构建。SQLite 与语法解析器编入二进制。使用预编译包时只需要将 `pagacode` 或 `pagacode.exe` 放在 SSH 用户可信的程序目录。远端编译、测试、Git 和 LSP 各自需要对应的工具。

```sh
cargo build --locked --release
cargo install --locked --path .
pagacode --version
```

在远端登录用户下登记项目。以下三条分别演示 Linux、macOS 和 Windows PowerShell，按实际需要选择权限。目录必须已存在。

```text
pagacode register demo "/srv/code/demo"
pagacode register app "/Users/dev/src/app" --view --sqlite
pagacode register ledger "C:\src\ledger" --code --write --fts
```

1. 使用 `ssh -T user@host "pagacode --version"` 检查非交互式 SSH 的 `PATH` 和协议版本。`serve` 的标准输出必须只含协议帧。
2. 确认 PagaShell 的「设置 → 实验性 → 远端代码开发」已开启。保存 SSH 服务后，点击顶栏的代码图标，进入「远端代码开发」标签并选择「添加项目」。优先填写登记 ID，也可以填写已登记目录的绝对路径。客户端只能请求远端授权的子集。
3. 点击「连接项目 → 查看项目」，确认主机指纹和权限。内置 Agent 使用「在 Agent 中引用」。外部客户端从项目卡片的「项目 MCP」复制配置，用它替换旧的 HTTP 条目。客户端通过 `command` 和 `args` 启动本机 PagaShell，使用标准输入输出通信，无需配置 MCP 端口或令牌。命令中的项目 ID 由 PagaShell 生成。
4. 同一系统账号下的程序可以按项目权限调用工具，写入和执行仍需在 PagaShell 逐次批准。关闭开发标签会保留连接。断开项目会结束当前连接，后续仍可重连。若要禁止继续接入，请移除本机项目、关闭远端代码开发实验开关，或在远端撤销授权。

注册命令拒绝覆盖已有 ID。修改或撤销授权时直接编辑或移除配置中对应条目。不要将配置、索引或私钥放入项目树。

### 检查与更新

**v0.1.1 及更早版本需要手动升级一次。** v0.1.1 的更新器只识别旧包名。请从 [GitHub Releases](https://github.com/mingdraw/PagaCode/releases/latest) 下载对应系统和架构的压缩包及 `checksums.txt`，核对 SHA-256 后解压。用压缩包同名目录内的 `pagacode` 或 `pagacode.exe` 替换旧程序，重新连接项目。

包名中的 `darwin` 表示 macOS，`amd64` 表示 x86_64，`arm64` 表示 AArch64。例如，Apple 芯片 Mac 使用 `pagacode_v0.1.2_darwin_arm64.tar.gz`，Windows ARM64 使用 `pagacode_v0.1.2_windows_arm64.zip`。

从 v0.1.2 起，在安装助手的远端机器上运行以下命令即可检查或安装新版。

```sh
pagacode update --check   # 仅查看当前版本和最新稳定版
pagacode update           # 有新版才下载、校验并替换当前程序
pagacode --version
```

只有显式调用 `update` 才会检查 GitHub。更新按程序的系统和架构选择发布包，支持 macOS、Linux（glibc）和 Windows 的 x86_64 与 ARM64。下载后核对字节数和 SHA-256，试运行新程序的 `--version` 并核对发布版本。相同或更高版本不会被覆盖。

更新需要程序所在目录的写权限，保留项目登记、授权和索引。已有 `serve` 进程继续运行，断开并重新连接项目即可使用新版。Windows 若提示旧程序仍在使用，待旧进程退出后可删除提示中的备份。项目协议没有更新操作，客户端不能通过该协议要求助手自行升级。

### 接入 Windows

由管理方按照[微软安装说明](https://learn.microsoft.com/zh-cn/windows-server/administration/openssh/openssh_install_firstuse)启用 Windows OpenSSH Server，并允许同一个用户建立普通终端和非交互执行通道。在该用户的可信 `PATH` 目录放置 `pagacode.exe`，然后在远端 PowerShell 中检查并按最小权限登记目录。

```powershell
Get-Service sshd
pagacode.exe --version
pagacode.exe register demo "C:\src\demo"
```

PagaShell 在独立的 SSH 通道上直接请求执行 `pagacode serve`，目录和工具参数只通过 UTF-8 JSON 行发送。Windows 自带的命令行或管理员[指定的默认 Shell](https://learn.microsoft.com/zh-cn/windows-server/administration/openssh/openssh-server-configuration)需要能找到该程序，且不得输出额外欢迎信息。项目工具无需 WSL、Bash 或 Python。仅有 RDP 时，需管理方另行提供获准的 SSH 接入。

## 权限与配置

默认配置路径是当前用户主目录下的 `.pagacode/projects.json`。可用绝对路径环境变量 `PAGACODE_CONFIG` 指定其他位置。登记命令与非交互 SSH 必须使用同一份配置。配置父目录专用于 PagaCode，禁止与任何项目互相包含。Unix 下建议目录 `0700`、配置 `0600`。Windows 接受带或不带 BOM 的 UTF-8 配置，拒绝重解析点和多硬链接配置。请由管理员将程序、配置及状态目录的写权限限制给可信账号，助手不会自动修改 Windows ACL。

| 远端策略 | 可返回的内容 |
| --- | --- |
| `status`（默认） | 能力标记、已授权的预设名称、任务进度、退出码和测试统计 |
| `view`（`--view`） | 增加相对路径、文件大小、符号位置及已启用的 Git 状态 |
| `code`（`--code`） | 增加源码搜索、片段、Git 差异、诊断位置，以及已启用的语言查询 |
| `writable: true`（`--write`） | 在 `code` 下可预览与应用改动，并在同一连接中回滚 |

登记命令会在发布配置前建立一次远端索引。默认使用 SQLite 保存文件、符号和代码关系图，`--fts` 额外建立正文候选索引，`--memory` 可用于只做临时扫描的项目。索引失败时不会发布半成品登记。下面是可选配置示例。请保留登记命令写入的 `root` 和可选 `registered_as`，按实际机器替换程序绝对路径。Windows JSON 路径可使用 `C:/Program Files/Git/cmd/git.exe` 一类写法。语言 ID 依文件扩展名决定，例如 `c`、`cpp`、`java`、`typescript`、`vue` 和 `rust`。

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

- `git`、`tasks` 和 `languages` 为空时不提供相应工具。每个项目最多 32 个任务、24 个语言映射。任务名与项目 ID 使用 1 至 64 个英文字母、数字、下划线或短横线。`args` 由远端设置。外部请求只提交预设名，不能指定命令、附加参数、环境或工作目录。Windows 建议使用原生 `.exe`。
- 在 PagaShell 中还需显式启用「允许预设任务和语言服务器」。写入、回滚、任务启动与取消、LSP 查询均由 PagaShell 逐次审批。直接运行 `serve` 的本机进程拥有该系统用户按配置授予的能力。请勿将标准输入输出暴露给未授权的客户端。
- 构建工具、Git 及语言服务器可读取项目配置、运行插件或脚本，并可能影响项目之外的数据。它们以 SSH 用户身份运行。请使用权限受限的账号、可信工作区和受管可执行文件。按需在操作系统层限制网络与文件访问。不要在参数中写入密钥。
- 策略变化会在下一次请求校验时使该项目的旧会话失效。其他项目不受影响。已启动的构建约每秒复核一次策略。配置变化会切换索引和任务记录目录。旧目录需由管理员按留存要求清理。

## 性能和数据边界

| 索引模式 | 行为 |
| --- | --- |
| `memory` | 仅在当前进程中缓存文件表及按需生成的符号，正文搜索按候选文件扫描 |
| `sqlite`（`--sqlite`） | 远端保留文件路径、变更标记、校验值及符号，连接间可复用 |
| `fts`（`--fts`） | 额外使用 SQLite FTS5 的内容无存储模式及 trigram 分词，先选候选文件，再读取原文件核验 |

`fts` 对区分大小写、至少三个字符的 UTF-8 字面量检索生效。符号检索可用同一索引筛选文件，再按 Tree-sitter 声明确认。短词、正则、忽略大小写及旧编码的正文检索直接扫描，默认不会为这类查询预建全文索引。FTS 的倒排索引仍可泄露或重建部分内容，必须按源码同级保护。远端状态位于配置旁的 `state-<ID>-<策略摘要>`。停止连接不会删除持久化索引或任务摘要。

- 自动监听文件变更，结合文件元数据增量更新。没有可用监听器时按需轮询。发现不一致可强制 `refresh`。默认遵循适用的 `.ignore` 和 `.gitignore`，跳过常见产物目录。忽略规则仅控制检索范围，不构成已知路径的访问控制。
- 注册摘要会识别 Rust、Go、Java、Dart、JavaScript、TypeScript、TSX、Python、C、C++、Vue、C#、Kotlin、Swift、Ruby、Bash、PHP、Lua、Scala，以及 HTML、CSS、JSON、YAML、TOML、XML、SQL、Markdown、Terraform、Protocol Buffers、PowerShell、Perl、R、Zig、Objective-C/C++、Groovy、Elixir、Erlang、Haskell、Julia、F#、Solidity、Verilog、Dockerfile 和 Makefile。前一组语言建立 Tree-sitter 声明和引用拓扑，后一组先建立安全的文件/正文索引，避免把无语义解析器的格式误报为完整类型关系。符号并非完整的类型分析。重名时先检索再按行读取。LSP 仅支持定义、引用、悬停与拉取式诊断，具体取决于服务器能力。
- 相对路径统一用 `/`。拒绝路径穿越、符号链接、硬链接、常见凭据路径与部分敏感内容。规则可能误判，无法识别所有机密。文件上限 2 MiB，默认 UTF-8，也可显式指定 `gb18030`、`big5` 或 `windows-1252`。写入要求原文可无损往返编码。Windows 下目标的所有者、组或 DACL 与暂存文件不同时拒绝替换。
- 每批最多 12 个范围或文件，读回的正文共约 16 KB。行号和 UTF-16 列号从 1 开始。支持 `if_sha256` 和 `if_result_sha256`。检索每页默认 30 条、最多 150 条。单次遍历至多 10 万个条目，正文扫描预算 256 MiB，超限时检查 `incomplete` 和续查位置。大型仓库可按模块登记。
- 补丁预览只在内存中保留，最多 4 份、10 分钟有效。应用前重验 SHA-256，逐文件替换。多文件操作可能部分成功，检查 `count`、`files`、`failed_path` 与 `error`。回滚要求文件仍是应用后的版本，只保留本连接最近 8 个已应用批次，最多 1 小时。写入超时或断连后请先核对实际文件状态。
- 每项目最多同时 4 个任务，超时默认 600 秒，可配置 1 至 86400 秒。重连可查近期任务，主机清理 SSH 子进程或重启时会标记中断，不会自动重跑。每条输出流只分析前 1 MiB，不落原始日志。默认仅保留统计和诊断位置。`retain_messages` 开启后会保存有限的诊断文本。退出码始终优先于解析的统计。

## 开发与验证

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

集成测试需要 Git 和 rustc。真实语言服务器测试可设置 `PAGACODE_CLANGD` 为可信 clangd 绝对路径，再运行 `cargo test --locked --test stdio native_clangd -- --ignored`。基准仅创建临时合成项目，报告本机 JSON 行往返时间和实际字节数。可选的 `--tokens` 用本地 Node.js 与 `js-tiktoken@1.0.21` 测量结果文本，不调用模型服务。助手运行时不需要这两项依赖。

打包脚本在 `target/artifacts/` 中生成当前平台的压缩包和 `checksums.txt`。压缩包包含程序、使用文档、许可证与第三方声明。可通过 `--target` 和 `--bin` 指定已交叉编译的目标与程序路径。可重复传入 `--notice 文件路径` 附加 Cargo 依赖之外的运行库声明。例如使用 LLVM-MinGW 交叉编译 Windows 版时，加入工具链的 `LICENSE.TXT` 和目标目录下的 `COPYING.MinGW-w64-runtime.txt`。

CI 只在 GitHub Actions 中手动运行。推送 `v*` 标签只触发 Release，构建和核验安装包。也可手动选择已有标签发布。

发布前在 [CHANGELOG.md](CHANGELOG.md) 顶部添加与 `Cargo.toml` 版本一致的二级标题（如 `## 0.1.2`），小节使用三级标题。发布流程会将该版本的内容用作 Release 说明，把完整更新记录放入各平台压缩包。核对六个构建的校验值后，上传六个压缩包和一份汇总的 `checksums.txt`。

参阅 [协议与调用示例](docs/protocol.md)、[验证记录与性能基准](docs/validation.md) 和 [MIT 许可证](LICENSE)。
