# mdrs

一个用 **Rust 编写的所见即所得 Markdown 编辑器**：文档引擎、块解析、即时渲染指令、导出、搜索、撤销全部在 Rust 里，浏览器只负责画像素。

> 这是独立实现：代码、样式、字体、图标、主题都从零写起，不包含任何第三方产品的代码或资源，也不含授权绕过逻辑。

## 为什么这么切

立项时用 REA 只读观察过一个闭源 Electron 架构的 Markdown 编辑器（Chromium 渲染 + JS 编辑器 + CodeMirror 5 代码块），观察记录在 [ARCHITECTURE.md](ARCHITECTURE.md)。下面只保留可复用的架构判断，不涉及该产品本身。

Rust 版保留了这个"分层"，但把重的那一半搬到 Rust：

| 关注点 | mdrs 的做法 |
|---|---|---|
| 外壳 | Electron + 原生 addon | 单个 Rust 可执行文件 + 内嵌 HTTP 服务 |
| 文档模型 | JS 里的 end-block 列表（md-* 类名） | crate 里的 `block::parse_blocks` |
| 即时渲染 | 行内标记默认隐藏、聚焦行显示 | `render::build` 输出 run 列表，CSS 负责显隐 |
| 导出 | pandoc / pdf-lib | pulldown-cmark 直接生成自包含 HTML |
| 撤销 | JS undo 栈 | `history::History` 快照栈 |
| 渲染增强 | MathJax、mermaid（第三方包打包进 lib.asar） | 未实现（见"未做"） |

## 平台差异：手机做什么、桌面做什么

同一套前端，按运行环境分叉（页面检测 `window.mdrs` 桥或 `?embed=1`）：

| | 手机（Android） | 桌面（Windows） |
|---|---|---|
| 输入 | **键盘上方快捷条**：H1 / 粗体 / 斜体 / 行内代码 / 引用 / 列表 / 链接 / 撤销 / 重做，`mousedown` 阻止默认行为以保住光标 | 全量快捷键 + 可改键（设置 → 快捷键） |
| 字号 | 设置 → 编辑：小 / 标准 / 大 / 特大 | 同左，另支持 **Ctrl + 滚轮**连续缩放 |
| 拼写检查 | 默认**关闭**（中文输入法会误触发） | 默认**开启**（浏览器内置词典） |
| 文件 | SAF：单文件打开 / 另存为，或选一个文件夹浏览整棵树 | 本地路径：打开文件、打开文件夹、快速打开 |
| 更新 | 应用内下载 APK → 交系统安装器 | 检查更新给出版本与下载地址 |
| 导出 | 隐藏（系统分享更自然） | 导出 HTML / 打印成 PDF |
| 其它 | 状态栏/导航栏跟随页面主题，安全区留白 | 标签页标题跟随文档名与未保存状态 |
## 下载与更新

| 平台 | 产物 | 说明 |
|---|---|---|
| Windows | `dianmo-windows-<版本>.exe` | 双击即起本地服务并打开浏览器 |
| Android | `dianmo-android-<版本>.apk` | 纯 arm64；包名 `rs.mdrs.app` |

产物都在 [Releases](https://github.com/YouRanxi/dianmo/releases) 里。

**检查更新**：设置 → 关于 → 「检查更新」，比对 `api.github.com/repos/YouRanxi/dianmo/releases/latest`：

- 桌面版由 Rust 侧调用 `curl` 请求（不引入 HTTP 依赖），也可以 `mdrs check-update` 直接在命令行看 JSON
- Android 由原生 `HttpURLConnection` 完成（WebView 里没有 curl），启动时每天最多自动查一次，有新版弹窗并跳转下载页
- 版本号只有一个来源：`crates/mdrs/src/version.rs`；Android 侧读 APK 的 `versionName`
## 目录

```
mdrs/
  Cargo.toml              工作区
  crates/mdcore/          Rust 文档引擎（库）
    src/document.rs       文本 + 行索引（CRLF 感知）
    src/block.rs          行级块分类：标题/列表/任务/围栏/数学/表格/引用/脚注/TOC
    src/inline.rs         行内扫描：代码、链接、强调、删除线、高亮、数学、HTML
    src/render.rs         视图载荷（行 → 带类名的 run），即时渲染的核心
    src/outline.rs        大纲 / 锚点
    src/stats.rs          字数（CJK 感知）
    src/search.rs         查找 / 全词 / 正则 / 全部替换
    src/export.rs         HTML 导出（含 theme.css 内联样式）
    src/history.rs        撤销 / 重做
    src/lib.rs            Engine 门面 + 18 个单元测试
  crates/mdrs/            可执行文件
    src/main.rs           CLI：serve / render / stats
    src/server.rs         极简 HTTP + JSON API（std 实现，无框架）
  frontend/               内嵌进二进制的 UI（无 npm，无构建步骤）
```

## 跑起来

首次启动没有给文件参数时，编辑器会把示例笔记写到 `<应用数据>/dianmo/notes/欢迎使用点墨.md` 并打开它（Windows 的 `<应用数据>` 是 `%APPDATA%`），所以开屏就有真实路径、自动保存和版本历史都正常工作；之后改过的内容不会被示例覆盖。


```bash
cargo build              # 约 5 秒（依赖：serde/serde_json/regex/pulldown-cmark）
cargo test               # 18 个引擎测试
./target/debug/mdrs serve note.md --port 7801
```

不指定文件时打开欢迎文档。`serve` 会自己拉起浏览器；`--no-open` 可以关掉。

其他子命令：

```bash
mdrs render note.md -o note.html      # 自包含 HTML（无外链字体/CSS）
mdrs stats note.md                    # 词数/字符/CJK/行数/阅读分钟
```

## 快捷键

| 类别 | 快捷键 | 作用 |
|---|---|---|
| 文件 | `Ctrl+S` / `Ctrl+Shift+S` / `Ctrl+O` / `Ctrl+E` | 保存 / 另存为 / 打开 / 导出 HTML |
| 编辑 | `Ctrl+Z`、`Ctrl+Shift+Z` 或 `Ctrl+Y` | 撤销 / 重做（历史在 Rust 里） |
| 编辑 | `Ctrl+F` / `Ctrl+H` / `F3` / `Shift+F3` | 查找 / 替换 / 下一个 / 上一个 |
| 视图 | `Ctrl+/` 或左下 `</>` / `Ctrl+Shift+L` / `Ctrl+,` | 源码模式 / 折叠侧栏 / 打开设置 |
| 行内 | `Ctrl+B` / `Ctrl+I` / `Ctrl+Shift+X` / `Ctrl+Shift+H` | 粗体 / 斜体 / 删除线 / 高亮 |
| 行内 | `Ctrl+Shift+\`` / `Ctrl+Shift+M` / `Ctrl+K` | 行内代码 / 行内公式 / 链接 |
| 块 | `Ctrl+1`…`Ctrl+6` / `Ctrl+0` | 设为 N 级标题（再按同级别取消）/ 段落 |
| 块 | `Ctrl+Shift+Q` / `Ctrl+Shift+K` | 引用 / 代码块（都可再按取消） |
| 块 | `Ctrl+Shift+U` / `Ctrl+Shift+O` / `Ctrl+Shift+T` | 无序 / 有序 / 任务列表（可互相切换） |
| 行 | `Alt+↑` / `Alt+↓` / `Ctrl+Shift+D` / `Ctrl+Shift+Backspace` | 上移 / 下移 / 复制当前行 / 删除当前行 |
| 行 | `Tab` / `Shift+Tab` / `Enter` | 缩进 / 反缩进 / 续列表（空项跳出列表） |
| 表格 | 点击表格 · `Tab` · `Enter` · `Esc` | 进入编辑 · 跳格 · 下移一行 · 提交退出 |

块级和行级命令都作用于**选区覆盖的所有行**；改的是 Markdown 源码，所以和打字一样进撤销栈。

键位差异：无序/有序列表这里用 `U`/`O`/`T`（unordered / ordered / task），避免与中文输入法下的方括号冲突。

**刻意不做**：`Ctrl+U` 下划线（Markdown 没有，已拦截，避免浏览器插入 `<u>` 后又被重绘丢掉）；`Ctrl+P` 快速打开（还没有最近文件库）；拼写检查。
## 数学 / 代码 / 脚注

**数学**：块级公式用 [KaTeX](https://katex.org/)（v0.16.11，MIT）离屏渲染，`$$ … $$` 之间的内容按 LaTeX 排版；行内 `$…$` 仍是斜体文本（还没接行内渲染）。

**代码**：围栏代码块用 [highlight.js](https://highlightjs.org/)（11.9，BSD-3-Clause）高亮，语言取自围栏的 info 串，未识别的语言走自动检测。

两者都不在 npm 里：`frontend/vendor/` 下的 `katex.min.js` / `katex.min.css` / `hljs.min.js` / `hljs-theme.css` 在编译时用 `include_str!` 编进二进制，服务端按 `/vendor/*` 路由发出，所以离线可用。

**KaTeX 的字体必须一起带**：`katex.min.css` 里 `url(fonts/…)` 指向 20 个 woff2，缺了它们浏览器回退到系统 serif，公式的积分号、上下限、分数会因为 em 度量全错而散架（本项目就踩过这个坑）。`frontend/vendor/fonts/` 共 254 KB，编译期 `include_bytes!` 内嵌，`/vendor/fonts/<name>` 由 `font_bytes()` 白名单提供。

**交互**：光标不在块内时显示渲染结果；点一下公式或代码，会切回源码行（光标落在内容行，不是围栏行），离开后自动恢复渲染。源码行始终缓存，`readText()` 的回读不受渲染影响。

**脚注**：`[^1]` 引用渲染成上标编号（原文本保留在 DOM 里，只是字号归零，用 `::after` 画编号），定义行渲染成编号 + 灰色小字；编号来自脚注 id。


**编辑态也高亮**：光标进入围栏后，源码行按同一语言着色（`highlightLines()` 先把整块交给 hljs，再按换行拆回各行，token 只包裹文本，`textContent` 不变）；离开块后恢复整块渲染。

**语言徽标在代码块内部**：右上角一颗可编辑的小胶囊，显示当前语言、点进去直接改（`Enter`/失焦提交，`Esc` 取消）。

语言标签的做法（`frame.js` 里的 `code-tooltip` / `ty-cm-lang-input`）：

```html
<div class="code-tooltip" contenteditable="false">
  <span class="ty-cm-lang-input" contenteditable placeholder="code language">http</span>
</div>
```

区别有两处：

1. 用 `<input>` 而不是 `contenteditable` 的 span —— input 的 `value` 不是文本节点，`readText()` 的 `textContent` 回读完全不受影响。
2. 候选菜单是自己画的（`.code-lang-menu`），不用 `<datalist>`：Chromium 会给带 `list` 的输入框画原生下拉箭头（实测出现两个），而且它藏在 shadow DOM 里不好稳定去掉。

写入时改的是**围栏首行的 info 串**（`setFenceLang()` 用正则保留缩进和反引号个数），因此撤销、保存、渲染都走同一条文本链路。
已知限制：导出的 HTML 里公式仍是原始 LaTeX（导出走 pulldown-cmark，没有接 KaTeX）；行内公式未渲染。
## 设置面板

点右上角 `⚙` 或按 `Ctrl+,` 打开设置（`Esc` / 点遮罩关闭）。左侧分类：**快捷键** / **关于**。

「快捷键」列出全部 35 个命令，每个都可以改键：

- 点按键胶囊 → 显示「按下组合键…」→ 按下新的组合键即保存（必须有 Ctrl / Alt / Shift）
- `Esc` 取消录制，`Backspace` 清空该绑定（命令暂时不可用）
- 冲突会被拒绝并提示，例如 `Ctrl+S 已被「保存」占用`，被拒后 UI 自动回滚到服务器上的值
- 右侧 `↺` 单项恢复默认，顶部「恢复默认」整体重置

绑定保存在服务端，跟着用户走而不是浏览器：

| 平台 | 路径 |
|---|---|
| Windows | `%APPDATA%\mdrs\keymap.json` |
| macOS | `~/Library/Application Support/mdrs/keymap.json` |
| Linux | `~/.config/mdrs/keymap.json` |

默认表在 Rust 侧（`crates/mdrs/src/keymap.rs`）；未知命令会被丢弃，重复绑定和非法键名会被拒绝。改完立刻生效，不需要刷新。
## 已实现

- 块级即时渲染：标题、无序/有序/任务列表、引用、围栏代码、数学块、表格、分隔线、脚注、TOC、YAML front matter、HTML 块
- 标记默认隐藏、光标所在行显示原始标记
- 行内样式：粗体、斜体、删除线、高亮、行内代码、链接（非活动行隐藏 URL）、行内数学、图片 alt
- **快捷键格式化**：Ctrl+B / Ctrl+I / Ctrl+Shift+X / Ctrl+Shift+H 直接改 Markdown 标记（选中即包裹、再按即取消、无选区插入一对并居中光标、跨行逐行包裹）；表格单元格内同样可用
- 拦截 contenteditable 的 `execCommand('bold')`：否则浏览器插入的 `<b>` 会在下一次重绘时丢失（这正是"加粗一选中就恢复"的原因）
- 列表续行、空列表项跳出列表、多行粘贴/拖放文件、IME（中文输入法）合成保护
- Rust 侧撤销/重做（200 步）、脏标记、Ctrl+S 保存、最近路径
- 全文查找 + 全部替换（大小写/全词/正则）
- **源码模式**（工具栏 `</>` 或 `Ctrl+/`）：Rust 侧 `render::build_source` 逐行原样输出，等宽显示，标记全部可见；有专门的逐字符一致性测试
- **可视化表格**：表格块始终渲染成真表格；点一下进入编辑态（单元格可编辑、Tab/Shift+Tab 跳格、Enter 下移一行、末格自动加行），工具栏支持增删行列、`并上 / 并左 / 拆分`、左/中/右对齐，Esc 或点外部提交。提交时由 Rust 重新序列化成对齐的管道表格
- **单元格内行内语法**：粗体/斜体/删除线/高亮/行内代码/链接都按即时渲染显示（标记在单元格聚焦时显示、离开后隐藏）；编辑时仍是纯文本，回读无损
- **合并单元格**：单元格整格写 `^` 与上格合并、`<` 与左格合并，渲染成 `rowspan`/`colspan`；这是 Markdown 之外的扩展，导出 HTML 时会原样作为文本（需要真表格请用导出后的表格结构）
- 表格与正文共用同一套模型：`crates/mdcore/src/table.rs`（解析 / 归一化 / 序列化，9 个测试）
- 导出单文件 HTML，自带亮暗配色，零外链
- CJK 友好字数统计

## 未做（明确边界）

- **表格不支持列宽拖拽**：列宽由内容自适应；Markdown 里也不存列宽，改了也留不住。
- **合并单元格是扩展语法**：`^` 表示与上格合并、`<` 表示与左格合并；只能合并直接相邻且未被占用的格子，被吞掉的格子内容会被标记覆盖（拆分后为空）。
- **数学公式只做样式**，不接 MathJax/KaTeX；要真渲染需要在导出与预览里加渲染器。
- **mermaid 图、图片粘贴上传、拼写检查、PDF/Word 导出** 未实现。
- **不是 CommonMark 完整实现**：块解析是行级的，用于编辑体验；导出走 pulldown-cmark 保证输出规范。
- 文件/文件夹侧栏、快速打开、主题市场未做（侧栏目前只有大纲和搜索）。

## 设计要点

1. **DOM 是编辑面，Rust 是真相**。隐藏标记以文本节点形式留在 DOM 里，所以 `textContent` 回读与源文档逐字符相等——不需要"显示文本 ↔ 源文本"映射表。
2. **结构编辑先改 DOM 再同步**。回车、粘贴、缩进直接在本地拆分/插入行，随后合并成一次全量同步，避免"请求在飞、用户继续输入"的覆盖竞态。
3. **单请求在飞**：`editSeq` 递增，过期响应直接丢弃，不拿旧视图覆盖新输入。
4. **零前端依赖**：没有 npm、没有打包步骤，`include_str!` 把 index.html/app.css/app.js 编进二进制。

## 故障排查

- **点了没反应 / 状态栏出现红色「引擎未连接」**：mdrs 进程已经不在了。重新 `mdrs serve …`，然后刷新页面。
  （点击后会立刻显示「切换到源码模式…」，2.5 秒内没等到响应才判定断线——这样按钮不会像死了一样。）
- **功能像是没生效、界面是旧的**：浏览器仍持有旧的 `app.js`。`Ctrl+F5` 强刷即可；前端资源随二进制内嵌，改了 Rust 侧就要重新 `cargo build` 才会生效。
- **端口被占**：`mdrs serve --port 7802`。

## 三个特性

把“笔记就是磁盘上的文件”作为产品前提，并用专门的设计文档推敲了专注/打字机的交互。落地了三件事：

**1. 文件侧栏（真文件夹）**

- 侧栏「文件」页签 →「打开文件夹」→ 左侧树按需展开（懒加载，服务端只列目录与 `.md/.markdown/.mdown/.txt`）
- 点文件直接在当前窗口打开，当前文件高亮；文件夹选择记在 localStorage
- 跳过 `node_modules` / `target` / `.git` 等目录与隐藏文件

**2. 快速打开 `Ctrl+P`**

- 服务端在文件夹内递归找 Markdown（上限 5000 次目录项、返回 400 条），前端按**文件名优先**做子序列模糊匹配
- `↑`/`↓` 选择，`Enter` 打开，`Esc` 关闭

**3. 专注模式 `F8` / 打字机模式 `F9`**

- 专注：只把当前段落保持不透明，其余调暗（调暗，而不是隐藏侧栏）
- 打字机：光标行始终滚到视口中间
- 两者都是可改键的命令，状态记在 localStorage

### 顺带修掉的崩溃

打开 `README.md` 时 `mdrs` 直接挂掉，两个原因：

1. `task_marker` 用 `&rest[..3]` 按**字节**切中文列表项（`- x 快速…`），撞上 UTF-8 边界 panic；改为按字符取。
2. 该 panic 发生在持有 `Mutex` 时，锁被 poison，之后每个请求 `.unwrap()` 都 panic —— 服务器看起来“还活着”但全部 500/空响应。现在 `lock_session()` 会从 poison 恢复。

同类风险一并扫了 `render.rs` 的块前缀切片：缩进原来用**列宽**当字节偏移（Tab 会算成 4），已改为按字节起点 + `is_char_boundary` 收敛。
## 视觉细节

**滚动条**：细条 + 圆角 + 透明轨道，亮色用中性灰、暗色用冷白半透明，`scrollbar-width`/`scrollbar-color` 与 `::-webkit-scrollbar-*` 双写，Firefox 与 Chromium 都能生效。

**代码配色**：不再依赖 highlight.js 的 GitHub 亮色主题（它在暗色背景下会把字符串画成深蓝、几乎看不见）。改成自己的 token 调色板——`--tok-keyword / string / number / comment / func / type / attr / tag / variable / meta / add / del`，亮暗各一套，覆盖 keyword、built_in、literal、string、regexp、number、comment、title、type、attr、tag、variable、meta、addition、deletion 等类。

**列表**：`-`/`1.` 标记被隐藏后由 `::before` 重新绘制——无序项按嵌套层级换符号（• / ◦ / ▪），有序项从源码行取回原始编号（`data-num`），任务项用 15px 的方框（对勾在勾选态显示），层级缩进通过 `--li` 变量控制。

> 顺手修的一个隐藏 bug：`.md-checkbox` 为了隐藏 `[x]` 文字设了 `font-size: 0`，而尺寸写的是 `.92em` —— 于是方框被算成 0，只剩 3px 边框。改成 px 后才是正常的 15px。
## 一轮外部优化的审计（Gemini 4 Argon）

复查结论：改动方向正确，没有引入回归（`cargo test` 44 passed，浏览器端逐项验过）。它们修的是几个真问题：

| 改动 | 之前的问题 |
|---|---|
| **CSRF token + Host/Origin 校验** | 任何网页都能 POST `127.0.0.1:7801/api/edit` 覆盖你的文件；现在要求 `X-Mdrs-Token`（GET `/api/boot` 下发），并校验 `Host`/`Origin`、限制头部长度与 32MB 请求体 |
| **导出转义** | `Event::Html` 原样输出，导出文件里的 `<script>` 会执行；现在默认转成文本，`javascript:` 链接被抹成 `#` |
| **`\*` 不闭合强调** | `**a \* b**` 的强调区间被提前截断 |
| **单行 `$ E=mc^2 $` 与未闭合围栏** | 单行公式完全不渲染；且 ` ```python ` 被误判为闭合围栏，导致代码块内容少一行 |
| **搜索列号用 UTF-16** | JS 的 `Range` 偏移是 UTF-16，Rust 用字符数——含 emoji 的行跳转偏移一格 |

复查时补的三个缺口：

1. **查找框回车没绑定**：`#q` 只绑了 `input`，按回车什么都不发生。现在 `Enter` → 下一个、`Shift+Enter` → 上一个、`Esc` → 回到正文。
2. **token 用的是 `DefaultHasher`**：这是固定密钥的 SipHash，知道启动时间与 pid 就能复现。改成 `RandomState::new().build_hasher()`（每个实例由 OS 熵播种）后再混入时间戳与 pid。
3. **IPv6 回环被拒**：`is_local_host` 用 `split(':')` 取主机名，`[::1]:7801` 只切出 `[`，于是 `http://[::1]:7801` 全站 403。现在先剥方括号再比较。

脚本调用提醒：所有会写文件的接口现在都要带令牌——

```text
GET  /api/boot            -> { token, view, text, ... }
POST /api/edit            (X-Mdrs-Token: <token>)
```

**待决策**：导出现在默认不放过原始 HTML（`allow_raw_html: false`）。安全上更稳，但 很多人习惯在 Markdown 里写 `<div>`、`<br>`、`<details>`，导出后会被转义成可见文本。要不要在导出时加一个「允许原始 HTML」开关？
## 发布构建（exe / apk）

| 产物 | 之前 | 现在 | 做法 |
|---|---|---|---|
| `dist/mdrs.exe` | 3.73 MB | **2.61 MB** | `[profile.release]` 改为 `lto = "fat"` + `codegen-units = 1` + `opt-level = "z"` + `strip` |
| `dist/mdrs.apk` | 7.53 MB | **1.31 MB** | 只保留 `arm64-v8a`（去掉 4.1 MB 的 x86_64 库）、native 库改用 deflate 压缩、`.so` 按新 release 配置重编（3.77 → 3.23 MB） |

```powershell
cargo build --release                      # exe
powershell -File android\build.ps1 -Rust   # apk（arm64）
powershell -File android\build.ps1 -Rust -AllAbis   # 连 x86_64 一起出，给模拟器用
```

`android/build.ps1` 是不依赖 Gradle 的最小流水线：`javac` → `d8` → `aapt2 compile/link` → 打进 dex 与 `lib/<abi>/libmdrs.so` → `zipalign` → `apksigner`（用 `~/.android/debug.keystore`）。版本号写在 `AndroidManifest.xml` 里——**aapt2 的 `--version-code/--version-name` 不会覆盖清单里已有的值**，这点踩过。

> **`versionCode` 现在由版本号自动算出**：`major*10000 + minor*100 + patch`（1.8.7 → 10807）。Android 只认这个整数、不看 `versionName`，手工维护的计数器迟早和版本号脱节——1.8.6 手工是 46，1.8.7 首次自动构建误发成 14，安装时被判为降级。`build.ps1` 直接读 `crates/mdrs/src/version.rs`，在链接前改写清单；只有要发非清单版本时才用 `-VersionName / -VersionCode` 覆盖。minor 和 patch 需 ≤ 99 才能保持单调。

## 移动端（原生 View 版）

APK 不是 WebView 套壳：`MainActivity` 用原生 View 渲染，解析交给 JNI 里的 `mdcore`（`nativeParse`）。这一轮的体验修正：

- **触摸目标**：顶栏图标按钮从 36dp 提到 44dp（Material 下限 48dp），行内操作胶囊 40dp 高，点了不容易落空
- **排版**：正文 16.5sp、行距 1.35（原来 1.2 + 固定 4dp），段间距放宽；标题与正文都支持**长按选中复制**
- **状态栏图标**：亮色主题下原来用白字压白底（看不见），现在按主题切换 `LIGHT_STATUS_BAR` / `LIGHT_NAVIGATION_BAR`（API 23/26 分别判断）
- **键盘遮挡**：点开块编辑时把卡片滚到键盘上方；禁用全屏 extract 编辑器；清单补上 `windowSoftInputMode="adjustResize"`
- **数据安全**：新增 `onPause`，源码视图里没提交的文本会在切后台时落盘（之前会丢）
- **清单**：`allowBackup=false`、`supportsRtl=true`

尚未验证：本机 C 盘只剩 4.9 GB，模拟器要 7.3 GB 起不来，所以这轮**只做了结构化校验**（javac 通过、`aapt2 dump badging` 正常、签名有效），实际手感需要你在手机上过一遍。
## 手机版：同一套前端 + JNI 引擎（0.4.0-webview）

旧版是原生 View 逐块渲染：点一个块 → 它变成 `EditText` 显示该块的 Markdown 源码 → 点「完成」提交。写一段话要在「渲染态」和「源码态」之间来回跳，和桌面那种边写边渲染完全是两种东西。

**现在改成 WebView 复用桌面前端**，解析仍在 Rust：

```
WebView(assets/web/index.html)  ──fetch 覆盖──▶  window.mdrs.api(method, path, body)
                                                        │ @JavascriptInterface
                                                        ▼
                                  nativeApi() ──▶ server::route()  ──▶ 同一个 Engine/Session
```

- `android/assets/web/` 打包的是 desktop 的 `index.html` / `app.css` / `app.js` / KaTeX / highlight.js / 字体
- `app.js` 检测到 `window.mdrs` 就把 `fetch('/api/*')` 改走同步桥；桌面端没有 `window.mdrs`，行为不变
- `nativeOpen()` 在启动时打开 App 私有目录里的 `notes/欢迎笔记.md`，自动保存直接写回它
- 桥走 `server::route()`，不经过 HTTP，也不需要 CSRF 令牌（令牌只保护监听端口）

**手机布局**（≤768px）：侧栏变覆盖式抽屉（点遮罩关闭）、工具栏只留打开/保存/设置/主题、正文 16px、安全区内边距、`hover: none` 时语言胶囊常显、软键盘弹出时把光标行滚进视野。返回键先问前端 `window.__mdrsBack()`（关抽屉/设置/快速打开），没人处理才退出 App。

**兜底**：WebView 起不来或主文档加载失败，自动切回原来的原生 View UI（并 toast 提示），不会白屏。

验证：
- `cargo test`：**49 passed**（37 mdcore + 12 mdrs，含 `nativeApi` 走通 `/api/boot` 与 `/api/edit` 的传输测试）
- 桌面模拟 WebView（静态资源 + 同步 XHR 桥）跑通：渲染 47 行 / 2 个渲染块 / 1 张表格，输入后 `committed: true`、`dirty: true`
- APK：`aapt2 dump badging` 显示 `0.4.0-webview / 4 / arm64-v8a`，`llvm-nm` 确认 `nativeApi`、`nativeOpen`、`nativeParse` 三个符号都在 `.so` 里

### 行内标记何时显示（0.5.2）

之前只要某行是「当前行」，行里的**所有**标记都会露出来——于是单行文档里写 `> `1`` 永远只能看到反引号，看起来像是引用里的行内代码没渲染。

现在按下面的方式：

- **块前缀**（`>`、`-`、`1.`、`#`）在当前行始终可见——它们决定这一行是什么块
- **行内标记**（反引号、`**`、`~~`、`==`、`[`、`(`）只有**光标落在这两个标记之间**时才显示；光标在行的别处时，行内元素保持渲染后的样子

实现：Rust 给块前缀的 run 多加一个 `md-prefix` 类；前端 `refreshInlineMarkers()` 在 `selectionchange` 时按 run 的字符区间把标记两两配对（栈匹配，先尝试闭合再当作开启——反引号和星号是对称分隔符），命中的一对加 `.is-open`。CSS 只显示 `.md-prefix` 与 `.is-open`。

顺手修的一处：文档标题原来直接取第一行原文，标题栏会显示 `` `1` `` 这种标记；现在先用 `strip_markup` 再去标记。
### 反引号：全角 `｀` 与半角 `` ` ``

中文输入法在反引号键上会给出**全角 `｀`（U+FF40）**，而 Markdown 的行内代码只认**半角 `` ` ``（U+0060）**。表现为：打 `｀code｀` 什么都不变成代码块。

处理方式（0.5.1）：

- 输入时：`beforeinput` 里把 `｀` 直接换成 `` ` ``（`isComposing` 时不干预，不影响输入法组词）
- 粘贴时：`rowText()` 对含有**成对** `｀` 的行做替换；只有一个 `｀` 的正文保持原样（避免误改正文里的引号用法）

单个反引号本身不会是代码——成对出现才会。
### 手机的存储模型与 SAF

Android 有文件系统，但 App 不能像桌面那样用路径直接读写用户目录：

| 位置 | 能否直接用 `File` 读写 | 做法 |
|---|---|---|
| App 私有目录 `/data/data/<pkg>/files` | 可以，无需权限 | 默认笔记存这里 |
| `/sdcard/…`（用户可见目录） | **不行**，Android 11+ 分区存储会 `EACCES` | 走 SAF |
| 相册 / 文档等媒体库 | 只能通过 MediaStore | 不适合 `.md` |

SAF（存储访问框架）的做法：用 `ACTION_OPEN_DOCUMENT` / `ACTION_CREATE_DOCUMENT` 让用户自己选文件，系统把 `content://` URI 的读写授权交给 App，并可用 `takePersistableUriPermission` 记住。App 只拿 URI，不碰真实路径，也不需要 `MANAGE_EXTERNAL_STORAGE`。

0.4.1 起已接上：工具栏「打开」→ 系统文件选择器 → 读文本交给 `nativeOpenText()` 载入引擎；自动保存通过桥里的 `/api/save` 写回同一个 URI；没有目标文件时自动弹「另存为」。桥里的 `/api/fs/*` 返回提示，避免前端去要 Windows 路径。

### 文件夹级授权（0.5.0）

侧栏「文件 → 打开文件夹」在手机上走 `ACTION_OPEN_DOCUMENT_TREE`：用户选一次目录，`takePersistableUriPermission` 记住授权，URI 存进 `SharedPreferences`，重开 App 依然可用。之后整棵子树都能读：

- **列目录**：`DocumentsContract.buildChildDocumentsUriUsingTree` + `query`（`DISPLAY_NAME` / `MIME_TYPE` / `SIZE` / `LAST_MODIFIED`），只保留子目录与 `.md/.markdown/.mdown/.txt`，按名称排序
- **递归搜索**：快速打开用的 `findJson` 深度优先遍历，上限 400 项 / 200 个文件，防止一棵超大的目录树拖慢 UI
- **打开**：点文件 → 子文档 URI → `/api/open` → `ContentResolver` 读文本 → `nativeOpenText()` 载入引擎
- **保存**：写回同一个 URI；文档身份通过 `/api/boot` 里的 `state.path`（就是那个 `content://` 串）暴露给前端，文件树高亮与标题都靠它

整个 App 只声明了 `INTERNET` 一个权限——分区存储下 `MANAGE_EXTERNAL_STORAGE` 那种全盘权限完全不需要。

桌面端不受影响：同一套前端在 `window.mdrs` 不存在时仍走 `/api/fs/list` 的本地路径分支。
## 已知限制（审计得出）

- **一个进程只服务一个文档会话**：`/api/*` 共享同一个 `Engine`，所以开两个标签页会同时编辑同一份文档，后保存的覆盖先保存的；模式（源码/编辑）也是全局的。多标签页只支持“看”，不适合并行编辑。
- **表格是一次整体提交**：提交时整张表重新序列化，列宽会被重排（Markdown 不存列宽）。
- **行号映射**：表格块在 DOM 里是一个节点、在源码里是多行，前端维护了 DOM↔源码行号映射；若在别处绕过它直接改 DOM，会破坏活动行高亮。