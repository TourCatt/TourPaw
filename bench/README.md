# sayhand 百炼体验基准

固定基准，每个阶段改动前/后都用同一组任务复测，汇报必须给改前/改后对照。

- 调用真实百炼 `deepseek-v4.1-flash-1214`（`effort=max`, `think=max`），配置见 `bench/settings.toml`（不含任何 Key，Key 仍从 `DASHSCOPE_API_KEY` 读取）。
- 运行在现有 `testdata/sim/*.json` 模拟桌面上（`sayhand run --sim ... --say ... --once ...`），只操作模拟桌面，不动真实鼠标键盘，属于演练/仿真模式。
- 每个任务在独立临时目录里跑，提示词用二进制内嵌的 `defaults/prompts/deepseek`（与桌面 `prompts/bailian` 同内容）。

## 指标定义

| 指标 | 定义 |
|---|---|
| 成功率 | 最终 sim 状态 == 任务 `expect_final`，且（如有）`expect_step_contains` 出现，且模型返回 `done` |
| 首个动作延迟 | `said` 事件到第一个真实动作 `call`（排除 done/wait/look_closer 等非动作）的毫秒差 |
| 整任务耗时 | `said` 到第一个带 `done` 的 `answered` 事件的毫秒差；没完成则到进程结束 |
| 重复动作次数 | 同一 `step.action` 在之前已有一次 `Done` 成功后再次执行的次数（不把失败后的重试算进去） |
| 误触发次数 | 本地门控对 `bench/ambient.txt`（15 条环境闲聊/视频台词）放行条数；阶段 2 前没有文本门控，按 15/15 计。另有 `bench/instructions.txt` 真指令不被误杀、以及 wake 模式的单测 |
| 估算花费 | 日志 `exit.usd` 汇总（USD） |

## 用法

```powershell
# 在仓库根目录
python bench/run.py --label stage0-baseline
# 每个阶段改完后，与基线对照并生成 markdown：
python bench/run.py --label stage1 --compare bench/results/stage0-baseline.json
```

结果写入 `bench/results/<label>.json` 和 `.md`；原始日志在 `bench/runs/`（已 gitignore）。

## 任务集

见 `tasks.json`：3 个短任务（打开记事本/计算器/Chrome）、1 个看屏点击（聊天窗口点发送）、2 个中等任务（记事本输入文字、Chrome 打开日历）、1 个长任务（记事本输入文字后打开计算器）。共 7 个固定任务。