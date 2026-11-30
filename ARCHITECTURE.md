# 架构：从一个闭源 Electron 编辑器的静态观察到 Rust 重构

本文记录两件事：

1. 用 REA 对一个闭源 Electron 编辑器（本机安装版 1.9.5）做了哪些只读观察，证据是什么；
2. 这些观察如何映射到本项目的 Rust 模块，以及哪里故意不照抄。

原则：只读取本机已安装的发行物（可执行文件、asar、明文资源），用于理解架构与互操作，**不复制**其代码、样式、主题、图标或任何资源，**不做**授权绕过。观察结论全部标注 `观察` / `推断`。

## 1. 观察

| 项 | 结果 | 证据 |
|---|---|---|
| 外壳 | Electron（PE，177,866,112 B，sha256 `6545d17e…`） | `inspect_electron_fuses` @ `ev_461c1a75…` |
| fuses | RunAsNode **启用**、Node CLI inspector **启用**、asar 完整性校验 **关闭**、OnlyLoadAppFromAsar **关闭** | 同上 |
| 应用包 | `resources/app.asar` 188,485 B，只有 4 个条目：`atom.js`（187,460 B，主进程）、`main.node`（1,092,608 B 原生 addon，PE）等 | `inspect_artifact` @ `ev_eff8fa2f…` |
| 第三方库包 | `resources/lib.asar` 10,406,583 B / 41 条目：MathJax3（`tex-svg-full.js` 2,275,148 B）、mermaid 3,344,366 B + zenuml 849,077 B、CodeMirror `mode.min.js` 566,433 B、jimp、pdf-lib、aws-sdk | `inspect_artifact` @ `ev_03b3d952…` |
| 渲染端 | `resources/appsrc/window/frame.js` 1,641,581 B，31 行（压缩），AST 486,887 节点 | `analyze_javascript_application`（appsrc 目录） |
| 渲染端依赖信号 | CodeMirror ×178、rangy（选区）×27、MathJax ×40、mermaid ×53、DOMPurify、undo ×585、outline ×240、footnote ×133、spellcheck ×38、pandoc ×34 | 对 `frame.js` 的字符串统计 |
| 编辑器模型 | contenteditable ×141；块类名 `md-p / md-heading / md-fence(s) / md-math-block / md-table / md-list-item / md-task-list-item / md-quote / md-hr / md-fn`；即时渲染标记 `md-auto-hide / md-auto-disp / md-expand-on-selection / md-focus` | `window.html`（91,579 B）+ 类名抽取 |
| 侧栏 | `outline-content`、`file-library-tree`、搜索面板含 case/word/regexp 三个开关、`info-panel` | `window.html` 的 id/class |
| 周边 SPA | `page-dist/` 是 React 打包产物（Preferences / License / Welcome chunk） | `page-dist/static/js/*.chunk.js` |

> ⚠️ 顺带一提：这个安装目录里有 `license-gen.exe`（目标应用 官方发行物里没有这个文件名），且 REA 的 asar 完整性检查报了两处 `integrity_contradictions`（`atom.js`、`main.node` 的声明哈希与实际字节不符）。也就是说这台机器上的 目标应用 很可能是被重新打包/改动过的版本。建议从官网重新下载核对。

### 由此得到的结构判断（推断）

```
Electron(目标应用.exe)
 ├─ app.asar: atom.js       主进程：窗口、菜单、文件、更新
 │            main.node     原生 addon：系统集成
 ├─ appsrc/window/frame.js  渲染端编辑器（单文件，约 1.6 MB）
 │    ├─ 自研 contenteditable 编辑器 + 自研 undo 栈
 │    ├─ CodeMirror 5（代码块 / 源码模式）
 │    ├─ rangy（DOM 选区）
 │    └─ MathJax3 / mermaid / DOMPurify / jimp / pdf-lib / pandoc（调外部）
 ├─ lib.asar                上述第三方渲染库
 └─ page-dist               设置/许可/欢迎页（React）
```

即时渲染的机制在类名里有直接痕迹：`md-auto-hide` / `md-auto-disp` / `md-expand-on-selection` —— 标记默认隐藏，命中选区或聚焦时再显示。这正是本项目 `md-marker` + `.md-line.is-active .md-marker { display: inline } 做的事。

## 2. 映射到 Rust

| 关注点 | 本项目模块 | 差别 |
|---|---|---|
| end-block 列表 | `block::parse_blocks` | 行级状态机，输出 `Block{kind,start,end,indent}` |
| 行内标记 | `inline::scan_line` | 输出 `Span{start,end,kind}`；不建 AST，够渲染即可 |
| 即时渲染 | `render::build` | 每行 → `Run{t,c}` 列表；标记 run 带 `md-marker` 类，由 CSS 显隐 |
| 选区/光标 | 前端 `caretPos/setCaret` | 以 (行序号, 字符列) 定位，不依赖浏览器 Range 序列化 |
| undo 栈 | `history::History` | 快照栈，上限 200；前端只发 "编辑后的全文" |
| 大纲 | `outline::build` + `slug` | 相同语义 |
| 搜索 | `search` | 字面/全词/正则 + 全部替换 |
| 导出 | `export::to_html` | pulldown-cmark 生成规范 HTML，样式内联，零外链 |
| Electron 外壳 | `mdrs serve` | std `TcpListener` + 极简 JSON API，前端资源 `include_str!` 进二进制 |
| pandoc / pdf-lib / jimp / aws-sdk | 不实现 | 见 README「未做」 |

## 3. 为什么这样切

**1）DOM 是编辑面，不是真相。**
contenteditable 是唯一能免费拿到"光标、输入法、选区、拖放"的现成方案，但它不可靠；所以项目把 DOM 当输入设备：任何编辑都回读成纯文本，交给 Rust 解析，再用 Rust 的视图载荷重画。为了让回读无损，隐藏标记必须仍然是 DOM 文本节点（`display:none` 而不是删掉），于是 `textContent` 逐字符等于源文档。

**2）结构编辑先动 DOM。**
回车/粘贴/缩进如果走"先请求、等响应再重画"，用户在响应回来前继续打字就会丢字。所以这类操作直接在本地拆行/插行，再合并成一次同步。

**3）一次只有一个请求在飞。**
`editSeq` 每次编辑递增；响应回来时序号已过期就丢弃，绝不用旧视图覆盖新输入。这条规则修掉了开发中出现过的两个真实 bug：字符被吞、光标回跳。

**4）块解析不做完整 CommonMark。**
编辑体验只需要"这一行是什么块 + 行内标记在哪"。完整规范交给导出路径（pulldown-cmark）。两套消费者、一份文本，避免把 CommonMark 的正确性负担压在编辑器热路径上。

## 4. 测试

`cargo test` 覆盖：块分类（front matter/标题/围栏/表格/任务/数学/分隔线）、**视图逐字符还原原文**、大纲去标记、标记只在活动行出现、CJK 字数、撤销重做、大小写不敏感查找、全部替换、导出自包含。

其中"视图逐字符还原"是不变量测试：把 `View` 里所有 run 的文本拼回 `\n`，，必须与 `Doc::text()` 完全相等。DOM 回读之所以敢用，全靠这条。

## 5. 关于能不能拿到 目标应用 源码

结论：拿不到。目标应用 从 0.x 到 1.9.5 从未开源，官网只发安装包与授权。

安装包里确实有可读的 JavaScript，但那是打包产物，不是源码。对 E:\目标应用 全量扫描（18 个 .js）的结果：

| 观察 | 数字 |
|---|---|
| source map 文件 | 0 个（frame.js、React chunk 里都还留着 sourceMappingURL 注释，指向的 .map 已被删除） |
| appsrc/window/frame.js | 1,641,581 B / 31 行，平均行长 52,954，最长单行 688,324 字符 |
| 注释 | 块注释 0、行内注释 0（全部被剥掉） |
| 标识符 | 保留（undoManager、getSelection、createElement、spellcheck 等），说明收尾时只压缩不混淆 |
| appsrc/finder-worker.js | 10,000 B / 416 行、行长不超过 151，未压缩（唯一接近源码形态的文件） |

也就是说：能读（标识符还在），但改不动也搬不走——没有注释、没有模块边界、没有原始文件名、没有类型；真要还原等价于一轮人工反编译。而且即使还原出来，它是 目标应用 的衍生作品，不能重新发布或作为自己产品的基础。

本项目因此只使用行为与结构层面的结论（块分类、标记隐藏策略、编辑器分层），代码全部重写。需要某个功能的行为细节时，正确做法是用 REA 观察行为，再写自己的实现，而不是搬运打包产物。

## 6. 表格：渲染态与编辑态

目标应用 的表格是长期可视化的，这在本项目的架构里要额外设计一步，因为不变量是 DOM 文本等于源文本。

现在的做法（B 方案）：

- **渲染态**：`table.block` 在 view 载荷里被解析成 `tables[]`（表头/行/对齐），前端据此把这几行替换成一个只读 `<table>`，源码行缓存在 `state.tableLines[start]`。
- **编辑态**：点击渲染态的表格 → 请求 `/api/table/get` → 换成 `contenteditable` 单元格；单元格编辑不进入文本同步管线，`readText()` 用缓存行兜底。
- **提交**：Tab/Enter/增删行列/改对齐/Esc/点外部 → 收集整张表 → `/api/table/set` → Rust 用 `table::to_lines` 重新序列化（CJK 宽度按 2 计、`\|` 转义、按对齐补空格）→ 全量文本回到 `Engine::apply`，撤销栈正常记录。
- **为什么不在前端序列化**：宽度计算、转义、对齐行生成只有一份实现，放在 Rust 里就能被单测固定住（9 个表格测试，含往返一致、CJK 等宽、转义管道、增删行列）。

已知取舍：列宽不可拖拽（Markdown 不存列宽）。

### 6.1 单元格行内语法与合并

- 单元格内容走 `render::runs_for`（与正文同一个行内扫描器），所以 `**粗体**`、``code``、`==高亮==` 在渲染态就是真样式；DOM 里仍然保留标记文本，`textContent` 回读不变。
- 单元格失焦时前端调用 `/api/runs` 让 Rust 重新算一遍 runs 再重绘，所以“刚打完字”的格子离开后立刻恢复渲染样式，不需要整表提交。
- 合并是前端几何计算 + 文本标记：`^` 向上合并、`<` 向左合并，只允许直接相邻且相邻格本身是锚点（避免一个格子被吞两次造成表格错位）；Rust 侧把它当普通文本，序列化天然保留。
- 已知代价：被合并掉的格子原内容会被标记替换（Markdown 没有地方存它），拆分后为空；不做跨表头合并。