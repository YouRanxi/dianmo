# 点墨（mdrs）

一个用 **Rust 编写的本地优先、全离线、内联所见即所得 Markdown 编辑器**，同时提供 **Windows / macOS / Linux 桌面原生窗口** 与 **Android 完整可编辑客户端**。

文档模型、块级增量解析、即时渲染指令、全文与全库搜索、撤销栈、版本历史与导出管线全部运行在 Rust（`mdcore` + `mdrs`）中，前端无 npm/打包依赖，零外链即可离线工作。

> 独立实现：代码、样式、图标与主题均为自研，笔记始终以普通 `.md` 文件保存在本地磁盘或 Android SAF 目录中。

---

## 核心特性

### 1. 内联所见即所得 & 大文档性能
- **行级即时渲染**：光标所在行展开块前缀（`#`、`>`、`-`、`1.`）及光标落入的行内标记，离开后自动呈现排版效果；随时通过 `</>` 或 `Ctrl+/` 切换整篇等宽源码模式。
- **百万字增量引擎**：块级增量重解析 + 视口窗口渲染，超长文档依然保持低延迟编辑；支持多标签并行编辑、专注模式（`F8`）与只读锁定（`F9`）。
- **可视化表格**：点击即进入单元格编辑（`Tab` / `Shift+Tab` / `Enter` 跳转、增删行列、左中右对齐），支持单元格内行内语法与 `^`（并上）/`<`（并左）合并单元格。
- **斜杠命令（`/`）与快捷排版**：快速插入标题、任务列表、表格、代码块、数学公式块、Mermaid 图表与 GitHub 风格提示框（`[!NOTE]` / `[!TIP]` / `[!IMPORTANT]` / `[!WARNING]` / `[!CAUTION]`）。

### 2. 数学公式、代码高亮与 Mermaid 图表（全离线）
- **数学公式**：完整支持行内 `$…$` 与块级 `$$…$$` 公式，内嵌 KaTeX 及全部 20 个 `.woff2` 数学字体，无需联网即可准确排版。
- **代码高亮**：围栏代码块内嵌 highlight.js，渲染态与编辑态均实时着色，右上角自带可编辑语言胶囊与一键复制按钮。
- **Mermaid 离线图表**：支持 ` ```mermaid ` 流程图、时序图、类图、状态图、ER 图、甘特图等全部图型；桌面端以 gzip 压缩内嵌、Android 端随 APK 压缩分发，按需懒加载且自动跟随当前亮暗主题与配色方案切换，同时支持 PDF 与 PNG 长图导出。

### 3. 四格式直接导出（桌面 + Android 双端可用）
| 格式 | 特点 |
|---|---|
| **自包含 HTML** | 单文件零外链，包含亮暗样式与离线 KaTeX 数学渲染 |
| **直接矢量 PDF** | 无需依赖系统打印对话框；支持自动目录（TOC）、页眉页脚、四向独立页边距、缩放比例与沙箱实时预览（桌面由无头浏览器直出，Android 由原生 `PdfDocument` 绘制） |
| **高清 PNG 长图** | 卡片式排版、2× 高清输出，支持亮暗配色、KaTeX 与 Mermaid 图表，适合微信与社交平台分享 |
| **Word 文档（`.docx`）** | 纯 Rust 零外部依赖生成标准 OOXML：标题层级、列表、提示框、代码块、表格与合并单元格、本地图片内嵌，并将常见 LaTeX 公式转换为 **Word 原生 OMML 数学对象** |

### 4. 双链、拼音搜索与外部协作
- **外部修改自动跟随 & 冲突保护**：当 Cursor / VS Code / 脚本等外部工具修改当前磁盘文件时，干净缓冲会无感重载并保持滚动位置与光标；若当前有未保存编辑，则弹出非侵入冲突提示条（重载前自动将当前内容存入版本快照，绝不覆盖丢失）。
- **双向链接闭环**：支持 `[[wikilink]]` 点击跳转/新建笔记，侧栏内置 **反链（Backlinks）面板**，实时统计并列出全库中通过 `[[双链]]` 或 Markdown 相对链接指向当前笔记的位置，点击直达对应行。
- **拼音模糊搜索**：`Ctrl+P` 快速打开与侧栏文件树筛选均支持**全拼与声母首字母**（如输入 `jqxx` 或 `jiqi` 匹配 `机器学习介绍.md`），零外置词库、桌面与手机双端即时生效。
- **文档与全库搜索**：支持当前文档查找替换与整个笔记库异步全文检索，覆盖区分大小写、全词、正则及 UTF-16 精确列定位。

### 5. 图片附件、版本历史与视觉定制
- **图片粘贴重命名与管理**：粘贴或拖拽图片时可弹窗重命名、预览链接格式（标准 Markdown / Obsidian `![[图片]]`）并按策略归档至附件目录；点击图片可预览大图、查看全库引用位置，并支持清理未引用图片至回收目录。
- **版本历史与回收站**：按文档身份隔离持久化快照（每篇最多保留 25 条，恢复前自动备份当前内容）；删除文件先进入应用回收站（可配置保留天数、随时恢复或清空）；支持置顶常用笔记。
- **丰富的外观体系**：**5 套界面风格** × **10 套护眼配色**（森苔护眼、油墨纸本、松烟玫瑰、拿铁摩卡、青金石、极光冷灰、素笺暖白、留白极简、晴海蔚蓝、曜紫星夜）× **5 组强调色**，亮暗模式跟随系统，支持离线等宽字体与 35+ 命令自定义快捷键（`keymap.json`）。

---

## 平台能力对比

同一套 Rust 核心与前端界面，桌面端与移动端各自深度适配原生能力：

| 能力 | 桌面端（Windows / macOS / Linux） | Android 客户端（`mdrs.apk`） |
|---|---|---|
| 外壳与引擎 | `tao` + `wry` 原生窗口（WebView2 / WKWebView / WebKitGTK，兼容 Wayland & X11）+ 本地回环引擎 | `WebView` + JNI 直连 `libmdrs.so`（无本地端口暴露） |
| 文件管理 | 原生系统文件/文件夹框、文件树拖拽、多标签页、外部修改自动跟随、macOS Finder 打开 `.md` | SAF 目录树持久化授权、单文件打开/另存为、支持从其他 App 打开或分享 `.md`（`ACTION_VIEW` / `ACTION_SEND`） |
| 输入体验 | 全量快捷键 + 可改键、`Ctrl/Cmd + 滚轮` 缩放、斜杠菜单、macOS 原生编辑菜单 | 键盘上方快捷工具条（H1–H5 / 粗斜体 / 代码 / 引用 / 列表 / 链接 / 撤销重做）、系统返回手势适配 |
| 导出格式 | HTML / 直接 PDF / PNG 长图 / Word (`.docx`) | HTML / 直接 PDF / PNG 长图 / Word (`.docx`) |
| 发行包 | Windows 单文件 `.exe`（约 5.4 MB）；macOS Universal（arm64+x86_64）`.dmg` / `.tar.gz`；Linux `.deb` / `.tar.gz` | 通用包约 **8.9 MB**（四架构合一）；精简包 `dianmo-android-slim-arm64-<版本>.apk` 约 **3.6 MB**（仅 `arm64-v8a`），两者同签名可互换 |
| 更新机制 | 设置 → 关于检查 GitHub Release（按当前平台自动匹配对应包） | 启动低频自动检查 + 按设备 ABI 智能选包 + 通知栏下载与 SHA-256 校验 |

---

## 仓库结构

```text
mdrs/
  Cargo.toml                    Rust workspace（fat LTO + opt-level="z" + strip）
  crates/mdcore/                纯 Rust 文档引擎库
    src/document.rs             文档存储与行索引（CRLF 感知）
    src/block.rs                行级块分类（标题/列表/任务/围栏/数学/表格/引用/脚注/TOC）
    src/incremental.rs          块级增量重解析
    src/inline.rs               行内语法扫描（粗斜体/删除线/高亮/代码/数学/双链/图片）
    src/render.rs               即时渲染视图载荷与源码视图
    src/table.rs                表格解析、归一化、合并单元格与序列化
    src/outline.rs              大纲提取与锚点
    src/stats.rs                CJK 友好词数/字符数/阅读耗时统计
    src/search.rs               全文查找 / 全词 / 正则 / 替换（UTF-16 列号）
    src/export.rs               自包含 HTML、直接 PDF HTML 与 PNG 长图 HTML 导出
    src/docx.rs                 纯 Rust OOXML (.docx) 打包器 + LaTeX 转 OMML 数学转换器
    src/history.rs              撤销 / 重做栈
  crates/mdrs/                  桌面端可执行文件 & Android JNI 动态库（rlib + cdylib）
    src/main.rs                 CLI：`serve` / `render` / `stats` / `check-update` / 默认启动桌面窗口
    src/desktop/mod.rs          Windows 原生窗口、标题栏深浅色同步、拖拽导入与主线程对话框
    src/server.rs               无框架本地 HTTP + JSON API、文件监听、图片与 PDF/PNG/DOCX 导出管线
    src/files.rs                目录树、递归查找、全库搜索、反链扫描、图片引用追踪与附件清理
    src/history.rs              持久化版本快照存储
    src/keymap.rs / prefs.rs / pins.rs / recent.rs / draft.rs / update.rs / version.rs
  frontend/                     内嵌前端（零 npm / 零构建步骤）
    index.html / app.css / app.js
    vendor/                     离线 KaTeX、20 个 woff2 字体、highlight.js、mermaid.min.js.gz
  android/                      无 Gradle 最小原生 Android 构建流水线
    src/rs/mdrs/app/MainActivity.java
    assets/web/                 同步打包的前端与离线渲染资源
    build.ps1                   cargo (aarch64) → javac → d8 → aapt2 → zipalign → apksigner
```

---

## 构建与运行

### 桌面端 & 测试

```powershell
# 运行全量单元测试与集成测试
cargo test --workspace

# 构建发布版桌面程序（target/release/mdrs.exe）
cargo build --release

# 启动桌面原生窗口（默认恢复上次阅读的笔记或打开欢迎文档）
.\target\release\mdrs.exe

# 命令行子命令
.\target\release\mdrs.exe serve note.md --port 7801   # 以浏览器模式运行
.\target\release\mdrs.exe render note.md -o note.html # 导出自包含 HTML
.\target\release\mdrs.exe stats note.md               # 输出字数与阅读时间统计
```

> **Windows 运行时依赖**：桌面端是原生窗口（WebView2）。发布页的 exe 由 GitHub Actions 在 `windows-latest`（MSVC 工具链）上构建，`WebView2LoaderStatic` 静态链接，**单个 exe 即可运行**，旁边不需要任何 DLL。本地若用 GNU 工具链（`x86_64-pc-windows-gnu`）构建，产物是动态链接的，必须从 `webview2-com-sys` 的 `x64` 目录取一份 `WebView2Loader.dll` 放到 exe 旁边，否则启动会报 `0xC0000135`。系统需要 WebView2 Runtime（Win11 及打过补丁的 Win10 自带）。
>
> **macOS 安装说明**：发布页提供 **Universal（Apple Silicon + Intel 通用）** `.dmg`（内含 `点墨.app`）与 `.tar.gz`。当前使用 ad-hoc 签名，首次打开若系统提示“无法验证开发者”，拖入 `/Applications` 后在终端执行一次 `xattr -cr /Applications/点墨.app` 即可正常双击启动。
>
> **Linux 安装说明**：Ubuntu / Debian 可直接安装 `dianmo-linux-amd64-<版本>.deb`（`sudo apt install ./dianmo-linux-amd64-<版本>.deb`）；其他发行版可解压 `dianmo-linux-x86_64-<版本>.tar.gz` 后运行 `./install.sh` 注册到 `~/.local/bin` 与桌面应用菜单。系统需安装 `libgtk-3` 与 `libwebkit2gtk-4.1`。
### Android APK（无需 Gradle）

需要 JDK 17、Android SDK（`build-tools` + `android-34`）、NDK，以及四个 Rust 目标：

```powershell
rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android i686-linux-android
```

```powershell
# 默认：为 arm64-v8a / armeabi-v7a / x86_64 / x86 各编一份 libmdrs.so，再打 Java + 资源并签名输出到 dist/mdrs.apk
powershell -File android\build.ps1

# 只打包指定 ABI（例如只给手机出包）
powershell -File android\build.ps1 -Abis arm64-v8a,armeabi-v7a

# 发布用精简包：只带 arm64-v8a（约 3.6 MB，与通用包同版本同签名，可互相覆盖安装）
powershell -File android\build.ps1 -NoRust -Abis arm64-v8a -OutFile dist\dianmo-android-slim-arm64-<版本>.apk

# 仅重打前端/Java（复用 target/ 下已编好的 libmdrs.so）
powershell -File android\build.ps1 -NoRust
```

版本号单一来源为 [`crates/mdrs/src/version.rs`](crates/mdrs/src/version.rs)，`build.ps1` 会自动计算 `versionCode = major*10000 + minor*100 + patch` 并写入清单。

---

## 常用快捷键

所有快捷键均可在 **设置 → 快捷键** 中自定义并持久化至本地 `keymap.json`：

| 类别 | 快捷键 | 说明 |
|---|---|---|
| 文件 | `Ctrl+S` / `Ctrl+Shift+S` / `Ctrl+O` / `Ctrl+E` | 保存 / 另存为 / 打开 / 导出 HTML |
| 导航 | `Ctrl+P` | 快速打开（支持文件名、路径与拼音首字母/全拼） |
| 编辑 | `Ctrl+Z` / `Ctrl+Shift+Z` (`Ctrl+Y`) | 撤销 / 重做 |
| 搜索 | `Ctrl+F` / `Ctrl+H` / `F3` / `Shift+F3` | 查找 / 替换 / 下一个 / 上一个 |
| 视图 | `Ctrl+/` / `Ctrl+Shift+L` / `F8` / `F9` / `Ctrl+,` | 源码模式 / 折叠侧栏 / 专注模式 / 只读锁定 / 设置 |
| 行内 | `Ctrl+B` / `Ctrl+I` / `Ctrl+Shift+X` / `Ctrl+Shift+H` | 粗体 / 斜体 / 删除线 / 高亮 |
| 行内 | ``Ctrl+Shift+` `` / `Ctrl+Shift+M` / `Ctrl+K` | 行内代码 / 行内公式 / 链接 |
| 块级 | `Ctrl+1`…`Ctrl+6` / `Ctrl+0` | 1–6 级标题 / 普通段落 |
| 块级 | `Ctrl+Shift+Q` / `Ctrl+Shift+K` / `Ctrl+Shift+U` / `O` / `T` | 引用 / 代码块 / 无序、有序、任务列表 |
| 表格 | 点击表格 · `Tab` · `Enter` · `Esc` | 进入编辑 · 跳格 · 下移一行 · 提交退出 |

---

## 明确边界（当前不做或单独立项）

- **纯本地优先**：当前不包含云同步或 WebDAV 双向同步（冲突合并与移动端后台同步作为独立议题规划）。
- **单语中文界面**：界面与文档目前专注中文写作体验，暂未拆分多语言包。
- **YAML Front Matter**：支持解析与隐藏/展示源码，暂未提供独立可视化属性表单。
- **表格扩展语法**：合并单元格（`^`/`<`）为点墨扩展语法，已在可视化编辑与 DOCX 导出中原生支持；列宽由内容自适应，Markdown 源文本不保存列宽。
- **导出说明**：桌面端直出 PDF 与 PNG 长图依赖本机已安装的 Edge 或 Chrome（Windows 默认自带 Edge）；HTML 与 DOCX 导出不依赖任何外部浏览器或运行时。