# 更新日志

## 未发布 — 主题预设改用中性命名

- **主题预设改名**：四个旧 id 换成中性命名 `paper / neutral / ocean / contrast`；`html[data-theme-style="…"]` 选择器、工具栏下拉与设置面板文案同步更新，配色与亮暗值不变
- **旧值自动迁移**：读取 `mdrs.style` 时先过 `STYLE_ALIASES` 别名表（旧 id → 新 id）再校验，不在预设表内的值回落到 `paper`，所以老用户不会出现"选了但没样式"；迁移结果在下次应用时写回 localStorage
- **清理外部引用**：README / ARCHITECTURE / 注释里的产品对比与来源表述删除，只保留功能与取舍描述

## 1.8.50 — 手机设置页排版、长图导出被裁、\(…\) 数学定界符

- **手机端设置页 5 处排版**：①「命名模板」输入框上下一大块空白——`.clean-ctrl-grow` 的 `flex: 1 1 240px` 在竖排下把 240px 的 basis 当成高度，改为 `flex: 0 0 auto; width: 100%`（附件清理页同样受益）；②「粘贴时弹窗重命名」开关行加 `.clean-row-switch`，手机端保持文案在左、开关在右；③「保存位置」下拉框 `width: 100%; min-height: 38px` 与输入框对齐；④「插入格式」分段按钮 `flex: 1 1 0; text-align: center` 等宽铺满；⑤ 命名模板输入框等宽 `12px`、高 `38px`，默认模板不再被截断
- **PNG 长图右侧/底部被裁掉约 1/3**：Android `renderDirectPng` 之前把 `density` 截断为 `min(2, density)`，而真机是 3.0，`exportView` 按真实密度排版导致宽高比实际内容小 1/3；同时 `to_png_html` 把 `width` 与 `padding: 24px` 同时写在 `html, body` 上造成双重内边距向右溢出。现在改用真实密度精确算 `viewW`/`rawH`，超长文档按同比例缩放宽高与画布（不截断）；移动端长图 CSS 宽度 `540px`（3× 屏出 1620px 宽），`html` 清零内边距、`body` 单层留白
- **LaTeX `\(...\)` 与 `\[...\]` 定界符**：`protect_math` 补上行内 `\(...\)` 与块级 `\[...\]`（DeepSeek / ChatGPT 常用写法），HTML / PDF / PNG / DOCX 四种导出同时生效，并新增单元测试

- **Android 全架构**：APK 同时打包 `arm64-v8a` / `armeabi-v7a` / `x86_64` / `x86` 四份 `libmdrs.so`（系统按设备自动选一份，包体 3.57 → 8.85 MB）；`android/build.ps1` 按 ABI 表逐个交叉编译，新增 `-Abis arm64-v8a,x86_64` 裁剪，`-NoRust` 复用已编好的库

- **Windows 单文件 exe（GitHub Actions）**：1.8.46 起桌面端是 `tao` + `wry` 原生窗口；GNU 工具链下 `webview2-com-sys` 动态链接 `WebView2Loader.dll`，裸 exe 启动报 `0xC0000135`。新增 `.github/workflows/release.yml`：tag push 或手动触发 → 校验 tag 与 `version.rs` 一致 → `node --check` + `cargo test` → `windows-latest`（MSVC）`cargo build --release`（静态链接 `WebView2LoaderStatic`）→ 空目录冒烟（`stats README.md` 退出码 0，PE 中不得出现 `WebView2Loader.dll`）→ 上传并 `gh release upload --clobber`；Linux / macOS 任务由仓库变量 `ENABLE_UNIX_BUILDS=true` 开启（产出 `dianmo-linux-x86_64-<ver>.tar.gz` / `dianmo-macos-arm64-<ver>.tar.gz`）。本地 GNU 构建仍可配 zip（exe + DLL）兜底
- **更新检查按平台 / ABI 选包**（`update.rs`）：Windows 上 zip 与 exe 同时存在时优先 zip（保证能跑），只有 exe 时用 exe；macOS / Linux 匹配 `-macos-` / `-linux-` 的 `.tar.gz`；`.apk` 永远挑通用包、跳过名字含 `arm64`/`aarch64` 的精简包
- **Android 双包**：`dianmo-android-<ver>.apk`（四架构通用，约 8.9 MB）与 `dianmo-android-slim-arm64-<ver>.apk`（仅 arm64-v8a，约 3.6 MB），同 versionCode / 同签名可互换；精简名在字典序上排在通用名之后，老版本客户端取第一个 `.apk` 仍拿到通用包。`build.ps1` 新增 `-OutFile`；修复 PowerShell 变量不区分大小写导致 `-Abis` 被默认值覆盖的问题（`$abis` 与参数 `$Abis` 同名）
- **Android 客户端按设备选包**（`MainActivity.fetchUpdateJson`）：设备 `SUPPORTED_ABIS` 含 `arm64-v8a` 且发布里有精简包 → 取精简包（少下约 60%）；其余设备取通用包；两者都带 GitHub 报告的 `digest` 作 SHA-256 校验
- 测试 145 → **154 项**（update 选包 5 项：zip 优先、仅 exe、仅可信域名、跳过 slim、mac/linux tarball；无头导出沙箱失败识别 1 项；CNB 镜像置顶与 URL 规范化 1 项；CNB 清单有效性校验 1 项）
- **桌面端跨平台（macOS / Linux）**：Linux 用 `WindowExtUnix::default_vbox()` + `WebViewBuilderExtUnix::build_gtk` 挂载（Wayland 与 X11 都可用、随窗口缩放）；`WebViewBuilder::with_clipboard(true)` 修复 Linux 剪贴板；macOS 引入 `muda` 主菜单（点墨 / 编辑 / 窗口，`Cmd+C/V/X/A` 生效，不占用 `Cmd+Z` 让撤销继续走 Rust 撤销栈）并接入 `Event::Opened` / `Event::Reopen`（Finder 双击 `.md`、Dock 唤醒）；打包脚本 `scripts/package-macos.sh`（`点墨.app` + `AppIcon.icns` + ad-hoc 签名 → Universal `dianmo-macos-universal-<ver>.dmg` / `.tar.gz`）与 `scripts/package-linux.sh`（`dianmo-linux-amd64-<ver>.deb` + `dianmo-linux-x86_64-<ver>.tar.gz`）
- **CI**：`ci.yml` 在三平台（windows / ubuntu / macos）跑 `cargo test --workspace`；`release.yml` 默认构建全部三端：Windows MSVC 单文件 exe（空目录零 DLL 冒烟）、Linux `.deb` + `.tar.gz`、macOS 用 `lipo` 合并 arm64 + x86_64 的 Universal 包
- 更新器：macOS 优先 `.dmg` 再回退 `.tar.gz`，Linux 取 `-linux-` 的 `.tar.gz`
- **Linux 无头导出**：Chromium 在容器 / CI runner 上因 SUID sandbox 未配置而启动失败（`setuid_sandbox_host.cc`），PDF / PNG 导出在识别到该类错误时自动以 `--no-sandbox` 重试一次（可用 `MDRS_CHROME_NO_SANDBOX=1` 直接启用）；其它错误不会绕过沙箱
- 测试隔离：会创建 `Session` 并写 `recent.json` 的 19 个服务器测试改为持有 `ENV_LOCK`，修掉 macOS CI 上 `startup_engine_restores_last_opened_note_or_falls_back_to_welcome` 被并发写 `recent.json` 污染的偶发失败
- **更新下载提速（客户端，无需配置）**：
  - Android 线路探测从 `Range: bytes=0-0` 的 1 字节首包时延改为实际读取 64 KB 测吞吐（`probeBps`），按「实测吞吐 + Range 支持加权」排序，避免「首包快、随后被限到 20–30 KB/s」的公共代理排在前面
  - 慢速熔断换线由「10 秒后均速 < 30 KB/s」收紧为「6 秒后均速 < 100 KB/s」或「4.5 秒后平滑速度 < 32 KB/s 且未过半」即切下一条线路（分段下载与单流下载同步修改；还有备用线路时才触发）
  - Android 更新检查从串行轮询 4 个源改为并行竞速：CNB 最新清单（如已配置）、GitHub API、各公共代理同时请求，最先返回有效 JSON 的胜出（等待上限 ≈ 7 秒），错误信息保留在日志
  - 桌面端更新卡片：有镜像时提供「国内高速下载」（主按钮，走 `exeMirrors[0]`）与「GitHub 直连」两个入口
- **可选 CNB.cool 国内 CDN 镜像（默认关闭，零副作用）**：`version.rs` 与 `UpdateDownloadService.java` 新增 `CNB_REPO` 常量（留空即不启用）；配置后更新检查优先拉取 `https://cnb.cool/<CNB_REPO>/-/releases/download/latest/latest.json`，并将 CNB 的资产链接置为 `apkMirrors` / `exeMirrors` 第一位，同时规范化回 GitHub 原始 URL、纳入可信域名/重定向白名单（`cnb.cool` / `cnb.build` / `myqcloud.com` / `cdn-go.cn`），SHA-256 校验与 GitHub/公共代理回退保持不变；CNB 返回的内容若缺少非空 `tag_name`（如 CDN 错误页、半截清单）则视为不可用，自动回退 GitHub 与公共代理
- **发行流水线同步 CNB**：新增 `scripts/sync-cnb-release.sh`（按 CNB OpenAPI 创建/复用 Release、申请上传地址、PUT 上传并校验，再生成含 `digest` 的 `latest.json` 上传到 `latest` 滚动 Release）；`release.yml` 的 `publish` 末尾在配置了 `vars.CNB_REPO` + `secrets.CNB_TOKEN` 时自动执行，未配置则打印说明并跳过

## 1.8.49 — 修复 Android 11+ 启动闪退（`getInsetsController` 在 `setContentView` 之前被调用）

- 根因：1.8.47 为了让系统栏颜色跟随页面主题，在 `onCreate` 里、`setContentView()` **之前**调用 `applyThemeColors() → applySystemBars()`；其中 Android 11+ 分支直接调 `getWindow().getInsetsController()`，此时 `DecorView` 尚未安装，`PhoneWindow.getInsetsController()` 抛未捕获的 `NullPointerException`，一点图标就闪退。1.8.46 同位置先调 `getDecorView()` 再走 `setSystemUiVisibility`，所以没事
- 修复：`setContentView()` 之前只做 `updateNativePalette(...)` 与 `setBackgroundDrawable(...)`（加 try/catch）；等 UI 构建完成后再调用 `applySystemBars(...)`
- `applySystemBars()` 加固：先取 `decor`，通过 `decor.getWindowInsetsController()` 设置明暗图标；控制器尚未绑定（null）时 `decor.post(...)` 延迟重试并同步走 `SYSTEM_UI_FLAG_LIGHT_*` 兼容路径；整段包 try/catch
- 1.8.48 回退的清单主题与 IME insets 监听保持回退状态
## 1.8.48 — 回退 1.8.47 中改动 Android 启动路径的部分（修启动闪退）

- 1.8.47 在 Android 端改了三处启动路径：清单主题换成自定义 `@style/MdrsTheme`、`onCreate` 里从 SharedPreferences 恢复主题并写回、`setContentView` 后挂 `attachImeInsetListener`；同时构建脚本把 `d8` 的输入从 .class 列表改成了临时 jar
- 现全部回退到 1.8.46 的形态：主题用 `@android:style/Theme.DeviceDefault.NoActionBar`、启动时不读主题偏好、不挂 IME inset 监听、`d8` 直接用 .class 列表
- 六项新功能（外部修改跟随、反链、拼音搜索、Mermaid、PNG 长图、Word 导出）与 README 重写保持不变
## 1.8.47 — 补齐六项短板：外部修改跟随、反链、拼音搜索、Mermaid、PNG 长图、Word 导出

- **外部修改自动跟随**：服务端记录每个标签页的磁盘指纹（`POST /api/fs/watch`、`/api/fs/reload`）；前端在窗口聚焦、切回前台与轻量轮询时检测外部改动——缓冲干净则无感重载并保持滚动与光标，有未保存改动则弹出顶部冲突条「重新加载（保留快照）/ 保留当前编辑」，重载前自动留一份历史快照；外部删除也会提示
- **反向链接面板**：`find_backlinks` 扫描全库指向当前笔记的 `[[wikilink]]` 与相对 Markdown 链接（排除自身与图片嵌入），`POST /api/fs/backlinks`；侧栏新增「反链」标签页与计数角标，点条目直接打开并跳到引用行
- **拼音模糊搜索**：基于浏览器内置 ICU `zh-Hans-CN-u-co-pinyin` 排序规则实现零词库的全拼与声母检索（`jqxx` / `jiqi` 可匹配「机器学习介绍.md」），在 `Ctrl+P` 快速打开与侧栏文件筛选中即时生效
- **Mermaid 离线渲染**：内嵌 Mermaid 10.9.3（桌面以 gzip 形式经 `/vendor/mermaid.min.js` 下发，Android 走 APK 资源），按需懒加载、按主题缓存 SVG、切换亮暗自动重绘；新增 `/mermaid` 斜杠命令与 `mermaid` 代码语言；语法错误优雅降级显示源码；PDF 预览、PDF 直出与 PNG 长图导出会等待图表渲染完成再捕获
- **PNG 长图导出**：`to_png_html` 卡片排版、跟随当前亮暗主题、自动测高；桌面 `POST /api/export/png` 用无头 Edge/Chrome 以 2× DPR 全高截图；Android 端离屏 WebView 渲染（位图限幅防 OOM）后走系统保存
- **Word（.docx）导出**：新增纯 Rust 零依赖 `mdcore::docx`（内置 CRC-32 与 ZIP）生成 OOXML，支持 H1–H6、粗斜体/删除线/高亮/行内代码/超链接、多级列表、任务列表、Callout、代码块、表格（含合并单元格 `gridSpan`/`vMerge`）与本地图片；内置 LaTeX → Word 原生 OMML 转换（分数、根式、上下标、求和/积分、自适应括号、矩阵/分段函数、向量/帽/上划线、黑板粗体、希腊字母与常用符号），未知宏降级为文本
- 顶栏新增「长图」「Word」按钮；设置 →「常规与导出」补齐 HTML / PDF / PNG 长图 / Word 四格式；README 全面重写，清掉已过时的「未实现」描述
- 测试 140 → **145 项**（mdcore 74 + mdrs 71）
## 1.8.46 — 桌面端原生窗口

- **桌面端改为原生窗口**（`tao` + `wry` 内嵌 WebView）：双击或拖动 `.md` 文件直接在本机窗口里打开编辑器，不再起浏览器；标题跟随文档、主题色同步窗口边框/标题栏（Windows DWM 暗色标题栏与配色），任务栏与窗口使用点墨品牌图标（`crates/mdrs/build.rs` 生成）
- **原生文件对话框**（`rfd`）：`/api/dialog/open-file`、`/api/dialog/open-folder`、`/api/dialog/save-file`，桌面端不再依赖浏览器下载目录与 prompt 输入完整路径
- **图片处理**：`/api/assets/refs`（列出文档引用到的资源）、`/api/assets/locate`（在文档同级 / 附件目录 / 库内定位裸文件名）、`/api/image/save-dir`（把粘贴的图片存到文档旁并写回引用）
- 拖放文件/文件夹到窗口即可打开（`DropPaths`），`serve` 子命令仍可用于浏览器模式
- 引擎与服务端同步加固（`mdcore` 55 项、`mdrs` 68 项，共 **140 项测试全绿**）
## 1.8.45 — 手机端删除进回收站、列表立即刷新

- **删除进回收站**：SAF 没有回收站，原来 `deleteDocument` 是硬删除、不可恢复。现在删除文件先把内容拷进 `<filesDir>/dianmo/trash/<时间戳>-<文件名>`（与桌面端 `trash_root()` 同目录同命名，所以回收站面板直接能列出），并在 `<filesDir>/dianmo/trashmeta/` 记录原始 SAF 父目录；确认删除失败时把副本撤回，不会留下孤儿
- **恢复走原生**：桥接拦截 `/api/trash/restore`，从 sidecar 取原父目录 → `createDocument` 写回；原目录授权失效会明确提示。`/api/trash/empty` 同时清掉 sidecar。内部笔记（非 `content://`）仍交给引擎，用引擎自己的回收站
- **列表不刷新**：同一个文件夹的 SAF URI 有多种写法（tree 作用域 / 直接 document / 转义差异），前端按字符串做缓存键，刷新时写入的键与树读取的键不一致 → 删掉的行留着。现在 `loadDir` 同时按请求键与服务端返回的**规范化路径**（`listDirJson` 新增返回 `docId` 构造的 canonical URI）缓存，`refreshFolder` 按 `docId` 清掉该目录的所有写法
- 删除确认文案改为「会移到应用回收站，可手动找回」，不再说永久删除
## 1.8.44 — 内部笔记不再弹「选择保存位置」

- 根因：桥接的 `/api/save` 只判断 `currentDocUri == null` 就打开 SAF 保存对话框。内部笔记（`files/notes/…`）从来不走 SAF，`currentDocUri` 永远为空，于是每次保存都被要求选位置
- 修法：新增 `privateWritableFile(path)`——当引擎路径是绝对路径且位于应用私有目录内时，直接用 `writeFileText` 写入并 `mark-saved`；只有「未命名」或应用目录之外的文件才打开 SAF 选择器
- `mark-saved` 与回填的 `state.path` 也按实际写入目标（URI 或私有文件路径）设置
## 1.8.43 — 默认外观改为「墨刻 · 纸张 · 朱红」

- 根节点直接写 `data-ui-style="inkline" data-theme-style="paper" data-accent="crimson"`，冷启动零闪烁
- `uiStyle` / `accentMode` 默认值、`normalizeUiStyle` / `normalizeAccent` 回退值、启动读取与「恢复默认外观与字体」统一为 inkline + paper + crimson
- 修正「自动」强调色的持久化：改为显式写入 `"default"`（原来删键），用户主动选自动后重启仍记得，不会回退到朱红
## 1.8.42 — 修复手机端缩放无效、柔塑可读性

- **缩放无效**：`applyEffectiveFontSize()` 原来在移动端/窄屏下直接忽略 `currentZoom`（写死 16），且 `--read-scale` 只受设置里的字号控制 → 手机上点右下角 `- 100% +` 只改按钮文字。现在统一按 `readScale * (currentZoom / 17)` 合并计算，10% 步进（70%~160%）等比作用于正文、标题与表格；`mdrs.zoom` 恢复改 `parseFloat` 避免小步进被截断
- **柔塑（soft）**：画布底色与卡片表面分离（`--soft-canvas` / `--soft-card` + 高光描边 `--soft-rim`），加宽 `.set-scroll` 内边距与卡片间距，边缘阴影不再贴边截断；修复设置行左侧说明被右侧长值挤成断行（左 `min-width:0;flex:1`，右 `max-width:58%` 省略）；列表分割线改柔和半透明 `--soft-div`；开关开启态强调色填充 + 居中白色滑块，关闭态加深内凹对比
- **Toast 可读性**：`soft` / `editorial` / `blueprint` 三套风格下 `.toast` 补 `color: var(--fg)` 与浮层阴影，修掉白字白底几乎看不见的问题
## 1.8.41 — 修长按拖拽被打断、只读模式更明确

- **拖拽失效根因**：长按 460ms 激活后，系统约 500ms 触发 `contextmenu` 与 `pointercancel`，而原代码在 `contextmenu` 里直接 `stop()`，且激活瞬间没给列表加 `touch-action: none` → 刚激活就被打断。现在 `begin()` 立即加 `is-tree-dragging` 并锁定 `touch-action`，激活期间的 `contextmenu`/抖动只阻止默认菜单、不再中断拖拽，移除 `pointercancel` 的误中断
- **只读模式**：底栏图标由「划掉的眼睛」改为**挂锁**（原图标易与专注模式混淆），切换时给明确提示；设置 →「编辑」新增只读开关；只读态点版本历史「恢复」不再直接拦截，而是提供「退出只读并恢复」
- **墨刻风格**：剩余浅灰边框与分隔线统一改为 `var(--ink)`——`.quick-card`/`.data-empty`/`.clean-result`/`.changelog-entry`/`.info-section`/`.ctx-menu` 纳入 2px 墨线 + 4px 硬影（并修正原先错写的 `#ctx` 选择器）；`.set-card`/`.data-list`/`.kmap-list` 行间分隔线改 1px 墨线；徽标、状态组、`.style-preview`、`.pdf-path-input` 等小控件补齐墨框
## 1.8.40 — 安全与稳定性审计修复

- **导出/HTML**：`is_safe_url` 白名单（拒 `javascript:`、`vbscript:`、`data:text/html`、`data:image/svg+xml`、`//` 协议相对）；`escape_css_string` 转义 `<`/`>`/`/` 防 `</style>` 逃逸；移除 `ENABLE_HEADING_ATTRIBUTES`
- **解析器崩溃**：`find_run` / `scan_bracket` 反斜杠跳转在行尾或多字节 UTF-8 前会越界 panic，改用 `utf8_lead_len`/`advance`；表格 `escape`/`set_cell` 清洗换行；`patch_in_place` 防负值回绕
- **文件与历史**：`restore` 校验源路径必须落在回收站内、`valid_name` 禁冒号；同秒回收名冲突处理；`canonical_doc` 去 Windows `\\?\` 前缀
- **服务端**：修复 `close_tab` 越界与 `rewrite_engine_path` UTF-8 切片 panic；`/api/fs/move` 补 `pins::repath`；PDF 校验失败清理无效输出；Release 下载地址前缀校验
- **前端**：`api()` 不再把 4xx/5xx 当断连；新增 `docEpoch` 竞态隔离（openPath/openFile/refreshView/自动保存/恢复）；修复 `toggleSource` 光标偏移、undo/redo 竞态、虚拟滚动 spacer 偏移；只读态拦截 `beforeinput`/`input`/语言选择器
- **Android**：`usesCleartextTraffic=false`；更新监听移出自动检查条件（手动更新不再失效）；`docWriteLock` 串行写盘且校验写入结果；仅接受 `content://` Intent，收紧 URL 协议白名单；`searchTextCache` 改 16MB LRU；安装前校验 APK 包名与签名证书；`evaluateJavascript` 参数统一 `JSONObject.quote`；`UpdateDownloadService` 收紧下载域、按任务取消、状态加锁
- **回收站保留**改为自定义选择弹窗（四项带图标与说明），五套界面风格明暗双态适配；`.dialog` 加背景模糊与弹出动画（尊重 `prefers-reduced-motion`）
- **文档/隐私**：更新内容、使用文档、隐私策略（数据目录、可选只读网络请求清单）；`#pdf-preview-frame` sandbox 收紧为 `allow-scripts`
- 测试 110 → **116 项**（新增 URL 白名单/反斜杠 UTF-8/表格换行/回收站路径/关闭标签越界/repath Unicode/Release 地址校验等）
## 1.8.39 — 全库搜索不再卡、文件面板与按钮回弹

- **全库搜索性能**（Android）：`searchAllAsync` 移到后台单线程 + 请求序号取消（输入新词即中止旧任务）；SAF 目录列表缓存 12 秒、正文按 `modified+size` 缓存（上限 400 条 / 单文件 2MB，写/新建/重命名/删除/移动时失效）；普通关键词改用零正则子串预扫，未命中文件不再分行
- **前端**：全库输入防抖 240ms、当前文档 90ms，`compositionstart/end` 保护中文拼音输入；`searchReqSeq` 屏蔽乱序结果；结果列表用 `DocumentFragment` 批量挂载
- **拖拽胶囊残留**：长按门槛 460ms、容差 8px，且**只有长按后实际移动 >10px 才生成胶囊**；`begin()` 先清理旧状态，并监听滚动/多指/contextmenu/touchend/cancel，切换标签或收起侧栏时强制 `stopTreeDrag()`
- **文件工具栏吸顶**：`#panel-files` 改纵向 Flex，筛选/排序/新建/打开文件夹固定顶部，目录树独立滚动
- **按钮"按下去弹不起来"**：移除 `:focus` 下对 `box-shadow` 的清空覆盖（保留 `outline:none`），hover 规则收进 `@media (hover: hover)`，触摸后立即回弹
- **墨刻细节**：侧栏标签加 2px 墨线底分割；`.files-tools` 与筛选框统一墨线；按钮间距 8px / 快捷栏 6px 避免硬影粘连；手机全屏设置去掉最外圈多余边框，`drag-ghost` 加墨刻方框硬影
## 1.8.38 — 公式与图片修复、五套界面风格、禁止双指缩放

- **行内公式**：`$…$` 在列表/引用/段落内也能识别（新增 `SpanKind::MathDisplay`），编辑器与 PDF/HTML 导出都以 KaTeX 展示模式居中渲染
- **反斜杠转义**：按 CommonMark 收紧为「仅当后接 ASCII 标点才转义并只隐藏反斜杠」，修掉 `\min→in`、`\theta→heta`、`\frac→rac`、`\sum→um` 这类被吃掉首字母的问题
- **本地图片**：Android 端 `/api/asset` 由原生 `serveLocalAsset` 读取（按当前笔记同级 → `assets`/`attachments`/`images` → 库根 → 有界广度查找，带 nosniff 与 SVG CSP、路径缓存）；桌面端同样支持裸文件名在附件目录内查找
- **`![[…]]` 嵌入**：新增 `SpanKind::WikiImage`，识别 `![[图片.png]]` 与 `![[图片.png|360]]`，编辑器与导出均按图片卡片渲染
- **禁止双指缩放**：viewport 锁 `maximum-scale=1,user-scalable=no`，`html,body` 加 `touch-action: pan-x pan-y`，拦截多指 `touchmove` 与 `gesturestart`；Android WebView 关掉 display zoom controls
- **界面风格扩到五套**：经典 / 墨刻 / **刊印**（书卷双线、零阴影）/ **柔塑**（同色双侧柔光、微浮雕）/ **蓝图**（点阵底、等宽工程标号），替换原「霜璃」；每套均可与 4 套配色 × 浅深 × 5 强调色自由组合
- 测试 107 → **110 项**（新增行内公式保留反斜杠、反斜杠转义、`![[…]]` 拆分、裸文件名查找）
## 1.8.37 — 新增「霜璃」风格、墨刻强化

- 新增第三套界面风格 **霜璃（glass）**：主题色多点光晕底 + 半透明毛玻璃面板（backdrop blur 16px）+ 高光内描边 + 大圆角胶囊控件，兼容 4 套配色 × 浅/深 × 5 强调色；界面风格展示升级为三列微缩预览（经典 / 墨刻 / 霜璃）
- **墨刻强化**：方格纸底纹加深（浅 0.085 / 深 0.07），设置顶栏、手机快捷栏、状态栏、下拉框补粗墨线；分组小标题加强调色竖条；卡片圆角 2px、硬影 4px 4px；按钮/分段器/开关 2px 墨线 + 2.5px 硬影；一级标题 3px 底线、二级标题强调色左竖条、引用/代码/表格 2px 墨线 + 4px 硬影、行内代码带锐利小硬影
- 去掉经典模式下强调色圆点多出的灰色外框（未选中 `border: 0`，选中保留双层描边环）
## 1.8.36 — 「墨刻」风格与主题配色融合

- 「MANGA」更名 **「墨刻」（inkline）**，`normalizeUiStyle` 保留 `manga → inkline` 兼容映射，旧偏好不失效
- 「界面风格」与「主题」合并为一张「主题与风格」卡片：主题模式 / 界面风格 / 配色风格 / 强调色自上而下
- 界面风格改为**实时微缩编辑器预览**双卡（标题栏、文章标题、引用块、正文行、主按钮），绑定当前 CSS 变量，切换主题/配色/强调色时联动
- 墨刻不再覆盖配色，而是定义在 `data-theme-style` 与浅/深色之上（专属 `--ink`、`--ink-shadow`、`--line-soft`），因此 4 套配色 × 浅深 × 5 强调色可与「经典 / 墨刻」自由组合
## 1.8.35 — 外观页风格改列表单选、强调色改圆形点阵

- 「界面风格」从双卡预览改为设置页手感的**单选行列表**：经典留白（默认）/ 墨线分镜（MANGA），左侧带极简图标与说明
- 「强调色」改为一行紧凑布局：自动胶囊 + 5 个圆形色点，不再用方框矩阵
- MANGA 开关外框 48×28、轨道 2px 墨线，滑块 18×18 用 `translate(0,-50%)` 严格四边居中（开启 `translate(20px,-50%)`）
## 1.8.34 — 修复 MANGA 下开关看不清

- MANGA 风格把 `--line` 改成了深炭墨色，而开关未选中态的轨道底色直接用它，导致关闭时是一块纯黑；现改为浅纸灰 `--line-soft`，并补 1.5px 墨线边框与 2px 硬阴影
- 滑块改为 20×20 方角 + 墨线边框 + 纸白底，开/关两态留白均匀、位对齐
## 1.8.33 — MANGA 界面风格与强调色

- **界面风格**：外观页新增「界面风格」二选一——**MANGA**（漫画分镜：暖米纸底、墨线硬边、直角小圆角、硬偏移阴影、原稿纸细网格、Markdown 引用/代码/表格/复选框同步墨线化）与 **CLASSIC**（原有圆角留白，默认）；各有对应深色方案
- **强调色**：朱红 / 钴蓝 / 琥珀黄 / 青蓝 / 纯墨五组，外加「跟随主题」重置；按浅色/深色自动调整按钮与勾号前景对比度
- 设置项整理：「回收站保留」从设置根页移到回收站二级页；拼写检查副标题与编辑分组注释精简；修复等宽字体标签与 `›` 折行
- 状态持久化：`mdrs.uiStyle` / `mdrs.accent`，启动恢复并同步 Android 状态栏底色；「恢复默认外观与字体」一并重置
## 1.8.32 — 后台更新下载、字体与设置页打磨

- **更新下载重做**：新增 `UpdateDownloadService` 前台服务——多线路并发测速选路（Range 探测）、分段多线程下载、断点小重试、低速熔断换线、严格 SHA-256 校验、通知栏实时进度（线路/百分比/MB/网速）与「取消」按钮，完成时点通知直接拉起安装器；下载可切到后台继续写笔记
- **更新检查**：先直连 GitHub API（4.5s/5s 超时），失败自动走镜像；镜像池新增 `https://ghproxy.net/`；Android 13+ 下载前请求通知权限；移除阻塞式进度弹窗
- **全库搜索修复**：Android 端 `POST /api/search/all` 改由原生 `searchAllJson()` 处理（Rust 读不了 SAF `content://`），支持大小写/全词/正则、跳过 `.trash`/`assets`/隐藏目录，结果结构与桌面一致
- **字体**：内置离线 `JetBrains Mono`（WOFF2，约 92/94 KB，注册进 Rust 资源表）；界面与正文字体新增「霞鹜文楷」，手机未装系统字库时按需联网加载（三路 CDN 回退）；许可证页补 SIL OFL 1.1 致谢
- **外观页**：配色风格改为微型页面缩略图（各自纸面底色 + 顶栏 + 强调色条，含深色方案）；字体选择改为应用内卡片式子页（用对应字体实时渲染），不再用系统黑色下拉框
- **设置页**：返回箭头改 22×22 矢量图标并贴近标题；「版本历史 / 回收站 / 附件清理」三个页面重做（信息卡 + 徽章 + 虚线空态）；修复移动端保存按钮右侧多出的空心圆圈
## 1.8.31 — 搜索面板重做、顶栏按钮与设置页改版

- **搜索面板**：固定条件区 + 带图标与一键清空的输入栏、胶囊式开关（区分大小写 / 全词 / 正则）、与输入框等高的替换栏（全库模式自动隐藏替换）、命中总数摘要、带高亮片段与行号徽章的结果列表
- **顶栏**：「打开文件 / 保存」改为统一轻量圆角按钮组，保存按钮带未保存提示点
- **设置页**：「编辑」分组新增自动保存开关（与顶栏开关、localStorage 双向同步）；新增独立「外观」页（主题模式 / 配色风格四套带色卡预览 / 界面·正文·等宽字体与字号 / 即时排版预览 / 恢复默认）；新增独立「关于」页（版本徽章、更新检查与自动检查开关、源码仓库、更新内容、使用文档、隐私策略、许可证）
- 设置页导航改为多级返回栈，支持手机返回手势与桌面 Esc 逐级返回
- Android 侧新增 `setAutoUpdate` / `getAutoUpdate` 桥接，控制启动后 24 小时后台检查
## 1.8.30 — 启动时清掉缓存里的更新包与导出残留

- 手机上「设置 › 存储占用 › 缓存」长期偏大，来源是 `cacheDir/updates/` 里每次更新下载的安装包与 `cacheDir/export-out.pdf`——它们只在交给系统一次后就再没用了
- 启动时 `pruneCache()` 清掉这两类残留；WebView 自身的 Chromium 缓存仍在（系统也计入「缓存」），清理缓存在系统设置里做即可，不影响笔记
## 1.8.29 — 导出不卡、版本历史按文档隔离

- **导出响应**：Android 的 `exportPdf` 把 PDF 预渲染与写盘移到后台线程，前端先用 `requestAnimationFrame` 画出「正在生成…」再触发桥接，点击不再卡住
- **导出 HTML 修复**：嵌入式会话改用 `POST /api/export` 的 `inline` 返回 `{html}`，不再尝试往无权限目录写文件；新增 `defaultExportStem()` 统一解码 SAF `content://` 文件名；设置页去掉与 PDF 弹窗重复的「保留原始 HTML」
- **版本历史按文档隔离**：`Session::load_document` 打开文档时清空快照与 `next_snap_id`；`history::canonical_doc` 用 `<prefix>/document/<docId>` 作为 SAF 稳定身份（树视图与直接打开共享同一份历史，不同文件严格隔离）；重命名/移动时 `migrate()` 迁移历史目录
- **恢复不再覆盖**：`/api/snapshots/restore` 校验 `docPath` 与当前文档一致，且覆盖前先自动存一份新快照；`/api/snapshots` 返回 `docPath/docTitle/preview`；前端版本历史页顶部显示当前文档标题，每条显示时间、行数/字数与首行预览
- **Android 历史可持久化**：`DIANMO_HOME` 在 `onCreate` 早期指向应用私有目录，桌面与手机的快照不再互相冲突；SAF 保存后 `mark-saved` 带 URI 并自动记快照；重命名/移动/删除当前文档时同步 `POST /api/repath`
- 测试 103 → **107 项**，0 失败（新增 SAF 隔离、历史迁移、跨文档恢复隔离、inline 导出四项）
## 1.8.28 — PDF 导出更新

- 导出管线更新：`export::PdfHtmlOptions` / `pdf_html` 与 `/api/export/pdf`、`/api/export/pdf-preview` 同步调整，前端导出界面与 Android 打印入口一并跟进
- 测试 102 → 103 项，0 失败
## 1.8.27 — 全库搜索、置顶、主题预设与直接导出 PDF

- **全库全文搜索**：`POST /api/search/all`（root/case/word/regex/limit/perFile），复用 `mdcore::search` 逐文件匹配，跳过隐藏目录/`assets`/`.trash`，按命中数排序；前端搜索面板加「仅当前文档 / 全库」切换，点结果直接打开并跳到命中行。1 万行语料实测 10–50 ms（debug 构建）
- **拖到文件夹上悬停展开**：鼠标与触摸拖拽都支持，600 ms 悬停自动展开折叠的文件夹（就地插入子行，避免整树重绘导致浏览器取消拖拽）
- **回收站保留天数**：`prefs.json` 的 `trashKeepDays`（3/7/30/0=永不，默认 30），启动时按 mtime 清理；回收站每项显示删除日期
- **笔记置顶**：`pinned.json`（原子写），侧栏「当前文件」下方新增置顶小节，菜单可置顶/取消；重命名跟随、删除自动移除、失效项标灰
- **主题预设**：纸张 / 中性 / 海洋 / 高对比四套 × 亮/暗，纯 CSS 变量（无 filter），设置面板可选并持久化；未设置时与原色板逐字节一致
- **直接导出 PDF**：新增 `/api/export/pdf`、`/api/export/pdf-preview`（`export::PdfHtmlOptions`：目录、分页、页眉页脚等），不再只依赖浏览器打印对话框
- 测试 85 → **102 项**，0 失败
## 1.8.26 — 块级增量解析

- 引擎缓存块结构：`apply()` 只重解析受影响的块区间（起点取变更块的前一块，终点取一个在新旧解析中都是块起点、且落在公共后缀里的行），后续块按行差量平移；`undo`/`redo`/打开文件仍走全量
- 围栏、表格、HTML、FrontMatter 不会被切开：围栏中间的行不是块起点，天然不会被当作恢复点（有专项测试断言 from/to 覆盖到块尾）
- 新增 `incremental.rs` 与 `tests/incremental_parse.rs`：6 份语料 × 120 次 = **720 次确定性随机编辑**对拍，断言增量结果与全量 `parse_blocks` 逐块 `start/end/kind` 全等；可复用编辑快路径命中 **665/665**；另有 4 类跨块编辑与「增量 Engine 视图 vs 全新 Engine 逐字节相同」的测试。测试总数 71 → **85**
- 实测（110 万字 / 63,945 行，6 轮交替、同一 fixture）：`/api/view` p50 **33.9 → 20.3 ms**（−40%）、`/api/meta` **22.9 → 13.5 ms**（−41%）、单次敲键 **67.4 → 60.0 ms**（−11%，受限于每次仍上传 1.9 MB 全文）
- 已知限制：CRLF 文档、空文档、undo/redo 走全量；块缓存只由 `apply()` 维护，绕过它直接改 `Doc` 会让缓存失真（当前只有测试兜底）；引擎常驻内存增加约 2.5 MB（44k 块）
## 1.8.25 — /api/meta 不再渲染整篇视图

- `Engine::meta()`：只做块解析 + 大纲 + 统计 + 标题，不构造任何 LineView。`/api/meta` 原来走全量 `view()`，110 万字要 **240 ms**，现在 **28 ms**
- 实测（110 万字）：单次敲键 p50 **85 ms → 61 ms**，`/api/view` **46 ms → 30 ms**，`/api/meta` **240 ms → 28 ms**
## 1.8.24 — 窗口渲染少做无用功

- `BlockInfo` 先按窗口过滤再构造（原来先给全部 4.2 万个块建对象再筛掉），并跳过窗口路径上的整篇大纲构建
- 实测（110 万字）：敲键 p50 89 ms → **85 ms**，`/api/view` 45 ms。收益比上一轮小，说明剩下的墙已经不在渲染，而在「整篇块解析 + 每次上传全文」
- 已知待办：`/api/meta` 仍走全量 `view()`（实测 240 ms），应改成只算大纲与统计；块解析仍是整篇，下一步要按块增量
## 1.8.23 — 服务端只渲染窗口内的行

- `render::build_range(doc, active, from, to)`：整篇仍做块解析（结构需要），但**只为窗口内的行构造 LineView/runs**，表格与代码块也只取与窗口相交的。`build()` 变成 `build_range(0, usize::MAX)` 的薄封装
- `/api/edit`、`/api/view` 的窗口响应改为直接调用它，不再"先渲染全篇再切片"
- 实测（110 万字）：单次敲键 p50 **116 ms → 89 ms**，`/api/view` **120 ms → 45 ms**；修掉一处块范围判断（首行单行公式/未闭合围栏）导致的误跳过，71 项测试全过
## 1.8.22 — 不再每个键都整篇算一次哈希

- `Engine::dirty()` 原来每次都把全文做一次 `DefaultHasher`（110 万字约 1.9 MB），而它出现在每个编辑响应里。改为缓存：文本变更时置空、保存/挂载路径时置为「已保存」
- 实测（110 万字）：单次敲键 p50 **135 ms → 116 ms**
- 顺带实测了一个方向并放弃：把上传改成增量补丁（`{start,end,insert}`）在本地回环下**没有收益**（154 ms，反而略慢），瓶颈不在上传而在服务端整篇重渲染，所以没有启用——服务端能力留在代码里但客户端仍发全文，避免多一条可能不同步的路径
## 1.8.21 — 大文档只传可视窗口（百万字从 1.4 s/键 降到约 135 ms/键）

- **根因**：`/api/edit`、`/api/view` 每次都把整篇视图序列化后发送——110 万字文档一行不落，单次响应 11–14 MB（其中 7.3 MB 是行、2.2 MB 是块、2.3 MB 是表格）。前端的虚拟窗口只省了 DOM，没省传输
- `/api/edit`、`/api/view` 现在接受 `{from,to}`，只返回该窗口的行、与之相交的块/表格/代码块，以及 `total`；前端把窗口拼回已有视图（行数变化时把未知部分标为占位，滚动到那里再按需拉取）
- 新增 `/api/meta`：窗口响应不再携带大纲，打字停顿 450 ms 后单独刷新大纲与统计
- 实测（110 万字 / 63,945 行，release）：单次敲键 **1422 ms → 约 135 ms**，响应体 **11.0 MB → 210 KB**；浏览器里实际输入，字数 1,103,123→1,103,124，渲染行数保持 268（窗口化未被破坏）
- 仍待优化：每次敲键仍上传全文（约 1.9 MB，约占剩余时间一半），引擎每键仍整篇重解析/重渲染（约 60–90 ms）——下一步做增量上传与增量解析
## 1.8.20 — 手机快捷键只在键盘弹出时出现；打字机换成只读；重新设计 PDF 排版

- **手机快捷条**：默认隐藏，点进正文（弹出键盘）时出现，失焦或进入只读时消失。点击条上的按钮用 `mousedown` 阻止默认，键盘不会被收起；启动时程序的自动聚焦不算"用户要键盘"
- **打字机模式 → 只读模式**：按钮换成「只读」，`contenteditable` 置 false，整页仍可滚动/查找/复制但不能改；F9 切换只读、F8 切换专注（菜单里的「打字机模式」条目改为「只读模式」）
- **PDF 排版自己设计**：`@page A4 / 18mm 16mm 20mm`；正文 11pt/1.72 行高，标题 20/15/12.5pt 且不与下文分页；代码块与表格禁止跨页切断、表头逐页重复、保留浅底色（`print-color-adjust: exact`）；引用左侧细线、链接在括号里附 URL；顶部一行「标题 · 日期」；导出时用笔记名做文档标题，另存 PDF 时文件名不再是 document
## 1.8.19 — 目录排序；文件夹「更多」菜单（重命名 / 删除）

- 工具条新增排序按钮 `⇅`：**名称 A / 名称 Z / 最近修改**，选择记在 `localStorage`。名称用语言感知比较（中文按拼音序、数字自然序），时间相同时回退名称；SAF 列表没有时间戳时同样回退名称
- 每个文件夹行右边加了「⋯」更多按钮：新建笔记 / 新建文件夹 / **重命名文件夹** / **删除文件夹**（手机上长按文件夹出现同一菜单）
- 删除文件夹会整个目录移入应用回收站（桌面端 rename 进 trash，Android 走 `DocumentsContract.deleteDocument`）；若其中正打开着文档，确认框会额外提示
- 重命名/删除文件夹只清掉该子树的缓存并刷新父目录
## 1.8.18 — 文件工具条改成一行「筛选 + 新建 + 文件夹」；修点一下冒出胶囊

- **工具条合成一行**：左边是无边框的筛选输入框（带放大镜），右边是「＋ 新建」「📁 文件夹」两个幽灵图标按钮，去掉原来的三个大按钮
- **搜索变成就地筛选**：输入即过滤目录树；深层命中的文件会自动展开它的父目录；没有命中显示「没有匹配…」；Esc 清空。原来的「快速打开」浮层仍可用 Ctrl+P
- **修拖拽误触**：点一下会冒出跟手胶囊、再点一下才消失——原因是手指在 320ms 长按阈值前抬起时没清掉计时器，长按倒计时照常触发。现在 `touchend`/`touchcancel` 都会清掉它，并用 `still` 标志确保抬手后不再开始拖拽
## 1.8.17 — 手机端能拖动文件了；进不去目录时也列出当前文件

- **触摸拖拽改用 `touch` 事件**：原先用 pointer 事件，Android 一旦把这次手势判给系统的长按/文字选择就会发 `pointercancel`，拖拽当场死掉——真机上「怎么拖都不动」就是这个原因。触控判定也放宽：长按阈值 420ms → 320ms（抢在系统 ~500ms 长按之前），手抖容差 8px → 14px（避免按住时轻微移动被当成滚动）
- 拖拽结束无论从哪条路径退出（正常松手、`touchcancel`、切后台）都会清掉跟手的胶囊；之前某条异常路径会把它留在屏幕上
- **「进不去目录」时列出这一个文件**：当前文档不在已授权目录树内、或没有打开任何文件夹时，文件面板直接显示这一个文件（带图标、可点、高亮），不再只剩空列表或提示语
## 1.8.16 — 手机端记住上次打开的文档

- 以前每次启动都回到内置的「欢迎使用点墨」，等于手机上的「开屏落进默认路径」。现在会重开你上次停留的文档（SAF URI 存在 `SharedPreferences`，读取失败或授权失效时清掉并回退到内置笔记）
- 面板跟随：启动后若已授权目录树，会自动展开到这篇文档；打开树内任意文件同样展开到它
- 手机端的既定限制：SAF 只能列用户授权的那一棵树，所以树外的文件（包括应用私有的欢迎笔记）无法在目录里显示——由面板顶部「当前文件」块负责显示它的名字和路径；打开树外文件时不做根切换
## 1.8.15 — 开屏不跳默认目录；打开的文件始终在面板里

- **开屏**：文件面板停在你上次停留的文件夹，没有记录时显示「最近打开」；不再自动跳进默认笔记目录（`%APPDATA%\dianmo\notes`）
- **打开文档时面板跟着走**：如果面板当前的根不是这个文件的父目录、也不是它的祖先，就把面板切到父目录并高亮该文件；如果已经在父目录或祖先里，只逐级展开到它，**不动根**——打开同目录的兄弟笔记不会重新加载整棵树
- 手机端（SAF）：只在已授权目录树内展开到当前文档；树外的目录本来就列不出来，不做根切换
- 最近打开、快速打开、双击链、SAF 选择器打开的文件都走同一条 `revealCurrentFile()`
## 1.8.14 — 文件列表支持拖拽移动（鼠标 + 触摸）

- **鼠标**：把文件/文件夹拖到目标文件夹上松手即可移动；拖到目录树顶部的文件夹名上等于移回根目录
- **手机**：长按一行约 0.4 秒「提起」（轻微震动 + 跟手的胶囊），拖到目标文件夹松手完成移动；在空白处松手等于原来的长按菜单（重命名/删除照旧，不会被拖拽抢走）
- 移动后只刷新源目录与目标目录；如果移动的正是当前打开的文档，标题栏路径同步更新
- Android 新增 `/api/fs/move`：走 `DocumentsContract.moveDocument`（可选 API），不支持的 provider 会明确报错而不是假装成功
- 提起后浏览器自带的 `contextmenu` 与随后的合成 `click` 都会被吞掉，避免菜单弹两次或松手时误开文件
## 1.8.13 — 新建后只在原目录插入，不再整棵重新加载

- 之前新建笔记会清空整个目录缓存（`state.treeCache = {}`）再从根展开，看上去像「目录被重新链接」：展开状态闪烁、其它文件夹被重新请求一遍。现在只重读**当前目录**并重绘，其它文件夹缓存与展开状态原样保留
- 手机端改名/删除之后同理：父目录由 `folderOf()` 从 `content://…/document/primary:A/B/file.md` 还原成真正的目录 URI（之前拿文档 URI 当目录去请求，列表永远是空的）
- 实测：在根目录新建一条笔记，只发生 **1 次** `/api/fs/list`（当前目录），已展开的子目录保持展开，新文件立刻出现在列表里并自动打开
## 1.8.12 — 手机端输入框换成应用风格的卡片

- 新建/重命名/删除的对话框之前是裸 `AlertDialog`：大标题、系统下划线输入框、留白怪异。现在统一成应用自己的卡片：圆角 18dp、描边、半透明遮罩、22dp 内边距，标题 16sp 粗体，输入框是带描边的圆角框（不再有下划线），确定键用主色、取消键用次级灰
- 输入框打开即自动聚焦并弹出键盘，默认名会自动全选，直接打字即可替换
- `alert()` 的错误提示也走同一套卡片（原先只有系统消息框）
## 1.8.11 — 新建可分「笔记 / 文件夹」，文件树加图标

- **「新建」先问建什么**：点按钮弹出两个选项——新建笔记、新建文件夹，都落在当前文件夹里（以前只能建笔记，文件夹只能从长按菜单里找）
- **文件树加 SVG 图标**：文件夹用「闭合/展开」两种状态图标，文件用文档图标；展开的文件夹与当前文件的图标跟着高亮色走，原来的 ▾/▸ 文本箭头被图标取代
- 「最近打开」列表同样带文档图标，显示的是可读文件名而不是 `content://` 串
## 1.8.10 — 路径解码改在前端，覆盖所有返回

- 1.8.9 只在 `/api/boot`、`/api/view` 的返回里塞了可读路径，而点文件走的是 `/api/open`（返回未打补丁的 boot），打字走的是 `/api/edit`（直接来自引擎）——所以侧边栏那块又显示回 `content://…%E7%AC%94…`。现在把解码放在前端 `readablePath()`：`content://…/document/primary%3A%E7%AC%94…%2F%E9%80%9F…md` → `笔记F/第一章 速算法/速算法.md`，内部笔记 → `内部笔记/欢迎使用点墨.md`，桌面路径原样不动
- 高亮用的 documentId 也在前端推导（`docIdOf`），不再依赖某个接口是否带了 `docId` 字段
- 删掉 Java 侧那份重复的 `displayPathOf`，只保留一处实现
## 1.8.9 — 手机端文件面板真正能用；路径显示成人话

- **WebView 里原本没有对话框**：`window.prompt` 返回 null、`window.confirm` 恒为 false，于是手机上的「新建 / 重命名 / 删除 / 关闭有改动的标签」全部静默失效（点了没反应）。补上 `WebChromeClient` 的 `onJsPrompt / onJsConfirm / onJsAlert`，用系统对话框接管；顺带 `alert()` 的错误提示也能看见了（之前「保存失败：…」这类信息直接消失）
- **路径不再是 `content://com.android.externalstorage.documents/tree/primary%3A…`**：新增 `state.displayPath`，手机显示 `READNOTE/第一章 速算法/速算法.md`、内部笔记显示 `内部笔记/欢迎使用点墨.md`；标题下那行小字也用它
- **文件面板顶部固定显示「当前文件」**：内部笔记不在任何已授权目录里，光靠目录树永远看不到它；现在面板最上方有一块显示当前文件的名字和可读路径
- **目录树会自动展开到当前文档**：手机上打开子目录里的文件后，树会逐级展开并高亮它；之前要自己一层层点开才看得见
- **高亮改按 documentId 比对**：同一个文件从树里打开是 `…/tree/x/document/y`，从系统选择器打开是 `…/document/y`，按 URI 字符串比对会漏掉高亮
- **改名/删除只刷新对应的目录**：手机上原本拿 `content://…/document/…` 去当目录名请求列表（必然为空），树还停在旧状态；现在清缓存并从根重新展开
## 1.8.8 — 开屏笔记落到默认路径，侧边栏跟随当前文件

- **首次启动就把「欢迎使用点墨」写成真实文件**：放在 `<应用数据>/dianmo/notes/欢迎使用点墨.md`（Windows 是 `%APPDATA%\dianmo\notes\`，Linux 是 `~/.config/dianmo/notes/`，macOS 是 `Application Support/dianmo/notes/`）。之前它是内存里的无名文档，标题栏显示「未保存」、自动保存和版本历史都没有目标；现在第一次启动写盘，之后每次启动打开它，用户改过的内容不会被示例文本覆盖
- **侧边栏的文件面板会定位到当前文档**：启动时如果没有记住文件夹，就自动展开当前文件所在目录并高亮该文件（之前是一句「还没有打开文件夹」）。手动选过文件夹的仍然以用户的选择为准；列目录失败时保持「最近打开」列表不变
- 手机端不受影响：那里由 SAF 授权决定目录，仍以用户选的文件夹为准
## 1.8.7 — 审计修复（安全 / 逻辑 / 手机端）

### 手机端

- **网页线程违规崩溃**：`loadPicked` 在 JavaBridge 线程调用 `webView.evaluateJavascript`（WebView 只允许 UI 线程），打开 SAF 文档时可能抛 `RuntimeException`；错误分支还在无 Looper 的线程里 `Toast`，自己也会崩。现在统一 `runOnUiThread` + `alive()` 守卫
- **没有 `onDestroy`**：WebView（以及挂在它上面的 JS 桥、Activity）从不释放。现在 `onDestroy` 与 `fallbackToNative` 都会 `removeJavascriptInterface` + `destroy`，异步回调（更新检查、下载进度）先判断 `isFinishing()/isDestroyed()`
- **保存后一直显示「未保存」**：桥里的 `/api/save` 自己写 SAF 文件，引擎的 `saved_hash` 不更新，于是文档永远 dirty、自动保存每 1.8 秒重写一次。新增 `/api/mark-saved` 让壳层回报「已落盘」，保存与另存为都会调用
- **切后台丢最后 1.8 秒的编辑**：自动保存有防抖，WebView 被回收时不会再有 JS 回调。现在 `onPause` 直接把引擎文本写回当前文档（SAF URI 或私有笔记）并标记已保存
- **移动端没有文档身份**：通过 SAF 打开的文档在引擎里是「无标题」，草稿、版本历史全挤在同一个 `untitled` 槽位里，打开第二篇就会把第一篇的草稿当成自己的。新增 `nativeOpenTextAt(text, uri)` → `Engine::attach_path`，文档按 URI 记账；`Engine::save` 同时拒绝 `content://` 身份，避免把 `content:/…` 当相对路径建出奇怪的目录
- **手机端没有草稿恢复条**：`if (r.draft && !embedMode)` 让 WebView 里永远不提示崩溃草稿；现在两端一致
- **返回键先关「浮层」**：表格编辑、斜杠菜单、行菜单开着时，返回键会直接退出 App。现在先提交表格/关菜单，再交给系统
- **APK 下载没有校验**：手机端的更新检查完全不返回 `apkSha256`/`apkMirrors`（只有桌面 Rust 版有），所以镜像回退在手机上从来没生效、哈希校验被跳过。现在 Java 侧也解析 `digest` 并返回镜像；镜像下载必须带 SHA-256，直连 GitHub 才允许无摘要
- **两条安装实现合并**：原生对话框那条既不校验哈希也把远端 `tag_name` 直接拼进文件名。现在共用 `fetchApk`（流式 + SHA-256 + 进度），文件名净化，下载主机白名单（github.com / *.githubusercontent.com / 两个镜像），缺少「安装未知应用」权限时跳设置并在 `onResume` 继续
- **`versionCode` 改为按版本号自动计算**（`major*10000 + minor*100 + patch`，1.8.7 → 10807）：不再手工维护计数器，也就不会再出现「版本名更高、版本号更低」导致系统拒绝安装
- **更新下载改为镜像优先**：发布带 SHA-256 时先试国内镜像、直连 GitHub 兜底（被墙的直连地址原来会先卡满 15 秒超时），连接超时从 15s 降到 7s，全部失败时提示「所有下载地址都失败」
- **构建脚本会降级版本号**：默认 `0.3.0-mobile / 3` 覆盖清单，导致装过 13 的设备无法升级、更新比较永远为真。现在只在显式传参时覆盖，并按 `version.rs` 告警；清单 `versionName` 对齐到 `1.8.6`
- **Android 报的版本号与引擎不一致**：`appVersion()` 取清单里的旧版本，更新检查因此每次都说「有新版本」。现在优先取引擎版本，桥不再覆盖 `/api/boot` 的 `version`
- **原生库缺失时白屏闪退**：`System.loadLibrary` 失败会让每个 native 调用抛 `ExceptionInInitializerError`，「原生 UI 兜底」同样依赖 native。现在加载失败时直接显示说明页（arm64 才随包发布）
- **每次重绘都白算一遍 HTML 导出**：`nativeParse` 每次都跑完整的 pulldown-cmark 导出，而原生 UI 从不读它。现在只返回 `view`
- **SAF 授权与目录**：`takePersistableUriPermission` 原先在打开/另存为分支没有 try/catch（不支持的 provider 会 `SecurityException`），且按 READ 申请导致保存失败；现在按 intent 实际授予的 flag 申请并容错。文件名改用 `DISPLAY_NAME` 而不是 `content://` 的末段 id
- **WebView 加固**：关闭 content 访问与 file URL 的跨源读取，明文混合内容禁止；`shouldInterceptRequest` 只响应 `mdrs.local` 的请求，笔记里的 `https://` 图片不会再被换成 APK 内的资源
- **JS 桥越权**：`/api/fs/rename`、`/api/fs/delete` 现在要求目标 URI 属于用户已授权的目录树或当前打开的文档
### 逻辑漏洞

- **光标在超长文档里跳到别的行**：视图重绘会重新锚定虚拟窗口（`start` 变了），但光标恢复用的是重绘前的 **DOM 序号**，于是每点一次/敲一个字就偏移 `新start - 旧start` 行，后续输入写进错误的行。现在重绘后一律按 **源码行号** 重新定位（`domIndexOf(src)`）；实测 5000 行文档点击第 3129 行输入，修复前落在 3147，修复后落在 3129
- **`state.active` 语义统一**：paint 锚点、大纲高亮、滚动定位要的是源码行号，`setCaret` 之前存的是 DOM 序号，两者在含表格或已滚动窗口的文档里不一致；现在统一为源码行号，DOM 序号只在渲染层内部使用
- **围栏代码高亮打错行**：`applyFenceHighlight` 把源码行号直接当 DOM 序号传给 `lineRow`，表格之后/滚动窗口里会给错误的行上色
- **全部替换吞掉 `$1`**：非正则模式下替换串被当成正则展开，用户输入的 `$1`、`${name}` 直接消失（`price: 5` → `price: `）。现在只有正则模式才展开分组
- **全词匹配 + 正则**：勾了「全词」又勾「正则」时全词被静默忽略，现在用 `\b(?:…)\b` 包一层（非捕获组，不影响分组编号）
- **表格提交校验**：客户端提交的 `start..end` 若因撤销/切标签/并发编辑而过期，原来会盲插到错误的行；现在先确认该区间仍是一张表，否则回 409 并提示重开表格
- **保存后残留草稿**：无标题文档另存为之后，`drafts/untitled.md` 仍然留着，下次冷启动会把旧内容当成「可恢复草稿」弹出来；现在保存时连同旧 key 一起清掉
- **关闭脏标签页**：关标签会直接丢弃引擎，未保存的内容既没有文件也没有草稿；现在先确认

### 安全与数据完整性
