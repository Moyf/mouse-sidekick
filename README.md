# TinyHand Windows

**安全默认：不隐藏系统指针。** 若主动开启隐藏，设置打开、暂停、渲染失败或窗口不可见时会恢复系统指针；关闭置顶时也不隐藏。启动先显示系统指针，再确认有效小手帧，避免两者同时消失。

## 安装

从 [GitHub Releases](https://github.com/Moyf/tinyhand-windows/releases) 下载 Windows 10/11 x64 版本：

- `*-x64-Setup.exe`：按当前用户安装。从开始菜单启动 TinyHand Windows，也可在 Windows「已安装的应用」中卸载。
- `*-x64-Portable.zip`：完整解压后双击 `tinyhand-windows.exe`，无需安装。便携版同样将设置与导入素材存到当前用户的 `%LOCALAPPDATA%\TinyHandWindows`。

安装包和程序均未签名，Windows 可能显示 SmartScreen 提示。安装目录与便携 ZIP 都包含 `LICENSE`、上游 `LICENSE-TinyHand` 和依赖许可 `THIRD-PARTY-NOTICES.html`。卸载保留用户设置和已导入的素材。每次常规 [Actions 构建](https://github.com/Moyf/tinyhand-windows/actions/workflows/windows-packages.yml) 的 Artifacts 也可下载安装包与便携 ZIP。

## 0.7 新增

- **更多图片格式**：自定义贴图除 PNG 外，支持 JPG / BMP / GIF / WEBP / ICO / TIFF / TGA（≤8192×8192、20 MB）；导入时统一裁边、缩至 512px 高并以 PNG 副本入库，不透明图片也接受。
- **更多音频格式**：自定义音效除 WAV 外，支持 MP3 / FLAC / OGG(Vorbis) / M4A(AAC) / AIFF（≤10 秒、20 MB），按内容探测解码；多声道自动下混为立体声。
- **自定义杆子升级**：贴图杆子可复用 36 款内置小手的原版杆子纹理，也可选纯色杆并自定颜色；纹理杆支持颜色染色（白色 = 原色）。
- **自定义贴图跟随旋转**（可选）：像默认指针一样，贴图的 连接点→热点 轴线对齐 屏底握点→鼠标 方向摆动，旋转时手部 2× 超采样。
- **物理晃动**（可选）：移动后贴图绕杆子连接点做阻尼弹簧摆动，晃动几下后回正；方向与幅度来自真实鼠标速度。
- 带杆自定义贴图的杆根随 grip 平滑移动（与内置小手一致），不再固定在屏幕宽度 70% 处。

## 0.6 入口

- **设置实时预览**：打开设置时小手继续渲染，修改样式 / 大小 / 阴影即时生效；小手渲染在设置窗口**之上**（穿透属性不影响设置操作），系统鼠标同时显示，关闭设置后恢复你选择的置顶状态。指针页**修改自动保存生效**（防抖约 300ms），不需要点应用。
- **强力置顶可选**：默认关闭。需要盖过右键菜单 / 任务栏时，在 Settings → Pointer 或托盘菜单开启 "Aggressive re-top"（每 100ms 重顶）。
- **全屏自动暂停**：检测到无边框全屏前台应用（游戏、F11 浏览器）时，自动隐藏小手与工具栏并恢复系统鼠标；退出全屏自动恢复。有标题栏的最大化窗口不会误触发。
- **工具栏 Pointer 按钮直接弹样式菜单**，选择更快；托盘缩略图画廊保留。
- **自定义贴图管理**：右键缩略图可重命名（列表与文件同步改名）；文件缺失的记录启动时自动清理，删除入口对缺失文件同样有效。
- **中英双语**：首次启动跟随系统 UI 语言；托盘 Language 子菜单或 Settings → System 可即时切换，无需重启。
- **软件图标**：EXE / 任务栏显示小手图标（16–256px，`--export-icon` 从默认款小手生成）。
- **杆子更细**：截面收窄至原 72%（绕中心线收缩，衔接点不动），更接近原版 TinyHand。

## 0.5 入口

Pointer 页提供阴影开关、强度 0–70%、柔化 1–12px、抬起距离 0–20px；Original-inspired defaults 恢复推荐值（26% / 8px / 12px），Apply 保存。按下时距离和柔化收紧。参数参考原版变化规律，不是 macOS 逐像素复刻。

Styles 中右键自定义图片缩略图可编辑或删除；删除确认后仅将导入副本移入回收站。System 页正文可滚动，快捷键输入框自适应宽度。托盘右键已精简，完整选项统一进入 Settings。

Settings、Styles 与自定义热点编辑器已改用 **egui / eframe**，统一深色侧栏界面。UI 使用 OpenGL（Glow）绘制，只有打开设置时才启动独立子进程；小手仍走原有 CPU + Win32，关闭设置后 UI 进程退出。打开设置时暂停点击拦截并恢复光标，避免影响编辑；软件退出会先恢复光标，再关闭 UI。

样式网格可直接点击选择；勾选 Favorites only 后拖拽缩略图排序。Pointer / Sounds / System 页分别使用 Apply 保存编辑，Custom assets 页 Save 保存热点和连接点。

- 点击工具栏样式名：**缩略图分页面板**。右键工具栏 / 托盘 Favorites：收藏面板；先选收藏，再重新打开，用 Move favorite left / Right 排序。
- **Settings**：独立窗口，调整大小、音量、阴影、置顶、鼠标和工具栏。Apply 即时保存。
- **Edit custom pointer**：选中导入图片，点预览或填百分比设置热点和杆子连接点，可开启杆子（纯色或复用内置杆子纹理，颜色可调）；贴图默认直立，可选跟随瞄准旋转、移动后物理晃动。不是自动切手腕的制作器。
- **Delete current custom pointer**：确认后将导入副本移入回收站，原文件不动；内置图片不能删除。
- **自定义快捷键 / 自启动 / 重置**：设置里编辑组合键，至少一个修饰键，冲突时拒绝并恢复旧注册。自启动默认关闭；重置保留导入素材，关闭隐藏鼠标。

投影改为局部动态模糊，按下时靠近收紧、松开时恢复；配合原有按压缩放／回弹，不是逐像素复刻 macOS 阴影。锁屏／休眠自动停止拦截、恢复光标，不自动重开演示。

新开的设置／编辑窗按所在显示器 DPI 缩放，显示变化刷新布局；混合 DPI 跨屏、独占全屏仍需人工验收，安全桌面不承诺覆盖。默认快捷键文字未全部动态替换，以设置页为准。

复用 [nilbuild/tinyhand](https://github.com/nilbuild/tinyhand) 的 Lavender 素材和指向算法，用 Rust + Win32 实现原生透明置顶小手。不是官方 Windows 版本。

## 用法

从开始菜单运行，或双击便携版 `tinyhand-windows.exe`。后台运行，任务栏通知区域有紫色小手图标（可能收在折叠菜单里）。左键图标切换显示，右键打开菜单。

| 操作 | 效果 |
| --- | --- |
| 移动鼠标 | 小手指向鼠标，杆子从当前显示器底部伸出 |
| 底部工具栏 `<` / `>` | 切换 36 款手及激光点，点击样式名称打开菜单 |
| 右键托盘 → Pointer style | 直接选择样式 |
| 按住 Alt | 临时放行点击，显示系统鼠标；松开恢复 |
| 快速双击 Shift | 切换点击拦截 / 穿透；Shift 输入文字不触发 |
| 点击 / 按住 | 小手回弹 / 按压；默认正常操作下面的应用 |
| Ctrl + Alt + H | 开启 / 隐藏小手 |
| Ctrl + Alt + B | 切换演示拦截模式（拦截左、右、中键点击） |
| Ctrl + Alt + S | 开关敲击音效（默认 Thock，音量 30%） |
| Ctrl + Alt + C | 开关隐藏系统鼠标（默认关闭） |
| Ctrl + Alt + T | 显示 / 隐藏底部工具栏，小手保持显示；也可右键托盘切换 Show toolbar |
| Ctrl + Alt + Esc | 恢复鼠标、隐藏小手并关闭拦截，仅小手显示时占用此快捷键；单独 Esc 不拦截 |
| Ctrl + Alt + Q | 退出 |

工具栏采用紧凑深色原生绘制：指针缩略图 / 名称直接打开 Styles；星号收藏当前样式；L / R 分别选择左右键音效；音量按钮直接打开音量列表；Settings 打开完整设置菜单。短横线只隐藏工具栏，Hide 隐藏整个指针。

右键托盘可从 15 款音效和导入的音频中选择，通过 Volume 菜单调节 0–100% 音量。右键默认 Inherit left，可选另一个音效。只调整本程序采样幅度，不修改系统总音量。

## 自定义、收藏与配置

**Always on top**：始终置顶默认开启，托盘或 Settings 菜单可关闭；仅影响小手／激光窗口，工具栏仍置顶。该选择自动保存。**Aggressive re-top**（每 100ms 不抢焦点地重新提升层级，尽量覆盖普通右键菜单与任务栏）默认关闭，开启“始终置顶”时才显示；不是系统级独占层，UAC / 锁屏安全桌面仍无法覆盖，与其他不断提升层级的悬浮工具也不能保证优先。

- **Import custom pointer image**：导入 PNG / JPG / BMP / GIF / WEBP / ICO / TIFF / TGA（最大 8192×8192、20 MB），作为独立贴图跟随鼠标，不要求有杆子。透明边距自动裁切并缩至 512px 高；不透明图片以原样矩形显示。
- **Import custom sound audio**：导入 WAV / MP3 / FLAC / OGG / M4A / AIFF（最多 10 秒、20 MB），按文件内容探测格式，多声道自动下混；自动出现在左右键音效列表。
- **Favorites**：收藏当前指针，菜单快速切换；星号直接收藏 / 取消收藏。
- **Pointer size / Hand shadow**：大小为屏幕高度 8–20%，阴影是局部轻量偏移阴影，不是原版完整抬起阴影动画。
- **配置目录**：`%LOCALAPPDATA%\TinyHandWindows\settings.json`，导入素材复制到 `custom/`。样式、收藏、左右键音效、音量、大小、阴影、音效开关、鼠标隐藏与工具栏开关自动保存；演示拦截状态不保存，重启默认穿透。

小手隐藏、Ctrl + Alt + Esc、退出时恢复系统鼠标；鼠标移到任务栏、工具栏或打开托盘菜单时也临时恢复，这些区域点击不被拦截。没有画线和自动更新。窗口不抢焦点。安全桌面 / 独占全屏不保证支持；高权限应用上的输入行为需要另行验证。

## 鼠标恢复保护

Windows 的跨应用隐藏通过临时替换系统标准光标实现，不写注册表、不持久更改光标方案。独立 helper 进程保存原光标副本，主程序退出或崩溃（管道 EOF）后恢复。运行期间会看到两个同名进程，这是预期行为。自定义应用自行绘制的光标不保证隐藏。

如果主程序和恢复进程同时被强制结束，可运行以下命令重新加载你配置的 Windows 光标方案：

```powershell
.\tinyhand-windows.exe --restore-cursor
```

系统光标替换在当前桌面全局生效，不建议与其他改光标工具同时使用。

## 开发

Windows 10/11，Rust（版本见 `rust-toolchain.toml`，使用 MSVC 工具链，需 C++ Build Tools）。

```powershell
cargo test --locked --target x86_64-pc-windows-msvc
cargo run --release --locked --target x86_64-pc-windows-msvc
```

PNG 内嵌在 EXE 中，运行不需要额外资源。`--self-test` 检查素材测量、渲染以及 Win32 透明窗口上传后退出。
`--smoke-test` 显示小手并运行输入钩子、快捷键和计时器 2 秒后自动退出；不切换拦截模式、不模拟点击。
`--export-icon` 用默认款小手重新生成 `assets/app.ico`（7 档尺寸）；build.rs 生成素材目录并把图标经 winres 嵌入 EXE——**不要覆盖 build.rs 的 catalog 生成逻辑**。

## 依赖

- `windows-sys`：透明分层窗口、全局快捷键、低级鼠标钩子、多屏 DPI。
- `tiny-skia`：512px 素材缓存，仅手部 2× 超采样；杆子恢复各样式的原 PNG 纹理并裁去透明列；自定义贴图旋转时同样 2× 超采样。
- `hound`：输出 16-bit PCM WAV（PlaySoundW 只接受 WAV），为本程序生成低音量缓存。
- `symphonia`：按内容探测解码 WAV / MP3 / FLAC / OGG(Vorbis) / M4A(AAC) / AIFF 音效。
- `image`：解码自定义贴图（PNG / JPG / BMP / GIF / WEBP / ICO / TIFF / TGA），导入时归一化。
- `png`：解码内嵌素材。

性能基准命令：`tinyhand-windows.exe --benchmark`。当前仍是 CPU 渲染，输入与音效已使用独立线程。

## 许可证与来源

Windows 移植采用 [MIT](LICENSE)。36 款小手 PNG、15 款 `tap_*.wav` 和部分几何算法来自 [nilbuild/tinyhand 的 `da98f98` 提交](https://github.com/nilbuild/tinyhand/commit/da98f98d529971297487b0ec6ef07dc549555686)。上游许可与 Kamran Ahmed 的署名保存在 [LICENSE-TinyHand](LICENSE-TinyHand)；分发时保留该声明。应用图标从上游 Lavender 手部素材生成。
