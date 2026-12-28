# 开源项目借鉴清单与许可证核对（2026-12-27）

本文件记录 TourPaw（基于 Lenfaa/sayhand 的非官方 fork）在“现成项目借鉴”阶段实际阅读过的项目、许可证核对结果、借鉴的**设计思路**，以及明确不采用的部分。
本轮实现均为 Rust / TypeScript 重新编写，没有复制任何上游源码；因此不引入第三方源码声明，但在此保留出处与许可证信息。

| 项目 | 许可证（核对来源：GitHub API `/repos/{owner}/{repo}` 与仓库 LICENSE 文件） | 借鉴的设计 | 明确不搬的部分 |
|---|---|---|---|
| [MiG-NJU/MiniSkydive](https://github.com/MiG-NJU/MiniSkydive) | Apache-2.0 | 半句语音提前动作白名单；快慢双脑（快模型 `effort=none` 只做可逆动作，慢模型完整规划并验收）；屏幕变化闸门（0.6 s 间隔、变化 >3% 才触发） | Python 运行时/环境、全天候屏幕历史落盘、让慢模型跑 bash |
| [lymvista/DeskDive](https://github.com/lymvista/DeskDive) | Apache-2.0 OR MIT（仓库同时含 `LICENSE-APACHE` 与 `LICENSE-MIT`，GitHub API 标为 Apache-2.0） | 快速截图：按线程设置 Per-Monitor-V2 DPI 感知、复用 DIB 段、`BitBlt(SRCCOPY|CAPTUREBLT)` + `GdiFlush`；急停：集中记录已按下按键并在停止信号到来时第一时间逆序释放 | 不给 DeskDive 代理协议/MCP/守护进程结构；不复制其 WinRT/WGC 封装 |
| [saadkamal/opensky](https://github.com/saadkamal/opensky) | MIT | 本地命令短路：固定短语表（打开已知应用、滚动、常见快捷键/导航）直接执行，不截图不调模型；仅在上一条本地滚动成功后 15 s 内接受“再滚动一点”；含否定/复合句时不走短路 | Electron/JS 外壳、模型工作流/录制、平台驱动层 |
| [trycua/cua](https://github.com/trycua/cua)（Cua Driver） | MIT（仓库 `LICENSE.md`；`libs/cua-driver/README.md` 声明默认 Driver 为 MIT；感知扩展另议且未使用） | 后台不抢焦点输入：向目标窗口焦点子控件 `PostMessageW(WM_CHAR/WM_KEYDOWN/WM_KEYUP)` 输入文本；对 XAML/WinUI/UWP 等不接收 posted 消息的目标回退前台输入；操作前后保持用户原前台窗口 | 不引入 Cua Driver、UIA 服务、感知扩展（其 OmniParser 为 AGPL，不安装不引用）、坐标路由内核注入 |
| [Johnixr/peeky](https://github.com/Johnixr/peeky) | MIT | 点击穿透思路（对照了 `src-tauri/src/hit.rs` 的轮询命中测试）与透明悬浮窗配置；仅用于复核已完成的 HUD 穿透实现 | 未复制源码；保留自研的分层窗口 + `WS_EX_TRANSPARENT` 方案 |
| [HuseynDeveloper/Mintu](https://github.com/HuseynDeveloper/Mintu) | MIT | 灵动岛/自由形态切换与弹簧过渡的产品思路；仅用于复核已完成的 HUD 双形态（透明状态栏 / 小图标） | 未复制 Swift/TS 源码与组件 |
| [tauri-apps/window-vibrancy](https://github.com/tauri-apps/window-vibrancy) | MIT OR Apache-2.0 | 官方 Windows Acrylic/Mica API（作为 Rust 依赖 `window-vibrancy` 使用；主面板 Acrylic 开关与圆角区域裁剪） | 未复制其源码到本仓库；通过 crates.io 版本 `0.8.1` 依赖 |
| [walidboulanouar/freefall](https://github.com/walidboulanouar/freefall) | MIT（`LICENSE`，Copyright (c) 2026 Freefall contributors；本地核对提交 `9c899c04`） | 全双工插嘴：自动监听半句（partial）出现停手/改口信号时，不等整句到达就立即取消当前动作并释放按键；流式 partial/final 分段与“用户开口即 barge-in”的时序 | Python 运行时、音频流实现与其依赖；不复制源码 |
| 灵驭（本地 SenseVoice 离线中文识别方案） | 仅借鉴公开方案思路；未引入灵驭源码；SenseVoice 推理使用 [k2-fsa/sherpa-onnx](https://github.com/k2-fsa/sherpa-onnx)（Apache-2.0）与 [FunAudioLLM/SenseVoice](https://github.com/FunAudioLLM/SenseVoice)（MIT）官方发布包 | 在本地用 sherpa-onnx 离线运行 SenseVoice 中文识别（`[transcribe] type = "local"`），省掉云端转写往返；识别进程隐藏窗口、超时保护、单飞 partial | 不搬灵驭客户端代码/运行时；模型文件不打进 exe，由用户按 README 下载或指向 `asr/` 目录 |
| [tauri-apps/tauri-plugin-updater](https://github.com/tauri-apps/plugins-workspace) | MIT OR Apache-2.0（作为 Rust 依赖 `tauri-plugin-updater = "2"` 使用） | Tauri updater 协议：GitHub Release `latest.json` + minisign 签名校验；便携单 exe 下载校验后退出替换并重启 | 未复制源码；通过 crates.io 依赖 |

## 逐项对应关系

1. **本地命令短路**（`src/fastpath.rs`、`src/agent.rs`）← opensky `app/commands.js` 的 `local()` / `LocalCommands`：整句固定指令走本地白名单，滚动支持“再滚动一点”上下文；未识别、复合、否定句交回模型。
2. **后台不抢焦点输入**（`src/input.rs`、`src/executor.rs`）← Cua Driver `platform-windows/src/input/keyboard.rs`：对经典 Win32 文本控件用 `PostMessageW(WM_CHAR)`，失败/不支持的窗口自动回退 `SendInput`。
3. **快速截图与急停**（`src/capture.rs`、`src/input.rs`、`src/input_hook.rs`）← DeskDive `src/desktop/win32/gdi.rs` 与 `src/desktop/win32/input.rs`：复用 DIB 的 GDI 回退抓帧；全局追踪按下的键/按钮，Esc Esc / 停止按钮触发时先逆序释放再中断 generation。
4. **半句快通道与快慢双脑**（`src/early.rs`、`src/agent.rs`、`src/push_to_talk.rs`、`src/transcriber.rs`）← MiniSkydive `actions/parser.py` 的 early whitelist、`agent/runtime.py` 的 `submit_partial_speech` / fast burst + slow verify：半句先过门控，再走确定性可逆白名单或快脑（`effort=none`，只允许 `open_app`）；整句到达后由配置档位（默认 `max`）的慢脑带着“已完成步骤账本”验收和续做。
5. **屏幕变化闸门**（`src/frame.rs` 的 `changed_share` / `gate_due`、`src/agent.rs` 的 `wait_for_screen` / `on_tick`、`[flow]` 的 `screen_gate` / `gate_ms` / `gate_change`）← MiniSkydive `api/skydive_session.py` 的 0.6 s / 3% screen watch：等待画面时忽略 <3% 的小改动，变化达到 3% 且画面静止后在 600 ms 闸门间隔内唤醒下一步，长时间无变化时仍按 `wait_screen_s` 兜底询问；不保存历史帧到磁盘。
6. **HUD 悬浮与点击穿透**（`src/gui.rs`、`web/src/components/Hud.tsx`）← peeky / Mintu 的产品思路；实现为自研的透明分层窗口 + `WS_EX_TRANSPARENT` 与 Tauri 前端弹性动画。
7. **桌面端毛玻璃**（`src/gui.rs`、`web/src/index.css`）← 官方 `window-vibrancy` crate（MIT OR Apache-2.0）+ Windows SWCA Acrylic；主面板圆角裁剪，HUD 保持透明分层并实时抓取桌面背景模糊，避免矩形框。
8. **全双工插嘴打断**（`src/phrases.rs` 的 `barge_in`、`src/agent.rs` 的 `on_partial` / `stop_task`）← Freefall `src/freefall/live/agent.py`、`audio/utterance.py`、`act/interrupt.py`：自动监听半句一出现“停/等一下/别动/改口”等信号（先于环境音门控判断，避免被当闲聊丢掉），立刻清空排队并中断当前动作；普通新指令仍走整句队列。
9. **本地快车道去 provider 门控 + 连续指令拆分**（`src/fastpath.rs` 的 `split_local`、`src/push_to_talk.rs` 的 `on_auto_said`、`src/agent.rs` 的 `try_local_fast` / `launch_early_local`）← OpenSky `app/commands.js` 本地短路与 effect 风险分级：打开应用、滚动、固定快捷键对所有 provider 走本地毫秒级执行，不询问模型；一句里“然后/顺便/接着/并且”连接的多条纯本地命令拆成有序队列逐条执行。
10. **点击前位置预览**（`src/action.rs` 的 `ask_confirm(x, y)`、`src/agent.rs` 的 `start_confirm`）← DeskDive 的效果确认/风险预览思路：危险点击需要确认时，模型填目标坐标，确认前先在屏幕上用红色圆圈标出将要点击的位置，确认或取消后清除。
11. **步间预取**（`src/vision.rs` 的 `ShotCache::prefetch` / `Vision::prefetch`、`src/agent.rs` 的 `on_tick`）← 自研：动作执行或等待画面变化时，后台线程每 120 ms 把最新帧按请求尺寸提前编码进 JPEG 缓存，下一步请求命中同一帧时直接复用，省掉请求前的同步编码延迟。
12. **本地 SenseVoice 中文识别**（`src/config.rs` 的 `transcribe = "local"`、`src/transcriber.rs` 的 `run_sensevoice`）← 灵驭的本地离线识别思路；调用官方 sherpa-onnx 预编译 `sherpa-onnx-offline.exe` 与 SenseVoice int8 模型，`CREATE_NO_WINDOW` 隐藏子进程、30 秒超时、partial 单飞防抖。
13. **自动更新**（`src/gui.rs` 的 `check_update` / `install_update`、`web/src/components/SettingsPage.tsx` 更新卡片、`tauri.conf.json` 的 `plugins.updater`）← 官方 `tauri-plugin-updater`（MIT OR Apache-2.0）：GitHub Release `latest.json` 检查更新，下载时校验 minisign 签名；便携单 exe 退出后替换并重启，旧文件保留为 `TourPaw.exe.old`。

## REA 时序分析证据（2026-12-28）

- 按用户要求尝试用本机 REA CLI（`rea@6.8.0`）分析参考实现：
  - `rea analyze-javascript-application <refs>/opensky/opensky-main --json`：返回 `capability_unavailable`（REA Windows 原生自检在临时目录 probe 上被 DACL 拒绝访问），仅产出 `partial_observation` 清单/图摘要（`opensky-rea.json`，6.6 MB）；未得到可执行时序图。
  - `rea analyze <refs>/freefall --format json`：成功产出目录清单/JS 测试资产索引（`freefall-rea.json`，1.0 MB），但 REA 的 JavaScript 应用分析器不解析 Freefall 的 Python 原生打断逻辑。
- 因此时序结论以直接阅读上游源码核对（Freefall：`src/freefall/live/agent.py` 的 speech activity → barge-in 取消工具执行、`audio/utterance.py` 的 partial/final 分段、`act/interrupt.py` 的中断事件；OpenSky：`app/commands.js` 本地命令与 effect 风险确认）。**只借思路，没有复制任何上游代码**；上述 REA 产物保留在本地工作目录（未纳入公开仓库）。
- 许可证核对：Freefall `LICENSE` 为 MIT；OpenSky `LICENSE` 为 MIT；DeskDive 同时含 `LICENSE-APACHE` 与 `LICENSE-MIT`（Apache-2.0 OR MIT）；sherpa-onnx 为 Apache-2.0，SenseVoice 模型为 MIT。