# PagaCode 协议 v1

PagaShell 把已登记的单个项目映射为本机 MCP 工具。外部客户端调用 `project_<op>`，参数就是下表中的 `args`。`hello`、`describe` 属于内部操作。使用 PagaShell 的 MCP 服务时，由客户端完成 MCP 初始化，PagaShell 自行处理助手握手、审批与远端通道复用。

## 传输和生命周期

`pagacode serve` 在非交互式 SSH 通道内使用 UTF-8 JSON Lines。每个请求一行，必须以换行符结束。请求上限 512 KiB，回复上限 128 KiB。客户端每次只发送一个请求，等待相同 `id` 的响应。关闭标准输入即结束连接。遇到超时、截断、多帧或 ID 错位应丢弃连接，不要自动重发写入请求。

```json
{"id":1,"op":"hello","args":{"protocol":1,"project":"demo","access":"code","writable":true,"run":true}}
```

`project` 是远端项目 ID 或登记的绝对目录。`access` 为 `status`、`view` 或 `code`。布尔值 `writable`、`run` 默认关闭。请求越权时握手失败，成功后不能切换项目。登记命令会在发布配置前构建默认 SQLite 索引，`--fts` 会同时建立正文候选索引。每个请求仅接受该操作已定义的参数。

```json
{"id":1,"result":{"protocol":1,"version":"0.1.0","os":"linux","arch":"x86_64","project":"demo","access":"code","writable":true,"git":true,"index":"fts","graph":true,"tasks":["test"],"languages":["c"],"cache":null}}
```

请求失败时回复形如 `{"id":2,"error":"access_denied"}`。返回的是固定错误码。常见情况包括 `project_not_registered`、`protocol_mismatch`、`policy_changed`、`root_changed`、`conflict`、`stale_cursor`、`change_expired` 和 `split_large_response`。多文件写入还要检查成功响应的 `result.error` 和 `result.files`。

## 操作

| op | args 示例 | 行为 |
| --- | --- | --- |
| `status` | `{}` | 当前连接能力与缓存统计 |
| `search` | `{"kind":"file","glob":"**/*.java","limit":20}` | 文件名检索 |
| `search` | `{"kind":"symbol","query":"Ledger"}` | 符号、类型和起止行 |
| `search` | `{"kind":"text","query":"^class ","regex":true,"ignore_case":false}` | UTF-8 单行匹配，返回位置和有限上下文 |
| `refresh` | `{}` | 重新扫描并在预算内重建索引 |
| `graph` | `{"symbol":"Ledger","relation":"calls","direction":"out","depth":2}` | 查询有界的声明、引用和调用关系图 |
| `read` | `{"files":[{"path":"lib/app.dart","symbol":"build"},{"path":"src/A.java","start_line":10,"max_lines":15}]}` | 批量读取符号或范围 |
| `preview` | `{"files":[{"path":"src/A.java","edits":[{"old_text":"int a;","new_text":"long a;"}]}]}` | 只返回差异与内存中的改动 ID |
| `describe` | `{"change_id":"…"}` | 内部审批前获取仍可操作的文件和原始差异 |
| `apply` | `{"change_id":"…"}` | 批量复核旧版本，逐文件应用 |
| `rollback` | `{"change_id":"…"}` | 同一通道内复核版本并反向恢复已写入文件 |
| `git_status` | `{}` | 工作区相对路径及两位 Git 状态 |
| `git_diff` | `{"path":"src/A.java","staged":false}` | 默认比较工作区与暂存区，`staged: true` 比较暂存区与 HEAD |
| `task_start` | `{"name":"test"}` | 启动一个已配置的任务，返回 `task_id` |
| `task_list` | `{}` | 查询同一项目策略下的近期任务，可在重连后使用 |
| `task_status` | `{"task_id":"…"}` | 任务状态、退出码、测试统计和权限允许的诊断 |
| `task_cancel` | `{"task_id":"…"}` | 请求取消，继续查询直到任务结束 |
| `lsp` | `{"path":"src/main.c","method":"definition","line":2,"column":24}` | 还支持 `references`、`hover`、`diagnostic`。诊断无需位置 |

## 最小化上下文

1. 先查路径或符号，再读具体行。`search` 可加 `glob`、`limit`、`ignore_case` 和 `encoding`。普通续页沿用查询及 `revision`，将 `next_offset` 传为 `offset`。扫描预算用完时还要把 `next_path` 作为 `start_path`。如果下一页没有新的 `next_path`，保留之前的 `start_path`。遇到 `stale_cursor` 从第一页重新查询。
2. `incomplete: true` 表示仍在更新、扫描预算耗尽或目录遍历受限。检查 `skipped`，必要时缩小模块、稍后重查或仅在首个请求加 `refresh: true`。`result_sha256` 可在相同检索中作为 `if_result_sha256`，内容和版本都未变化时只返回摘要。
3. `graph` 只返回路径、符号名、种类、行号和有界边，不返回源码正文。关系支持 `imports`、`calls`、`contains`、`inherits` 和 `uses`，并提供 `direction` 与最多 3 层 `depth`。缓存状态的 `graph.languages` 统计常见源码、配置和文档文件，只有具备语法解析器的语言会产生声明和引用拓扑。
4. `read` 按原文件返回 `sha256`。复查相同范围时传入 `if_sha256`，文件未变则仅返回 `unchanged: true` 等元数据。换到新范围时不要沿用该条件。把 `next_start_line`、`next_column` 分别传为 `start_line`、`start_column`。按符号时不要指定起始位置。行列从 1 开始，列按 UTF-16 码元计算。
5. `preview` 的 `edits` 按顺序使用精确字符串替换，每项默认必须恰好匹配一次，可设置 `expected_count`。可加 `expected_sha256` 拒绝基于旧版本的修改。全文替换必须同时给出 `content` 和 `expected_sha256`。新文件用 `create: true` 加 `content`，父目录需存在。单次差异上限 24,000 字节。`changed: false` 代表无需写入。
6. `task_status` 使用 `queued`、`running`、`succeeded`、`failed`、`timed_out`、`cancelled`、`interrupted` 或 `policy_changed`。原始输出不回传，测试统计与诊断为尽力解析。`truncated` 或 `omitted` 提示输出有限。任务取消、客户端断开和进程退出不会撤销已产生的构建副作用。

Git 仅支持登记目录本身包含真实 `.git` 目录的普通工作区，不接受任意版本、参数或 shell 命令。差异按 Git blob 和当前文件的 UTF-8 文本生成，不执行自定义 diff 工具。LSP 仅调用配置的 stdio 服务器，忽略修改工作区的请求。跨项目位置会被过滤。
