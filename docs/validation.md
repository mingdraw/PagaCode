# PagaCode 0.1.0 验证记录

2026-12-18 在临时合成项目上验证协议 v1。下表记录各平台最近一次实际执行的测试。没有连接业务堡垒机、调用真实模型服务或发布 GitHub Release。

## 各目标执行情况

| 助手目标 | 实际运行环境 | 通过的单元测试 | 通过的集成测试 | 覆盖范围与限制 |
| --- | --- | ---: | ---: | --- |
| `aarch64-apple-darwin` | macOS 26.7.3，Apple Silicon | 7 | 12 | 包含真实 Git、Cargo 编译测试和 clangd |
| `x86_64-apple-darwin` | 同一台 Mac，Rosetta | 7 | 12 | Intel 目标在转译环境运行，调用宿主工具链 |
| `aarch64-unknown-linux-gnu` | Debian，ARM64 虚拟机 | 6 | 9 | 真实 Git，跳过宿主 Cargo 和 clangd 用例 |
| `x86_64-unknown-linux-gnu` | Debian，QEMU 全系统模拟 | 6 | 9 | 真实 Git，跳过宿主 Cargo 和 clangd 用例 |
| `x86_64-pc-windows-gnu` | Apple Silicon 上的 Rosetta 与 Wine 11.16 | 7 | 11 | 包含 `cmd.exe`、UTF-8 BOM 配置、中文路径、CRLF、Git for Windows 和预设任务。未运行 Windows PowerShell、Cargo 和 clangd 用例 |

Linux 与 Wine 使用预先为各目标编译的 `tests/fixtures/tool.rs` 测试预设任务和模拟语言服务器。基础用例包括中文及空格路径、权限降级、配置撤销、拒绝敏感文件、条件读取、变更监听、游标、补丁冲突、回滚、取消、超时和重连。工具链用例对一个零依赖 Rust 项目应用故意引入编译错误的预览，核验文件与行号、仅状态会话的返回内容，回滚后执行 `cargo test --lib --offline` 并重连查询结果。

PagaShell 在 macOS 上还验证了本机 HTTP MCP 经 Flutter 原生绑定、独立 SSH 通道至发布版助手的完整链路。测试使用临时 SSH 主机密钥和一次性凭据，覆盖检索、条件复查、片段、差异审批、应用与回滚、Git、预设任务、clangd 查询和远端撤权。共用本机 MCP 端口后，另验证了运维与不同项目的会话隔离、改端口后的会话清理和待审批请求失效。

同一链路另有一条不调用 Git 或编译器的用例。它按助手登记的绝对目录连接，检索带空格的中文路径中的文本，审批写入、回滚并按字节比对 CRLF 文件。PagaShell 的 HTTP 测试还覆盖了同项目两个客户端的会话结束、排队请求与待审批写入隔离，以及重置项目令牌后旧授权失效。

Windows 诊断路径用例在两个 macOS 目标和 Windows x64 目标上验证了盘符大小写、反斜杠、设备路径前缀、UNC、中文路径和越界路径过滤。三个目标也都验证了拒绝多硬链接策略文件。表中 Linux 数据采集于新增这两项测试之前。先前的 Windows x64 构建曾在 Linux 模拟机上的 Wine 10 通过 6 项单元测试和 8 项集成测试。

Windows x64 的 release 程序还通过了 PagaShell 的 `pagacode_native_ssh_smoke` 和 `HTTP MCP with a registered Unicode directory`。测试在 Mac 上启动临时回环 SSH 服务，测试适配脚本将合成项目的目录和配置路径映射到 Wine 盘符，在 Wine 的 `cmd.exe` 中执行 `pagacode serve`。JSON 请求与响应按原样通过 SSH 通道。测试分别使用项目 ID 与助手登记的绝对路径完成了检索、读取、写入和回滚。HTTP 测试还经过 Flutter 原生绑定和逐次审批，并逐字节断言 CRLF 及中文内容。

在该临时环境中加入 MinGit 2.56.1.windows.2 后，Windows 集成测试在独立仓库创建本地提交，核对了暂存区与工作区的差异、Git 状态和敏感路径过滤。另一次 HTTP MCP 测试由宿主创建合成仓库，将测试配置中的 Git 程序路径指向 Windows 的 `git.exe`，通过 Windows 助手读取状态和差异、启动预设任务并验证撤权。没有使用业务仓库、系统 Git 凭据或网络仓库。

原生 Windows 的 `windows_native_shell_cmd` 和 `windows_native_shell_powershell` 集成测试使用 `cmd.exe` 和 Windows PowerShell 分别调用 `pagacode serve`，检查默认命令解析、带 BOM 的 UTF-8 配置、中文文件名与 CRLF 协议帧。可在 Windows 上运行 `cargo test --locked --test stdio windows_native_shell_`。这些测试直接启动本地 Shell，实际部署还应在获准的主机上检查 `ssh -T user@host "pagacode --version"`，并从 PagaShell 的项目标签执行一次连接与授权范围内的检索。

Windows 原生环境、真实堡垒机策略、远端工具链与大规模业务仓库需单独验收。Wine 不涵盖 NTFS 全部权限与共享模式、Windows OpenSSH 会话回收或安全软件行为。仓库工作流可在 macOS、Windows 和 Linux 上执行原生构建与测试，本次未触发远端 CI。分发前应按组织要求完成签名、校验与安装审批。

## 本轮安装包

这些是本地验收包，未做发布签名。编译产物中的部分依赖诊断信息含构建机的 Cargo 缓存路径。对外分发前宜在受控环境重新构建，并检查路径映射、签名和校验值。

| 系统 | 构建或复核结果 |
| --- | --- |
| macOS | ARM64 和 x86_64 均重新构建，运行 `pagacode --version` 均返回 `PagaCode 0.1.0 protocol 1`。两者的 Mach-O 部署目标分别为 11.0 和 10.12，仅代表二进制声明，未在这些旧版本上实测 |
| Linux | 沿用上轮验证并校验过的两份 ELF 程序，更新包内文档。两个目标引用的最高 glibc 符号版本均为 `GLIBC_2.28`。旧版 glibc 或 musl 主机需使用匹配的构建 |
| Windows | 使用 Rust 1.97.1、LLVM-MinGW 20261215 和 UCRT 交叉编译 x64 控制台程序。以 LLVM libunwind 和 compiler-rt 静态提供异常展开和编译器运行库。检查 PE 导入表，依赖 Windows 系统库及 UCRT，无额外 MinGW DLL。目标平台 Clippy 含测试通过，压缩包附 LLVM 与 MinGW-w64 运行库声明 |

## 检索性能与回包

在 macOS ARM64 上使用 Rust 1.100.0 的 release 构建。脚本生成 1,000 个 Java 文件，共 8,632,890 字节，每个文件有 160 个同名模式的方法和一个独有方法。热查询执行 15 轮取中位数。计时从写入助手标准输入到读完一条 JSON 行，不含 SSH、HTTP、模型推理或额外的客户端处理。可选的本地分词在计时结束后运行。

```sh
cargo build --locked --release
python3 scripts/benchmark.py --files 1000 --rounds 15
```

| 观察项 | 本机测量 |
| --- | ---: |
| `memory` 相同字面量正文查询，热查询中位数 | 45.722 ms |
| `fts` 首次正文查询，含首次构建 | 946.933 ms |
| `fts` 同一字面量，热查询中位数 | 0.376 ms |
| `fts` 重连后第一次正文查询 | 6.553 ms |
| `fts` 查询独有符号，中位数 | 0.339 ms |
| `fts` 查询不存在的符号，中位数 | 0.085 ms |
| `fts` 全新项目首次正则查询，直接扫描 | 58.553 ms |
| 外部改动至可检索，文件监听可用 | 35.000 ms |
| 外部改动至可检索，禁用文件监听的独立一轮 | 1,005.136 ms |
| `fts` 关闭连接后的索引大小 | 23,969,792 字节 |

首次建库需要解析语法并写入索引。短词、正则与忽略大小写的正文检索默认跳过这项开销。符号字面量查询会先筛选候选文件，再核验声明，源码注释里出现同名文本不会成为符号命中。改动可见时间包含脚本每次约 25 ms 的轮询等待。冷启动、宽泛查询、文件系统和主机资源都会影响结果。

| 同一份样本中的操作 | JSON 行字节数 | 结果文本 token 数 |
| --- | ---: | ---: |
| 读取一个完整文件 | 8,979 | 2,655 |
| 搜索该文件的独有方法 | 299 | 106 |
| 仅读取该方法 | 264 | 88 |
| 带 `if_sha256` 复查未变的片段 | 171 | 61 |
| 返回 30 条检索命中 | 3,597 | 1,076 |
| 带 `if_result_sha256` 复查未变的检索 | 167 | 72 |

字节数包含帧编号和换行。token 数用 `js-tiktoken@1.0.21` 的 `o200k_base` 对本轮实际返回的 `result` 紧凑 JSON 分词，与项目 MCP 传给工具的正文格式一致。搜索方法再按名称读取要两次调用，本例共返回 194 个结果 token。直接读取完整文件只需一次调用，返回 2,655 个结果 token。不同版本摘要、命中数量及方法长度会改变结果。测量不含工具描述、调用参数、历史、客户端封装与模型回复，不能据此推算整次会话的费用。

默认基准不依赖 Node.js。复验 token 时，在受信任的环境准备好 `js-tiktoken@1.0.21` 并确保 Node.js 可以加载它，执行 `python3 scripts/benchmark.py --files 1000 --rounds 15 --tokens`。脚本只对自己生成的样本做本地分词。

同一份基准还在 Wine 11.16 中运行了 Windows x64 release 助手，验证了 1,000 个文件的首次索引、重连复用、外部改动与条件读取。正文热查询的 15 轮中位数为直接扫描 1,129.184 ms、全文索引 5.006 ms。首次建库和查询共 2,860.162 ms。整文件结果为 2,655 个 token，查找再读取独有方法共 189 个，复查未变片段为 61 个。这组时间包含转译、兼容层和宿主文件系统开销，不能用来预测原生 Windows 或 SSH 网络延迟。

## 复验和打包

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo test --locked --test stdio native_build_and_diagnostics -- --ignored
PAGACODE_CLANGD=/usr/bin/clangd cargo test --locked --test stdio native_clangd -- --ignored
cargo build --locked --release
python3 scripts/package.py
```

语言服务器用例需要将上方路径换成可信的本机程序路径。Windows 可在 PowerShell 中设置 `$env:PAGACODE_CLANGD` 后运行对应的 Cargo 命令。

从 v0.1.2 起，打包脚本会重新读取归档内的所有文件核对内容，随后生成 `checksums.txt`。在 `target/artifacts/` 中执行 `shasum -a 256 --check checksums.txt` 或 `sha256sum -c checksums.txt`。如果只下载了一个发布包，可用 `shasum -a 256 文件名`、`sha256sum 文件名` 或 PowerShell 的 `Get-FileHash -Algorithm SHA256 文件名`，与清单中同名文件的摘要比对。
