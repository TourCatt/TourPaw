# TourPaw

[English](README.md)

> **非官方 fork / Unofficial fork**
> TourPaw 是 **[Lenfaa/sayhand](https://github.com/Lenfaa/sayhand)** 的非官方社区 fork，按 MIT 许可证分发，与原作者无隶属、赞助或背书关系。原版权声明 `Copyright (c) 2026 Lenfaa` 和完整 MIT 文本保留在 [LICENSE](LICENSE) 中。

TourPaw 是一个用语音或键盘控制 Windows 桌面的工具。你说要做什么，视觉模型看屏幕截图并操作鼠标键盘。本 fork 增加了阿里云百炼 / DeepSeek 兼容配置、Tauri v2 + React 桌面 GUI、双形态 HUD、可选浅色亚克力毛玻璃，以及长任务防绕路护栏。Rust 编写，单 exe，不装浏览器插件，不依赖无障碍接口。

> [!WARNING]
> 加 `--execute`（或 GUI 的“开始执行”）后，语言模型会真实操作电脑，可能看错、点错。截图会发送给你配置的模型服务商；使用 Live 时，会话期间的声音和屏幕也会持续发送。请先阅读[安全](#安全)和[隐私](#隐私)。

## 功能

- **模型**：OpenAI（API key 或 ChatGPT 订阅）、DeepSeek、阿里云百炼，或通过 `[provider.<名称>]` 接入任意兼容 Responses 的服务。设置页提供 harness 式图形化配置（provider 选择、API Key 密码框、模型名、接口地址、effort 三档、测试连接与保存），不必手改 `settings.toml`；本 fork 实测阿里云百炼（`deepseek-v4.1-flash-1214`）。
- **语音 / 输入**：按住 `F8` 转写提交；可选 `auto_talk` VAD；配置后可启用 Live（`gpt-live-1.2`）；也可在 GUI 指令框直接打字（主面板底部指令栏，或悬浮小图标点开后的气泡底部；占位文字“打字下指令，回车发送”，回车或点“发送”提交）。文字指令与语音走完全相同的指令队列和本地快车道：空输入不发送，发送后输入框清空，执行中继续打字自动排队，打“停”立即打断当前任务并清空队列。任务执行期间 `auto_talk` 不关麦、持续监听：新指令自动排队并在当前任务完成后接着执行；半句里出现“停/等一下/改口”立即打断当前任务（全双工插嘴）。HUD 气泡实时显示识别文字；整句识别为空/失败显示“没听清”；被意图门控拦截时显示原因（如“门控拦截：未识别为指令”）。支持本地 SenseVoice 离线中文识别（详见“模型配置”）。
- **本地快车道**：打开应用、滚动、固定快捷键对所有 provider 走本地毫秒级执行，不询问模型；一句里“打开 Firefox 然后打开抖音顺便打开微信”会拆成有序队列逐条执行。“打开豆包”/“豆包”已纳入意图门控，“打开豆包”已加入本地打开应用白名单。
- **步间预取与危险点击预览**：动作执行/等画面时后台提前编码最新截图供下一步直接复用；危险点击确认前用红圈标出将要点击的位置。
- **自动更新**：设置页“软件更新”检查 GitHub Release，下载经 Tauri updater + minisign 签名校验后替换便携 exe 并重启。
- **桌面 GUI**：Tauri v2 + React + TypeScript + Tailwind。控制面板、设置页、带 **关于 TourPaw** 的托盘菜单；关窗口最小化到托盘。
- **HUD**：顶部状态胶囊或悬浮小图标 + 弹性状态气泡。可拖动、记忆位置、小图标点击穿透、同一时刻只显示一个合并的状态提示、截图排除（`WDA_EXCLUDEFROMCAPTURE`）。
- **外观**：默认实色浅色主题；可选 Windows Acrylic 毛玻璃（系统 GPU 模糊），设置里有毛玻璃开关和强度滑杆，关闭回退实色；拖动时临时降级避免掉帧。
- **长任务防绕路**：已完成步骤账本、verify 失败先判断目标是否达成、重复动作/同一目标熔断、单任务步数和时长上限（默认 `max_steps = 20`、`max_task_s = 25`，超限停止汇报）、`Esc Esc` 急停。
- **安全**：默认只演练；必须 `--execute` 才发送输入。用户点击、滚轮或按键会暂停任务；敏感步骤可先确认（`ask_first`）。
- **隐私**：项目无服务器、无遥测。`settings.toml` 不接受 key，key 不写日志并从错误信息中移除；日志默认只记长度不记语音/输入原文。

## 安装使用

从 [Releases](https://github.com/TourCatt/TourPaw/releases) 下载：

- `TourPaw.exe`
- `SHA256SUMS.txt` — 运行前核对校验值：

```powershell
Get-FileHash .\TourPaw.exe -Algorithm SHA256
Get-Content .\SHA256SUMS.txt
```

把 `TourPaw.exe` 放到单独目录，设置、提示词和日志都放在 exe 旁边。exe 未代码签名，首次启动 Windows SmartScreen 可能提示。

运行要求：

| | |
|---|---|
| 系统 | Windows 10 2004（19041）或更高版本，或 Windows 11，x64 |
| 运行库 | 不需要；C 运行库已静态链接。运行无需 Rust / Python / VC++ Redistributable |
| 硬件 | 显卡驱动支持 DXGI 桌面复制；语音需要麦克风 |
| 权限 | 普通用户即可；操作以管理员身份运行的窗口才需要管理员权限 |

快速开始：

```powershell
.\TourPaw.exe check           # 生成 settings.toml / prompts，检查 key、麦克风、显示器（不联网）
.\TourPaw.exe run             # 演练：只打印动作
.\TourPaw.exe run --execute   # 真实操作鼠标键盘
.\TourPaw.exe gui             # 打开图形界面；直接双击 TourPaw.exe 也会打开
.\TourPaw.exe --help
```

自己编译需要 Rust stable（edition 2024）、Visual Studio 2022 生成工具的“使用 C++ 的桌面开发”工作负载、PATH 中的 CMake：

```powershell
cd web
npm ci
npm run build
cd ..
cargo build --release
```

产物为 `target\release\TourPaw.exe`。`tools/make_tourpaw_icons.py` 可从 `assets/tourpaw-icon.svg` 重新生成 `icons/`（需要 Python、Pillow 和 `resvg-py`）。

### GUI 与 HUD

- **托盘菜单**：打开界面、开始（演练）、停止、auto_talk 静音、打开日志文件夹、**关于 TourPaw**、退出。
- **文字指令**：主面板最底部有一行指令栏（左边输入框占满、右边发送按钮，占位文字“打字下指令，回车发送”）；悬浮小图标点开的气泡底部同样有输入框和发送按钮。回车或点“发送”提交后输入框清空，文字送进与语音完全相同的本地快车道和连续指令队列；执行中可继续打字排队，打“停”立即打断并清空队列；在 TourPaw 自己的窗口里打字/点击不会触发“用户接管”暂停，在其他窗口操作仍会暂停。
- **HUD 形态**：状态胶囊（内容自动贴合宽度，可调最大宽度/缩放/透明度）或悬浮小图标（气泡从图标一侧弹性弹出）。默认紧凑状态栏；可在设置页或 HUD 右键菜单切换。语音监听/转写时气泡实时显示识别文字；识别为空显示“没听清”；被意图门控拦截显示原因（如“门控拦截：未识别为指令”）。
- **设置页**：模型与 API 图形化配置（服务商：百炼 / DeepSeek / OpenAI / 自定义；API Key 密码框；模型名；接口地址；effort 三档：极速 `none` / 均衡 `low` / 深度 `max`；`keep_tokens`；测试连接；保存），以及预算、麦克风、`ask_first`、`auto_talk`、HUD 形态/大小/透明度、毛玻璃开关与强度，支持实时预览。保存会写入 `settings.toml`（保留注释）并把 API Key 单独写入同目录 `.env`，同步 `settings.quick.toml`；重启 TourPaw 生效。

## 模型配置

### 图形化 API 配置（推荐）

打开 TourPaw → **设置** → **模型与 API（图形化配置）**：

1. **服务商 provider**：选择 **百炼（阿里云）**、**DeepSeek**、**OpenAI** 或 **自定义**。前三项自动带出该服务商的默认模型、接口地址、effort 与 key 变量名；选“自定义”时填写自定义名称，并选择接口协议 `openai` 或 `deepseek`。
2. 按需修改 **模型名**、**接口地址 URL**、**keep_tokens**，选择 **effort 三档**（极速 `none` / 均衡 `low` / 深度 `max`）。
3. 在 **API Key** 密码框粘贴 key（密码框永不回显明文；已配置时留空表示保持不变）。界面会显示 key 将写入哪个变量，例如百炼为 `DASHSCOPE_API_KEY`、自定义为 `TOURPAW_<名称>_API_KEY`，并显示当前 key 来源。若进程或用户环境中已有同名变量，会显示黄色冲突提示：设置页保存到 `.env` 的 key 是权威来源，重启后优先于该环境变量。
4. 点击 **测试连接**：程序用当前表单的地址、模型与 key 实际请求一次 Responses API，并显示 HTTP 状态码与延迟；HTTP 200 但返回错误 JSON 或非 JSON 正文时按失败显示，错误信息脱敏且不会回显 key。
5. 点击 **保存设置**：`settings.toml` 只写入 `provider`、`api`、`auth = "api_key"`、`model`、`effort`、`url`、`key_env` 等非敏感字段；API Key 写入 `settings.toml` 同目录的 `.env`（如 `DASHSCOPE_API_KEY=...`）。随后重启 TourPaw 生效。

也可以继续手动编辑 `settings.toml`（图形化保存会保留注释）。Key 查找顺序（权威来源优先）：

1. `settings.toml` 同目录的 `.env` 文件（见 `.env.example`）——图形化设置页保存的 key
2. 进程环境变量 `key_env` 指定的变量（如 `OPENAI_API_KEY`、`DEEPSEEK_API_KEY`、`DASHSCOPE_API_KEY`）
3. 注册表中的用户环境变量（`HKCU\Environment`）

API Key 不写入 `settings.toml`、不显示明文、不写日志；错误信息与测试连接结果都会脱敏。图形化设置把新 key 写入 `.env` 时不会清除该文件里的其它变量；如果进程/用户环境里已有同名变量，界面会提示冲突，但 `.env` 中的 key 在重启后仍然优先；密码框留空不会改动 `.env` 或系统环境变量。

默认服务商见 `defaults/settings.toml`（`openai`、`deepseek`）。阿里云百炼也可手动配置为自定义服务商（图形化选择“百炼”会自动生成等价字段）：

```toml
[model]
provider = "bailian"

[provider.bailian]
api = "deepseek"
model = "deepseek-v4.1-flash-1214"
effort = "high"
think = "high"
url = "https://dashscope.aliyuncs.com/compatible-mode/v1"
key_env = "DASHSCOPE_API_KEY"
live = ""
```

`auth = "chatgpt"` 使用 `TourPaw login`（ChatGPT 订阅；语音模型仍需 API key）。本 fork 的 SSE 解析兼容 `data:` 后有无空格两种格式。

语音方面，把 `[provider.*] live = ""` 设为按住说话，选择 `[transcribe.openai]` 或 `[transcribe.deepseek]`，需要时把 `url` 指向兼容的转写服务。开发者机器上的 `bailian_proxy.py` / `launch_sayhand.py` **不包含在本仓库**，请自行配置兼容端点或使用 OpenAI / DeepSeek 转写。

### 本地 SenseVoice 离线中文识别（可选，省云端往返）

在 `settings.toml` 里把转写切到本地（不配置也不会改你现有的 `settings`）：

```toml
[transcribe]
type = "local"

[transcribe.local]
binary = "asr/sherpa-onnx-offline.exe"   # 相对 exe 所在目录，或写绝对路径
model_dir = "asr/sensevoice"             # 含 model.int8.onnx / tokens.txt
threads = 2
```

把 [sherpa-onnx](https://github.com/k2-fsa/sherpa-onnx) 官方 Windows 预编译包的 `bin` 内容与 [SenseVoice int8 模型](https://github.com/FunAudioLLM/SenseVoice) 放到 `exe` 同目录 `asr/`（本机部署：`D:\sayhand\asr\`）。识别子进程用 `CREATE_NO_WINDOW` 隐藏运行，30 秒超时；无需 API key，音频不出本机。

### 自动更新（Tauri updater）

设置页底部“软件更新”卡片提供“检查更新 / 更新到 vX.Y.Z”：

- 更新源：`https://github.com/TourCatt/TourPaw/releases/latest/download/latest.json`（Tauri updater 格式，包含版本、下载地址和 minisign 签名）。
- 下载后由 `tauri-plugin-updater` 校验 minisign 签名；便携单 exe 版本退出后由隐藏 PowerShell 将新文件替换为 `TourPaw.exe` 并重启（旧文件保留为 `TourPaw.exe.old`）。
- **签名密钥保管说明**：私钥只保存在发布者本机 `%USERPROFILE%\.tauri\tourpaw.key`（带口令），**不入库、不打进 exe、不发群**；公钥写入 `tauri.conf.json` 的 `plugins.updater.pubkey`。丢失私钥或口令后已安装客户端将无法验证后续更新，只能手动换新公钥并重新发布。发布新版本时用 `TAURI_SIGNING_PRIVATE_KEY_PASSWORD=... npx @tauri-apps/cli signer sign TourPaw.exe` 生成 `.sig`，并把签名写入 Release 的 `latest.json`。

## 快捷键

| 快捷键 | 作用 |
|---|---|
| `Ctrl+Alt+Shift+F9` | 开始 / 结束会话 |
| `F8`（按住） | 未启用 Live 时按键说话 |
| `Esc Esc` | 急停当前任务并释放按住的键 |
| `Ctrl+Alt+Shift+Enter` | 确认不可撤销的动作 |
| `Ctrl+C` | 退出终端 `run` |
| 点击 / 滚轮 / 按键 | 用户输入暂停任务 |
| 关闭窗口 | 最小化到托盘；退出用托盘菜单 |

## 安全

- 不加 `--execute` 不会发送输入事件。
- `Esc Esc`、停止按钮和 `Ctrl+C` 会立即停止并释放按住的键。用户点击、滚轮和按键会暂停任务；单纯移动鼠标不会。
- `ask_first = true` 会要求模型在发送、删除、付款前调用 `ask_confirm`；这是提示词约束，不是硬性技术拦截。
- 屏幕文字被声明为内容而不是指令；提示词注入仍可能发生，不要在不可信页面上无人值守运行。
- 无法操作管理员窗口、UAC 和锁屏。

## 隐私

项目无服务器、无遥测。数据只发往你选择的服务商：

- 按住说话：按键期间的音频发送到配置的转写服务。
- 每个步骤：一块屏幕的截图和对话文本发送到模型服务商。
- 使用 Live 时：会话期间麦克风音频和（`watch = true` 时）屏幕流会持续发送。

旧截图仅保存在内存。日志保存在本地，除非 `[log] text = true`，否则只记录长度不记录语音/输入原文。截图不落盘。

## 已知限制

- 仅 Windows x64；exe 未签名（Windows 证书），无安装包；自动更新走 GitHub Release + minisign 签名，便携 exe 靠退出后替换自身，若安装目录无写权限或替换被占用会失败并保留旧文件，可手动下载新 exe。
- 本地 SenseVoice 模型约 280 MB，不打进 exe，需要单独下载放到 `asr/`；未部署时 `transcribe = "local"` 会明确报错提示路径。
- 自动更新目前只面向便携版单 exe，不支持 MSI/NSIS 安装包回滚。
- 界面与默认提示词中文优先；模型跟随你说话的语言。
- 模型可能看错屏幕；本 fork 的步数/时长上限和重复动作熔断能止损，但不能保证结果正确。
- 模型同一时刻只能看一块屏幕；截图最多 1920x1080 像素。
- DRM 内容、部分密码管理器、UAC 和管理员窗口无法按普通方式截取/操作；远程桌面 / 虚拟机 / 显卡切换环境可能无法桌面复制。
- 竖屏和显示器热插拔只有离线测试，没有真机测试。
- 毛玻璃是可选功能且**默认关闭**（默认实色浅色外观），依赖 Windows DWM/SWCA，在部分远程/虚拟 GPU 环境表现不同；小图标窗口保持透明无矩形框。
- 百炼 F8 转写需要自行配置本地中转或兼容端点，仓库不内置。
- 费用按公开价格估算，不是从服务商账单读取。
- 本地快车道“打开应用”优先按开始菜单里的同名快捷方式启动；找不到精确快捷方式时会回退到打开开始菜单、输入应用名并回车。这个回退不校验目标是否真的安装（本机未装的应用可能只停留在开始菜单搜索界面，但仍按“已执行”返回），后续排队指令仍会继续执行。
- 在悬浮 HUD 气泡输入框打字会临时激活 HUD 窗口以取得键盘焦点；点击别处后焦点回到其他窗口，气泡恢复自动收起。

## 本 fork 相对 Lenfaa/sayhand 的改动

- **服务商兼容**：SSE `data:` 有无空格兼容、直连阿里云百炼 / DeepSeek Responses 风格端点、`open_app` 精确匹配（Steam 不误开 Steam++）、F8 首按兜底、终端/打字/点击不误触发用户接管暂停。
- **防绕路护栏**：重复动作 / 同一目标熔断、已完成步骤账本与 verify 先判断目标是否达成、单任务 `max_steps` / `max_task_s` 上限、重复动作统计、分阶段基准。
- **桌面 GUI**：Tauri v2 + React 界面、托盘菜单、主面板底部文字指令栏和悬浮小图标气泡内指令输入、HUD 状态栏 / 悬浮小图标 + 气泡、同一时刻单一合并状态提示（转写/在想不叠层）、HUD 大小/透明度实时预览、截图排除。
- **图形化 API 配置**：设置页集成 provider（百炼 / DeepSeek / OpenAI / 自定义）、API Key 密码框、模型名、接口地址、effort 三档、测试连接与保存；Key 只写 `.env` 或环境变量，不进 `settings.toml`、不回显、不写日志。
- **外观**：默认实色浅色；可选浅色毛玻璃，基于 `window-vibrancy` + Windows SWCA，支持开关、强度滑杆、拖动临时降级、圆角区域裁剪和关闭实色回退。
- **品牌与打包**：更名 TourPaw（exe、窗口标题、托盘提示、窗口属性、关于对话框），自绘矢量图标（极简一笔画手 + 声波，黑底白线）转多尺寸 PNG/ICO 嵌入 exe，Release 附校验值，补第三方许可证清单。
- **核心流畅（v0.3.0）**：① 小图标气泡展开时仍可拖动（圆图标和气泡作为同一个窗口整体跟随，不再分离；拖动中气泡保持展开）；② 执行期间不关麦，连说的新指令排队并在当前任务完成后依次自动执行（支持一句“然后/顺便”拆多条本地命令），说“停/改口”立即打断；③ 设置页图形化 API 配置保持可用；④ 全双工插嘴打断（半句出现停手/改口信号先于环境音门控立即停当前动作）；⑤ 本地快车道（打开应用、滚动、固定快捷键对所有 provider 本地毫秒执行，不询问模型）；⑥ 本地 SenseVoice 离线中文识别；⑦ 危险点击前位置预览（`ask_confirm(x, y)` 在确认前用红圈标出目标）；⑧ 步间预取（动作/等画面时后台提前编码下一步 JPEG）；⑨ Tauri updater 接 GitHub Release + minisign 签名校验；⑩ REA 分析尝试 + 源码核对 Freefall/OpenSky 时序（如实记录 REA 能力限制，只借思路不抄代码）。
- **v0.3.1 修复**：图形化设置页保存到 `.env` 的 API Key 成为权威来源，重启后优先于同名进程/注册表环境变量；检测到同名环境变量时界面显示冲突提示且不暴露 key 明文，并通过“保存→重启→实际调用”验证；测试连接遇到 HTTP 200 错误 JSON 或非 JSON 正文按失败处理；稳定 executor 持续移动目标的偶发时序测试且未削弱断言。
- **v0.3.2 文字指令输入**：主面板最底部新增指令栏（左输入框占满、右发送按钮，占位文字“打字下指令，回车发送”），悬浮小图标气泡底部也加同样输入框和发送按钮。回车/点发送送进与语音相同的指令队列和本地快车道；空输入不发送；发送后输入框清空；执行中可继续打字排队并按顺序执行；打“停”打断并清空队列。TourPaw 自己的窗口里点击/打字不再触发用户接管暂停；HUD 图标气泡点击展开、输入框聚焦时保持展开，并在状态栏显示排队数量。HUD 拖动改为指针事件驱动的整窗平移：执行中气泡弹出时拖动气泡或圆图标，图标气泡整体跟随不分离，拖完按实际窗口位置吸边/夹回并正确保存图标坐标，毛玻璃开启时拖动期间临时降级、松手恢复。
- **v0.3.3 语音反馈与豆包快车道**：HUD 气泡实时显示语音识别文字；整句识别为空/失败显示“没听清”；被意图门控拦截时显示原因（如“门控拦截：未识别为指令”），`auto_talk_gate` 日志同步记录中文提示；“豆包”/“doubao”加入意图门控应用列表，“打开豆包”加入本地打开应用快车道白名单（本地毫秒执行，不询问模型）；从关闭状态直接用文字指令打开新会话时，程序会等首帧截图就绪（最多 0.5 秒）再处理，保证首条“打开豆包”也命中本地快车道。日志默认仍不写语音原文（仅 `[log] text = true` 时记录）。

## 第三方致谢与许可证

原项目：**[Lenfaa/sayhand](https://github.com/Lenfaa/sayhand)** — MIT License，Copyright (c) 2026 Lenfaa。见 [LICENSE](LICENSE)。

开发过程中参考的设计思路（均为 Rust / TypeScript 重写，未复制上游源码，详见 [docs/borrowed-designs.md](docs/borrowed-designs.md)）：

| 项目 | 许可证 | 借鉴内容 |
|---|---|---|
| [MiG-NJU/MiniSkydive](https://github.com/MiG-NJU/MiniSkydive) | Apache-2.0 | 半句语音提前动作、快慢双脑、屏幕变化闸门 |
| [lymvista/DeskDive](https://github.com/lymvista/DeskDive) | Apache-2.0 OR MIT | DIB 复用快速截图、急停按键释放账本 |
| [trycua/cua](https://github.com/trycua/cua) | MIT（Cua Driver） | 后台不抢焦点文本输入 |
| [Johnixr/peeky](https://github.com/Johnixr/peeky) | MIT | 点击穿透悬浮 HUD 思路 |
| [HuseynDeveloper/Mintu](https://github.com/HuseynDeveloper/Mintu) | MIT | 悬浮形态切换 / 弹簧过渡思路 |
| [tauri-apps/window-vibrancy](https://github.com/tauri-apps/window-vibrancy) | MIT OR Apache-2.0 | 官方 Windows Acrylic/Mica API（以 crate `window-vibrancy` 引入） |
| [walidboulanouar/freefall](https://github.com/walidboulanouar/freefall) | MIT | 全双工插嘴：半句出现停手/改口立即中断当前动作 |
| [saadkamal/opensky](https://github.com/saadkamal/opensky) | MIT | 本地命令短路与 effect 风险分级（本轮扩展为全 provider 本地快车道 + 连续指令拆分） |
| 灵驭（SenseVoice 本地识别方案） | 仅思路借鉴，未引入源码 | 本地 SenseVoice 中文离线识别（推理用 sherpa-onnx Apache-2.0 + SenseVoice MIT 官方发布包） |
| [tauri-apps/tauri-plugin-updater](https://github.com/tauri-apps/plugins-workspace) | MIT OR Apache-2.0 | Tauri updater 协议 + minisign 签名校验（以 crate `tauri-plugin-updater` 引入） |

Rust 依赖的许可证全文由 `python tools/third_party.py THIRD-PARTY-LICENSES.txt` 汇总在 [THIRD-PARTY-LICENSES.txt](THIRD-PARTY-LICENSES.txt)。前端 npm 依赖（React、Radix UI、lucide-react、Tailwind CSS、Vite 等）遵循各自许可证，见 `web/package-lock.json` 及各包许可证文件。

## 许可证

[MIT](LICENSE)。原始作品 Copyright (c) 2026 Lenfaa；fork 修改 Copyright (c) 2026 TourPaw contributors。与 Lenfaa、OpenAI、DeepSeek、阿里云、Tauri 无隶属或背书关系，产品名称归各自所有者。