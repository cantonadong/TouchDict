# TouchDict 开发日志

## 2026-12-28 发布 1.12：追问、按日期导出与复制、换行断字取词、三轮优化

- 取词：Readest 等 Chromium 页面自动断字时，UIA 文本带有画出来的连字符（`plum-meted`），而文本元素的 Name 是原文（`plummeted`）。`src/selection.rs` 用原文对照，只合并原文没有的连字符，`short-term` 这类真连字符不动。
- 历史条目新增 `lastQueriedAt`（Unix 秒，最近一次查询时间），供按日期导出。旧记录没有日期且无法补出，再次查询后才会有；旧版程序仍可读取新文件。
- 修复 Ctrl+滚轮缩放无效：步长以小数写入 JSON，读取端按整数解析得到 0。
- 性能：刷新界面不再复制整份历史；设置窗口隐藏时不计算其状态，打开时再刷新；没有连字符的文本不再多做跨进程读取。实测 500 条历史时主窗口一帧约 2 ms、写历史约 2 ms，未改动。
- 日志：取词子进程不再写 `process entry`（占近一半行数）；`rust-ui.log` 超过 1 MB 时改名为 `rust-ui.old.log`，只保留一份旧日志。
- 导出：直接点“导出”为全部；悬停或键盘聚焦时，上方浮出“导出今天 / 导出近 7 天”（含今天，按本地日历日，`src/dates.rs`）及条数，0 条置灰；导出期间按钮显示“导出中…”。预览：`ui/preview/history-export.html`。
- 复制：主窗口右侧底部新增“复制”，复制当前结果的一行（制表符分隔，不含表头）。导出与复制共用 `Entry::columns`，列为：词语、词性、意思、数（查询次数）、例句、翻译。底部按钮放不下时（小窗口加大字号）自动隐藏图标。
- 追问：主窗口右侧底部“追问”打开子页，只替换右侧内容区，搜索框和历史列表保留；返回按钮或 Esc 回到查询结果。提问附带查询结果和最近 10 轮已回答的问答，使用当前模型（`Backend::follow_up`、`model::FOLLOW_UP`）。对话按结果存在 `App::chats`，只在内存里，退出软件即丢弃；切换到其他结果时自动离开子页。预览：`ui/preview/follow-up.html`。
- 主窗口现在有两个输入框（`SEARCH`、`ASK`），追问打开时窗口焦点给追问框。
- 验证追问：试用版加独立 `APPDATA`，在 `CreateDesktop` 建的隐藏桌面里发鼠标键盘消息，再用 `PrintWindow` 截图。剪贴板是各桌面共用的，测试时不要点“复制”。
- `build.ps1` 结束旧进程后等待其退出再覆盖 EXE，避免“文件被占用”。
- 坑：PowerShell 等系统 DPI 感知进程的 UIA 坐标在 150% 屏幕上是 TouchDict 坐标的 1.5 倍，用 `--capture` 测试时要先换算。
- 第二轮优化：
  - 鼠标取词时，页面别处的选区不再被当成取词目标，只有指针落在选区上才用选区。
  - 选中后点查词按钮（或 Ctrl+Alt+S）现在带上所在句子；以前没有上下文。超过 300 字的选区不取。
  - 链接等把一句话拆成多个文本元素时，例句里的断字也会合并（对照整段各文本元素的 Name）。
  - 焦点元素读不到文本时先看指针下的元素，仍读不到才用 Ctrl+C；借用剪贴板后，图片和文件也会还原（以前只还原纯文本）。
  - 查询途中更换模型不再让页面停在“查询中”，已显示的结果保留。
  - 去掉选区定位的调试截图 `highlight-debug.bmp`（每次扫描都写约 0.5 MB 屏幕截图）；`read_uia` 拆成几个小函数，“是否同一条历史”的判断合并为 `Entry::is`。
  - 验证：隐藏桌面里的 CentBrowser 页面，鼠标取词与选区读取；剪贴板测试在独立窗口站运行（`cargo test clipboard -- --ignored`）。
- TouchDict 窗口在前台时，SayInput 收不到右 Alt：关闭 tao 默认的键盘/鼠标 Raw Input 注册（程序没有使用 `DeviceEvent`）。推断是该注册让 Windows 在本窗口前台时跳过低级键盘钩子，待真机确认。
- 第三轮优化：
  - 启动或从托盘打开窗口时不再误触发查词：tao 抢焦点会模拟左 Alt，被自己的键盘钩子当成取词（日志里 62 次启动有 22 次）。改用 `native::bring_forward`，模拟的 Alt 带标记，由钩子丢弃。主窗口最小化时从托盘打开也会还原。
  - Claude 查词和追问快约 0.8 秒：收到完整 JSON 即返回，不等 Claude Code 退出（实测结果先于退出约 770 ms）；进程 10 秒内未结束才终止。
  - 结果校验忽略弯撇号、引号、特殊连字符的写法差异；以前查 `don’t` 会多查一次或报错。
  - 更换模型（托盘、设置、账号变化）统一为 `drop_pending`：只取消进行中的查询，保留已显示的结果和追问。
  - `settings.json` 损坏时改用默认设置启动，原文件保留为 `settings.json.corrupt`。
  - 触摸板 Ctrl+滚动按累计 120 缩放一级；输入框 Ctrl+退格删除一个词；窗口重新显示时恢复加载动画。
  - 验证：单元测试 11 个，真实 Claude 查询 12 例（`live_lookups`），隐藏桌面试用版操作输入框和缩放。
- 清理：删除旧 Go 版源码（`cmd/`、`internal/`、`go.mod`、`go.sum`），Rust 版不依赖它们；需要时从 `d768512` 或更早的提交取回。

## 2026-12-24 发布 1.11：去掉 WebView2，界面改为原生绘制

- 主窗口、查词卡片和设置改由 `src/ui/`（`gfx` 绘图与文字、`view` 主窗口和卡片、`settings` 设置）绘制。删除 `src/pages.rs`、`ui/settings.*`、`vendor/webview2-com-sys` 和 `build.ps1` 的 WebView2Loader 检查。`internal/`、`cmd/` 是旧 Go 版源码，保留不动。
- 内存：旧版连同 WebView2 进程约 320 MB；新版在隐藏桌面测试时 18–28 MB，实际使用约 35 MB。
- Delete 和上下键只在焦点位于历史列表时操作历史；输入法组字期间不处理快捷键；固顶、切换菜单时保留卡片里未提交的输入；卡片重试使用原查询，而不是输入框里未提交的文字。
- 试用版：编译时设置环境变量 `TOUCHDICT_TRIAL=.Trial`，单实例锁与正式版分开，且不修改开机启动；正式编译前必须取消该变量。查词历史保存在 EXE 同目录，试用版不会共用正式版的历史。
- 界面预览：`cargo run --example pages`。
- 验证：隐藏桌面自动测试通过；用户试用期间两次划词查词均成功。
## 2026-12-24 发布 1.10：新增 Claude 查词

- 需求：Codex 经常受限，增加 Claude 作为另一个服务商；设置页先选服务商，再选模型，不自动切换。
- 实现（`src/claude.rs`）：后台调用本机 Claude Code（`claude -p`），使用它自己的登录，TouchDict 不读取也不保存凭据。禁用工具、自定义配置和会话保存；移除环境里的 `ANTHROPIC_API_KEY`，避免走 API 计费。
- 模型列表写在 `claude::MODELS`，为 2026-12-24 用用户账号实测可用的 12 个，按 API 单价降序；默认 Haiku 5.5。Fable 5 / 5.1 / 5.2 提示用量点数用完，未列入。配置里存为 `claude:<模型 id>`；`claudeEnabled` 只表示在 TouchDict 里启用，断开不会退出 Claude Code。
- 未登录时设置页按钮变为“登录”，打开 `claude auth login` 控制台窗口。托盘“模型”菜单按 Codex / Claude 分成两个子菜单。
- npm 安装的 `claude.cmd` 只是脚本，程序直接找旁边的 `claude.exe`，避免 cmd 转义参数。
- 界面预览：`ui/preview/claude-settings.html`。
- 设置窗口原来单栏高 957 像素，接近一屏：改为左右两栏（窄于 760 像素时恢复单栏），并限制在屏幕工作区内，超出时内部滚动、保存按钮固定在底部。

## 2026-12-23 查词按钮图标发虚

- 问题：悬浮查词按钮的放大镜发虚。
- 原因：进程 DPI 不感知，`GetDpiForMonitor` 在 `physical` 之外调用，总是返回 96，按钮在 150% 屏幕上仍按 34 像素绘制，放大镜只是约 17 像素的字体字形。
- 修复（`src/bubble.rs`）：在 `physical` 内查询 DPI，按真实缩放绘制（150% 时按钮为 51 像素）；放大镜不再用字体，改为在 `render` 里按距离计算的矢量图形；按钮和镜圈边缘对齐整像素。
- `work_area` 也改到 `physical` 内查询，否则得到的是缩小后的工作区，按钮靠近屏幕右侧、下方时会被误判为越界。
- 读不到选区时的估算偏移改为 1.5 / 6.5（按 DPI 缩放），150% 下仍是原来的 2 / 10 像素。

## 2026-12-21 悬浮按钮改为查词

- 问题：在 Sublime 里选中单词点朗读按钮，只发音不弹卡片；日志里没有任何 `speak capture` 记录，点击后的流程没走到弹卡片那一步，原因未确认。
- 改动：悬浮按钮图标从喇叭改为放大镜（Segoe MDL2 `E721`），点击后读取选区并弹出查词卡片，与单按 Alt 走同一条 `Captured` 流程（是否自动发音按“自动发音”设置）。Ctrl+Alt+S 朗读不变。
- 日志新增 `bubble lookup clicked` / `bubble lookup capture: …`，以及 `bubble: show/hide/mouse down/selected` 等按钮状态记录。
- 真正原因：按钮窗口被系统做了 DPI 虚拟化。日志显示按钮按 (298,567) 放置，用户实际点击在 (481,891)，约 1.6 倍（屏幕缩放）。按钮因此离选区很远，且鼠标按下时 `contains` 判定在按钮外，直接隐藏，点击永远到不了按钮。
- 修复（`src/bubble.rs`）：创建窗口、`SetWindowPos`、`UpdateLayeredWindow`、`GetWindowRect` 都在 `SetThreadDpiAwarenessContext(PER_MONITOR_AWARE_V2)` 下执行，与鼠标钩子的物理像素坐标一致。用户确认修复后，去掉了排查用的按钮状态日志。
- 按钮改为 34×34 圆角正方形（圆角 8，按 DPI 缩放），放大镜图标同比放大，方便点击。
- 坑：TouchDict 进程实际是 DPI 不感知（`GetProcessDpiAwareness` = 0，清单里的 PerMonitorV2 没生效），取词子进程里 UIA 返回的选区矩形是缩小后的逻辑坐标，按钮因此偏左偏上。`probe` 取词时把线程切到 PER_MONITOR_AWARE_V2，与鼠标钩子坐标一致。整个进程的 DPI 模式没有改（会影响主窗口/卡片尺寸）。
- 按钮左上角 = 选区右下角；读不到选区时用松开点估算（右 2、下 10）。日志记录 `bubble: gesture end … selection corner …`。
- Sublime 读不到 UIA（corner 为 None），而双击选词时松开点在单词中间，按松开点估算只会越调越偏左。新增 `bubble::highlight_corner`：截取松开点附近一条屏幕像素（物理坐标），取点左侧小块里最多的颜色作为选区高亮色，向右找高亮结束的列、向下找高亮结束的行，得到选区右下角。扫描到边界还没结束（说明是页面底色而不是选区）就放弃，退回估算。
- 位置：选中后先用 UIA 读选区（`probe` 现在也返回选区最后一行的矩形），按钮左上角贴在选区右下角；读不到（如 Sublime）时按松开鼠标的位置估算：右移 10、比行中线低 4。读到的角点离鼠标太远（>400/150）视为不可信，改用估算。I 形光标的拖选也先等 UIA 结果再显示，避免按钮跳位。

## 2026-12-17 查词卡片被 Chrome 挡住

- 问题：在 Google 搜索页按 Alt，能听到发音，但看不到卡片。
- 原因：日志显示取词、查词都成功，卡片窗口也是显示状态，但没有置顶，被 Chrome 压在下面。卡片关闭（`close_view`）或取消钉住时会调用 `set_always_on_top(false)`。之后再弹出时，`SetWindowPos(HWND_TOPMOST)` 返回成功，却间歇性地没有生效，持续好几秒，前台是 Chrome 时也遇到过。去掉 `WS_EX_APPWINDOW` / `WS_EX_NOACTIVATE` 也不能稳定复现或解决。同一时间主窗口、设置窗口都能正常置顶；卡片是唯一下面挂着 WebView2 进程 IME 窗口的窗口，可能与此有关，未确认。
- 修复（`src/desktop.rs`）：卡片窗口创建时就置顶（`with_always_on_top(true)`），关闭和钉住/取消钉住都不再取消置顶（钉住只控制点外面时是否自动隐藏）。另外卡片显示期间每 30ms 检查一次，不在最上层就重新置顶，状态变化写日志（`lookup popup refused topmost` / `raised after retry`）。

## 2026-12-16 朗读按钮同时打开查词卡片

- 需求：选中文字后点朗读按钮，除了朗读，还要弹出查词卡片。
- 实现（`src/desktop.rs` `SpeakCaptured`）：如果是点按钮触发的（按钮处于 held 状态），先在选区位置弹出卡片并查词，再完整朗读选区。查词时临时关闭“自动发音”，避免卡片自己发音和朗读重叠。朗读快捷键 Ctrl+Alt+S 也同样弹出卡片并朗读；单按 Alt 本来就弹卡片查词。

## 2026-12-14 左 Alt 不再触发应用菜单

- 问题：在 Slack 里按左 Alt 会打开 Slack 菜单。原因是按住 Alt 超过 0.9 秒时，钩子会把 Alt 重放给系统，Slack 等应用因此激活菜单。
- 修复（`src/native.rs` `key_hook`）：单独按下并松开 Alt 时，无论按多久都只触发查词，不再重放。Alt 加其他键的组合（如 Alt+Tab）仍正常转发。
- 验证：在 Slack 前台模拟按 Alt 80 ms 和 1.5 s，都只弹出 TouchDict，没有打开 Slack 菜单。

## 2026-12-10 离线英文发音（Supertonic）

- 发布 1.9（tag `1.9`）：离线英文发音（Supertonic 3）、设置页可选音色并能下载语音包、选中文字后的朗读按钮、托盘菜单只在右键弹出。语音包不随 git 发布：在设置页点“下载”，或运行 `tools\fetch-tts.ps1`。

- 需求：用户的精简系统没有、也装不了 Windows 本地 TTS；要求只读英文、体积小、CPU/内存占用低、音质高（44.1 kHz）、可选音色。
- 选型：sherpa-onnx v2.0.4 上 15 个英文模型实测（单线程，CPU）。用户在对比页里选定 **Supertonic int8 (2026-03)**：44.1 kHz，模型约 92 MB，10 个音色。常驻时读一个单词约 0.15 s，读 7.5 s 长的句子约 0.5 s，首次加载约 0.4 s。默认音色 sid 0。按估算音高，sid 0–4 为女声、5–9 为男声（上游未给出音色名单）。
- 实现：
  - `src/local_tts.rs`：运行时用 `LoadLibraryExW` 加载程序目录 `tts\sherpa-onnx-c-api.dll`，通过 C API 调用；结构体布局已用 ctypes 和 Rust 单测双重核对（456/104 字节）。
  - `src/speech.rs`：英文的查词发音、卡片发音、划词朗读都优先走离线语音。长文本分段、边合成边播放（`PlaySoundW` 内存播放）。中文文本或离线语音失败时，走原来的 SAPI/在线发音。闲置 10 分钟卸载模型。
  - 设置页新增“离线英文发音”开关和“音色 + 试听”，状态分为正常、加载中、关闭、缺失、失败。配置字段为 `localSpeechEnabled` / `localVoice`。
- 部署：引擎和模型（约 115 MB）放在 `artifacts\tts\`，不进 git，用 `tools\fetch-tts.ps1` 下载。MT 版静态链接 CRT，不需要 VC++ 运行库。
- 坑：
  - Git 自带的 GNU tar 不能处理 `C:` 路径和 bz2，要用 `%SystemRoot%\System32\tar.exe`。
  - sherpa-onnx v2.0 起不再自带 espeak-ng，Piper/Kitten/Kokoro 需要另带 `lexicon-en-us.txt`；Supertonic 不需要。
  - sherpa 用窄字符路径打开文件，安装目录含中文时改用 8.3 短路径。
  - 本机 Python 的 numpy 与 3.13 不匹配，无法导入。
  - 首次单测时出现过一次“文件不存在”（文件刚复制完，疑似杀毒软件占用），之后无法复现。加载失败会回退，保存设置或点“试听”会重试。
- **改用 Supertonic 3 int8 (2026-05)**。用户反馈划词读 “talk down on you” 经常不全。日志显示取词完整（16 字符），问题在 2026-03 模型本身：它的生成带随机性，短语经常在开头或中间生成 0–1.4 s 的空白并吞词（“break down” 一次完全无声）。加步数、换音色、加标点、调语速都无效。
  - Supertonic 3 实测稳定：“talk down on you” 连续 6 次有声部分都在 675–800 ms。
  - 代价：模型 92→138 MB，下载约 155 MB；峰值内存约 265 MB；短语/单词合成约 0.36 s，长句约 1.3 s；加载约 0.47 s。
  - 音色顺序不变（按音高估算，0–4 女、5–9 男）。
  - 模型目录改名为 `tts\supertonic3`（`local_tts::MODEL_FOLDER`），旧版语音包会被视为未安装，不会被误用。
  - `local_tts` 单测加入该短语的漏读回归检查。
- 托盘：左键不再弹出菜单，只有右键弹出；左键双击仍然打开主窗口（tray-icon 的 `with_menu_on_left_click(false)`）。
- 朗读按钮：点击后进入“等待”状态，保持显示，不自动隐藏，也不响应重复点击，直到声音开始播放才消失；取词失败或请求结束却没出声时同样消失。
  - `Speech::new` 新增 `started(id)` 回调，在离线、在线、SAPI 三条路径开始出声时调用；另用一个 Drop 守卫保证请求结束时一定回调一次。
  - 离线语音的第一段改为最多约 120 个字符（尽量在句子或逗号处断开），缩短长句开始出声前的等待。
- 设置页新增“语音包”一行，显示模型位置（软件目录下的 `tts`）、“下载（约 113 MB）”和“打开文件夹”两个按钮，以及下载进度和失败重试。
  - `src/tts_download.rs`：后台线程从 GitHub 下载两个压缩包，走系统代理。用纯 Rust 的 `bzip2` 和 `tar` 只解出需要的 10 个文件，不依赖系统 `tar.exe`。
  - 下载先写到 `tts.partial`，全部完成后再改名为 `tts`。第一次失败时等 10 秒重试一次（应对防火墙首次拦截，os error 10013）。完成后立即可用，无需重启。
  - `cargo test tts_download -- --ignored` 实测：下载、解压、合成共 12.5 秒。EXE 增大约 92 KB。
  - 只保留一个音色几乎省不了：10 个音色共用同一套 91 MB 的 onnx 模型，`voice.bin` 只有 0.5 MB。
- 验证：`cargo test local_tts -- --ignored` 通过（需在测试 exe 旁放 `tts`）；Release 编译通过并覆盖 `artifacts\TouchDict.exe`。实际朗读和设置页交互待用户试用。

## 2026-10-07 主窗口 WebView2

- 用户指出主窗口整体比例不对，要求沿用其指定字号。以此前确认的词语 30 pt、正文 12 pt 为基准统一比例：输入、历史行、主要按钮和卡片标题为 12 pt；搜索框缩为 54px，历史行 42px，操作按钮 44px；同步收紧侧栏、卡片内边距和圆角。保留 Figma 结构及配色，移除窗口宽度断点中的字号变化，只调整空间。字号快捷键、默认值及业务逻辑未改；未运行测试，覆盖同一路径 EXE。

- 按用户指定的 pic/TouchDict_Figma_Assets 调整主窗口：顶部通栏蓝框圆角搜索及框内查询按钮、302px 设计基准历史栏和浅蓝选中行、白色结果面板、浅蓝释义卡、紫色例句标题及翻译分隔线；底部左侧发音/固顶，右侧重试。按钮 SVG 图标使用对应独立切片的路径；字号控制放在右上角，保留已有 30/12 pt 默认和全部动作。小窗口下逐级收紧间距、侧栏和按钮尺寸，长内容继续滚动。同步内容高度测量计入面板上下边距与留白。未运行测试或启动程序，交付同一路径 EXE 供用户查看。

- 用户反馈白屏。最新日志显示 NavigationCompleted success=true 和 main page ready，排除页面未加载。对用户正在运行的进程进行只读 HWND 层级/尺寸检查，发现 Walk 客户区 Composite 位于 Chrome_WidgetWin_0 之前，二者覆盖相同区域且为同级窗口；Walk 客户区遮挡页面。将 WebView2 宿主改为 MainWindow.AsContainerBase().Handle()，使其成为客户区内部子窗口，并监听客户区 SizeChanged 更新边界。未启动应用或运行测试，重新编译交给用户验证。

- 后续用户日志明确显示指定系统 Runtime 加载成功，但 NavigationStarting 的 URI 未通过 about:blank 判定，程序主动取消主页面（WebErrorStatus=14），随后 30 秒超时。改为依据宿主发起的 NavigateToString 授权首次内嵌页面加载，不再将导航事件 URI 与文档最终 Source 混用；ready 后继续禁止跳转。未运行测试或启动程序，重新编译覆盖同一个 EXE。

- 用户后续反馈“WebView2 主窗口页面加载失败”。修正仅允许一次 about:blank 导航的初始化竞争；初始化完成前允许本地空白页导航，读取 NavigationCompleted 的具体 WebErrorStatus，区分取消导航（14）与实际加载错误。新增运行时目录、页面导航状态及 ready 日志；用户提供的 msedgewebview2.exe 所在目录明确传给加载器，优先采用系统已安装的新版本目录。重新编译覆盖原 EXE；未运行测试，待用户验证。

- 用户反馈双击托盘打开主窗口后闪退。静态追踪显示 MainWindow.Show 触发布局，而迁移后未给 Walk 客户区 Composite 设置 Layout；FormBase.startLayout 调用 CreateLayoutItemsForContainer，最终 ContainerBase.CreateLayoutItem 解引用空 layout。补上外壳 VBoxLayout，网页仍由 WebView2 渲染。GUI EXE 的运行时崩溃输出同时写入 touchdict.log，后续 panic 不再丢失堆栈。按用户要求不启动程序或运行测试，重新编译覆盖同一个 EXE，待用户复验。

- 主窗口客户区改用系统已安装的 Edge WebView2 Runtime，保留 Go 查询服务和 Walk/Win32 窗口外壳。HTML/CSS/JavaScript 内嵌 EXE，页面不依赖网络或 CDN，不下载或捆绑另一份浏览器运行时。
- 已确认用户给出的系统目录包含 msedgewebview2.exe；使用官方 loader 自动发现已安装版本，避免写死 153.0.4234.32 后在系统更新时失效。
- 保留输入/Enter 查询、拼写候选、词性释义例句翻译、朗读、重试、例句复制、固顶、历史选择/删除/清空/CSV 导出、字号快捷键和浮窗字号同步、窗口高度记忆、关闭隐藏与托盘重新打开。
- 界面采用顶部搜索、左侧历史、右侧结果卡片和独立滚动区；加载、错误、空状态和复制反馈单独展示。原生 CSV 保存对话框和清空确认仍然保留。
- 异步初始化期间保存最新状态，页面 ready 后统一恢复。查询文本作为普通文字渲染，白名单消息桥接原生操作；切换历史和模型时防止旧查询结果覆盖当前内容。
- 使用小型本地 COM 封装和依赖的嵌入加载器管理初始化/事件/关闭，避免上游 Chromium 初始化实现的阻塞消息循环及 log.Fatal。独立只读代码审查发现两处事件 vtable 索引错误，按接口定义修正。
- 已通过 Go EXE 编译（退出码 0）、JavaScript 语法检查和差异空白检查。覆盖 D:\Dev\TouchDict\artifacts\TouchDict.exe；未运行测试、未启动应用，完整交互及实际外观待用户试用。

## 2026-09-29

- 已确认完整需求、架构和实施计划。
- 环境：Windows amd64，Go 1.26.3。
- 决策：采用 Go + 原生 Windows 控件；三指轻点由 Windows 映射为鼠标中键，另提供 `Ctrl+Alt+D`。
- 安全：Gemini 密钥不写入源码或日志；设置保存时使用当前 Windows 用户的 DPAPI。
- 用户明确要求不运行测试；仅执行格式化和编译。
- 当前目录不是 Git 仓库，因此不能提交或推送。
- 已完成：DPAPI 配置、托盘生命周期、中键/快捷键触发、剪贴板取词与恢复、Gemini 结构化查询、美式 SAPI 朗读、状态浮窗、设置页和独立预览模式。
- 编译审查修复：适配 Walk/Go-OLE 实际 API；使用剪贴板序号识别“选区文本恰好等于旧剪贴板”的情况；按触发来源应用启用设置；把当前选区状态更新封送回 UI 线程。
- 已知限制：当前版本通过复制选区跨应用取词。未实现 UI Automation 上下文扩展，因此无法可靠读取未选中的整句；Gemini 会根据用户实际选中的单词或短语解释含义。
- 用户启动截图显示 `TTM_ADDTOOL failed`。根因是 Walk 依赖 Common Controls v6，但首版 EXE 未嵌入 Windows manifest；已添加应用清单资源，声明 Common Controls v6 与 Per-Monitor DPI。
- 用户反馈 hover 单词后三指轻点无反应。根因是旧流程只复制已有选区；修复为先尝试现有选区，失败后自动双击鼠标下单词再复制，并在启用三指模式时消费中键事件以避免浏览器自动滚动。
- 快捷键取词会等待 Ctrl/Alt 释放再复制，避免 `Ctrl+Alt+C` 取代预期的 `Ctrl+C`。
- 使用 imagegen 生成蓝色词典触控图标，源文件为 `assets/touchdict.png`，并生成 `assets/touchdict.ico` 嵌入 EXE/托盘。
- 用户的 Windows 三指轻点映射为左 Alt：新增对系统注入的独立左 Alt 短按监听，组合键及物理 Alt 不触发，防止干扰正常菜单快捷键。
- Gemini 诊断：该密钥的 models 列表包含固定 2.5 模型，但实际 generateContent 返回 404；官方别名 `gemini-flash-lite-latest` 实测成功。已迁移默认/旧配置并在请求前回退。
- 浮窗位移：结果状态改变会触发布局更新；现锁定 440×300 尺寸及首次显示锚点，取消强制抢焦点。
- 托盘图标改为从嵌入资源组 ID 2 显式加载，不再使用可能受缓存影响的 `IconApplication()`。
- Chrome hover 取词仍提示无单词：左 Alt 路径改为直接进入 hover 模式，使用 `SendInput` 原子发送双击、等待 Chromium 完成选区后再复制；其他触发仍优先保留已有多词选区。
- 用户设备的触控板左 Alt 事件未带 injected 标志，故放宽为任意独立短按左 Alt；组合键仍不触发。
- 浮窗边界改为 `MonitorFromPoint + GetMonitorInfo` 获取鼠标所在显示器工作区，使用像素坐标在单词附近放置并保持 12px 边距，支持副屏和负坐标。
- 发音无反馈根因是 go-ole 将 COM 的正常 `S_FALSE` 返回包装为 error；现接受该状态并平衡释放，SAPI 失败时在浮窗状态栏显示具体提示。
- 连续反馈显示 Walk 隐藏主窗口同时承担弹窗在双屏/DPI 下不可靠：显示改为 Win32 `SetWindowPos(HWND_TOPMOST)`，使用 `WS_EX_TOOLWINDOW|WS_EX_NOACTIVATE`，结果更新不再重设坐标。
- `Ctrl+Alt+D` 新增独立 `RegisterHotKey` 消息线程，保留键盘钩子作为注册失败回退。
- 发音后端替换为隐藏 Windows PowerShell 进程调用系统 `SAPI.SpVoice`；文本经 Base64 传递，避免命令注入，每次朗读会停止上一进程。
- 按用户要求完全移除鼠标中键钩子与取词入口，避免和浏览器自动滚动等常用功能冲突；三指映射左 Alt 为主触发，`Ctrl+Alt+D` 仅作兜底。

## 2026-09-30

- 新增常驻但默认隐藏的桌面主窗口：顶部输入查询，左侧显示共享历史，右侧展示与划词卡片相同的结果字段。
- 托盘菜单新增“打开主窗口”，双击托盘图标也会显示同一个窗口实例；关闭主窗口仅隐藏，程序仍驻留托盘。
- 主窗口和划词卡片通过共享查询协调层使用同一 Gemini 客户端行为，并按入口独立取消过期请求。
- Gemini 结构化响应扩展为释义或拼写候选两种状态；主窗口候选词可点击后立即查询，候选本身不写入历史。
- 现有 `touchdict_cache.json` 原地扩展为共享结果集，兼容旧条目，继续限制为最近 500 条；点击历史不重新联网。
- 设置新增默认选中的“开机自动启动”，使用当前用户 `HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Run`，无需管理员权限；旧设置缺失字段时迁移为启用。
- 遵守用户要求未运行自动测试或手动 UI/网络测试；仅执行格式化、静态编译和固定路径 EXE 构建。
- 待用户验证：主窗口布局与 Enter 查询、拼写候选链接、历史实时刷新、托盘双击、登录后仅驻留托盘，以及设置开关的注册表效果。
- 根据主窗口截图定位历史栏位移根因：历史项拼接中文释义后触发 ListBox 横向滚动，选中不同长度项目会改变横向滚动位置。现改为固定 210 宽度、仅显示英文查询并将超过 25 个字符的内容省略，避免横向滚动。
- 主窗口右侧结果默认字号提高到 120%；支持 `Ctrl++`、`Ctrl+=`、`Ctrl+-` 在 80%–200% 间按 10% 调整，并把比例保存到现有用户设置供下次启动恢复。
- 按设计稿重排主窗口：增加图标与品牌标题、整行搜索区、可拖动左右分栏、结果区右上角字号按钮，以及底部居中的朗读/固顶操作；固顶按钮可切换主窗口置顶状态。
- 点击历史记录现只显示已保存的结果，不再更新最近使用顺序或改变左侧列表位置；新查询和划词结果仍按原规则进入历史。
- 用户截图确认 Walk `HSplitter` 会接管子控件宽度并忽略历史列表的最大宽度，导致左栏被扩展到约 590 像素。已移除可伸缩 Splitter，历史栏改为固定 210 像素，中间使用不可拖动分隔线，右侧结果区独占全部剩余宽度。

## 2026-10-06 Gemini 503 排查

- 日志确认连续 503 和 18 秒超时。使用现有密钥直接调用 models 列表成功，排除该诊断环境下的密钥失效和完全断网。
- 相同结构化查词请求对比：gemini-flash-lite-latest 在 25 秒后超时；gemini-3.1-flash-lite 在约 4.6 秒返回 HTTP 200 和完整 appeal 释义。定位为当前别名模型的生成服务异常，无法确定 Google 内部具体故障原因。
- 默认模型、旧配置迁移、请求前的旧模型映射及设置列表统一改为已实测可用的 gemini-3.1-flash-lite。无需用户手动改设置，不增加重试功能。

## 2026-10-06 免费模型说明与快速切换

- 核对 Gemini 官方价格、限额、计费与模型资料，新增 docs/Gemini免费模型与额度说明.md，并复制到 artifacts 供用户阅读。项目实际 RPM/TPM/RPD 需登录 AI Studio 查看，不用历史公共数字冒充当前额度。
- 设置与托盘共享 10 个兼容词典 JSON 的免费层级文本模型。音频、向量、专用机器人模型在文档单列；2.5 访问限制明确说明。
- 托盘新增模型快速切换子菜单，父项显示当前模型，选中项带勾。先持久化再修改当前配置，失败时恢复勾选；两处设置入口保存后同步菜单。
- 移除对主动选择的 2.5 模型的强制替换；保留原不稳定 flash-lite-latest 别名迁移。快速切换保存时保留字体字段。
- 查询在 UI 线程创建客户端快照再异步请求，避免模型切换改变正在启动的请求。历史与缓存仍共享，切换不删除记录。
- 按用户要求不运行测试；仅静态审查、格式化及同一路径 EXE 构建。

## 2026-10-06 主窗口高度记忆

- 主窗口默认高度改为 1200 像素。用户拖动边框调整结束后，将正常窗口高度保存到现有 settings.json 的 mainWindowHeight；重启加载恢复，旧配置缺失字段使用新默认值。
- 最大化、最小化以及内容自动撑高不写入用户高度偏好。设置页面保存、模型快速切换继续保留这个字段。
- 按用户要求未运行测试，仅格式化、静态审查并覆盖同一个 artifacts/TouchDict.exe。

## 2026-10-06 Windows 兼容缩放下的实际高度

- 只读诊断：当前主窗口物理尺寸 1800×840，旧保存高度 560；当前用户的 TouchDict EXE 兼容性标记为 ~ DPIUNAWARE，导致原生坐标被 Windows 按 150% 位图缩放。截图中的 1800 是宽度。
- 保留用户兼容性设置与现有宽度/字体，通过 LogicalToPhysicalPointForPerMonitorDPI 映射客户端内部两点，换算程序坐标与屏幕实际高度。
- 默认高度及用户高度偏好改为屏幕实际像素；初始化和内容适配将偏好转回原生坐标，手动调整保存实际高度。
- 新字段 mainWindowHeightPixels 区分单位；不沿用旧版含混的 mainWindowHeight，首次使用修复版恢复默认实际 1200，之后正常记忆。
- 未运行测试；静态审查并重新构建覆盖同一个 EXE。


### Context capture and main window sizing

- Capture the surrounding sentence using a cloned UI Automation text range, without changing the selection. Carry Context through lookup, history and retries.
- Show the source sentence above the definition and highlight the selected query using text nodes. Manual main-window searches clear the context and hide this card.
- Default main window width is 1800 screen pixels with the existing 1200-pixel height preference and compatibility scaling conversion. Results scroll inside the right panel instead of growing the window to fit content.
- Built the same artifacts/TouchDict.exe; no tests or UI launches performed. Sentence capture depends on the source app exposing a UI Automation text pattern.


### WebView2 lookup popup

- Replaced native popup content with embedded HTML/CSS/JS using the existing system-runtime Edge wrapper and the main window shared stylesheet. Both windows show the part of speech as a pale-blue rounded badge at body size.
- Kept native placement, pinning, outside-click dismissal, no-activation display and double-click term editing. Routed speech, copy, retry and edits through queued host messages. Sentence context and selected-word highlighting are shown in the popup.
- DOM measures content height; native sizing is capped to the monitor work area, with overflowing results scrolling above the action footer. Initialization errors retain a native fallback label and diagnostics.
- Compiled the same artifacts/TouchDict.exe. No tests or GUI launch performed, per user preference.


### History sense labels

- History rows show the query, a part-of-speech badge and full Chinese meaning, making contextual senses distinguishable. DOM signatures include the displayed definition fields.
- Saved results use separate IDs for different parts of speech or meanings within the same query/context. Identical senses reuse their existing ID and count, including legacy records. Cache lookup selects the most recent sense for the exact query/context. Existing overwritten senses cannot be recovered.
- No tests run; compiled the existing artifacts/TouchDict.exe for user verification.


### History alignment and contextual capture corrections

- Keep query, POS badge and meaning on one history row; truncate overflow. Share main-panel footer margins, divider position and 44px button height.
- Capture the trigger pointer before potentially slow UI Automation work. Cap popup height to the available space below the selected text, using internal scrolling instead of pushing the top edge far above the word.
- Read UI Automation from both the pointer and focused-element ancestor chains, validate selected ranges, and fall back to source text-node names. Use UTF-8 output, preserve bounds while trying another context source, and record capture path/failure and context length. Missing context is explicitly shown in the result.
- Both model prompts explicitly use sentence evidence to decide POS/meaning. No tests or GUI runs; built the same executable for user verification.


### Context reader startup failure

- User runtime log showed context reader exit status 1 and context_chars=0. Assembly inspection confirmed loading UIAutomationClient/UIAutomationTypes alone does not resolve System.Windows.Point. Explicitly load WindowsBase before constructing the pointer.
- Preserve subprocess stderr in diagnostics, and log context character count at both main and popup query submission (including retry). This distinguishes capture failure from loss between capture and request.
- Verified WindowsBase resolves System.Windows.Point by assembly inspection; no tests or source-app UI runs performed. Rebuilt the same EXE.

## 2026-10-07 — Release 1.4

- 发布 WebView2 主窗口与查词卡片、本地 GGUF 模型支持及模型切换界面。
- 原句读取改用独立的原生 UI Automation 进程，修复 Windows 日志确认的 .NET GetText 访问冲突。
- 统一界面边缘留白，调整屏幕边角定位及卡片高度限制，去除重复留白造成的滚动条。
- 删除固定词义示例，增加词条和例句关联检查，按提示词版本停用旧查询缓存并保留历史。
- Windows x64 EXE 编译通过；用户要求不运行测试，释义准确率由用户试用确认。

## 2026-12-09 — 选中朗读（未发布，待用户验证）

- 新增 Ctrl + Alt + S：朗读任意软件中当前选中的文字（中英文均可，最多 2000 字），只用 Windows 系统语音（SAPI），含中文时自动切换中文语音。
- 新增跨软件悬浮朗读按钮：低级鼠标钩子检测“从 I 形文本光标开始的拖选或双击”，在选区末尾右下方显示 30px 圆形按钮（白底蓝色喇叭，悬停蓝底白色），点击即朗读；5 秒无操作、点击别处、滚轮、按键时自动隐藏。
- 按钮是不抢焦点的分层窗口（WS_EX_NOACTIVATE + UpdateLayeredWindow 逐像素抗锯齿），源软件保持焦点与选区，所以 UIA 取不到选区时仍可回退 Ctrl+C。
- 设置页新增“朗读设置”两个开关（默认开启），托盘“监听取词”关闭时两者同时停用。
- 坑：windows crate 0.61 未导出 WM_MOUSELEAVE，match 中写常量名会变成通配绑定（只有 unreachable 警告），需自定义 0x02A3。
- 已知限制：不使用系统 I 形光标的软件不会显示悬浮按钮，这类软件可用快捷键；拖动窗口标题栏不会误触发。
- 验证：release 编译通过、后台启动正常且日志无钩子/窗口错误；未做跨软件 GUI 实测，待用户验证。