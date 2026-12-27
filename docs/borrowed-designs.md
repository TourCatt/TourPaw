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

## 逐项对应关系

1. **本地命令短路**（`src/fastpath.rs`、`src/agent.rs`）← opensky `app/commands.js` 的 `local()` / `LocalCommands`：整句固定指令走本地白名单，滚动支持“再滚动一点”上下文；未识别、复合、否定句交回模型。
2. **后台不抢焦点输入**（`src/input.rs`、`src/executor.rs`）← Cua Driver `platform-windows/src/input/keyboard.rs`：对经典 Win32 文本控件用 `PostMessageW(WM_CHAR)`，失败/不支持的窗口自动回退 `SendInput`。
3. **快速截图与急停**（`src/capture.rs`、`src/input.rs`、`src/input_hook.rs`）← DeskDive `src/desktop/win32/gdi.rs` 与 `src/desktop/win32/input.rs`：复用 DIB 的 GDI 回退抓帧；全局追踪按下的键/按钮，Esc Esc / 停止按钮触发时先逆序释放再中断 generation。
4. **半句快通道与快慢双脑**（`src/early.rs`、`src/agent.rs`、`src/push_to_talk.rs`、`src/transcriber.rs`）← MiniSkydive `actions/parser.py` 的 early whitelist、`agent/runtime.py` 的 `submit_partial_speech` / fast burst + slow verify：半句先过门控，再走确定性可逆白名单或快脑（`effort=none`，只允许 `open_app`）；整句到达后由配置档位（默认 `max`）的慢脑带着“已完成步骤账本”验收和续做。
5. **屏幕变化闸门**（`src/frame.rs` 的 `changed_share` / `gate_due`、`src/agent.rs` 的 `wait_for_screen` / `on_tick`、`[flow]` 的 `screen_gate` / `gate_ms` / `gate_change`）← MiniSkydive `api/skydive_session.py` 的 0.6 s / 3% screen watch：等待画面时忽略 <3% 的小改动，变化达到 3% 且画面静止后在 600 ms 闸门间隔内唤醒下一步，长时间无变化时仍按 `wait_screen_s` 兜底询问；不保存历史帧到磁盘。
6. **HUD 悬浮与点击穿透**（`src/gui.rs`、`web/src/components/Hud.tsx`）← peeky / Mintu 的产品思路；实现为自研的透明分层窗口 + `WS_EX_TRANSPARENT` 与 Tauri 前端弹性动画。
7. **桌面端毛玻璃**（`src/gui.rs`、`web/src/index.css`）← 官方 `window-vibrancy` crate（MIT OR Apache-2.0）+ Windows SWCA Acrylic；主面板圆角裁剪，HUD 保持透明分层并实时抓取桌面背景模糊，避免矩形框。