<p align="center">
  <img src="docs/assets/skillroster-hero.png" width="100%" alt="SkillRoster：一个能力库，为每个 Agent 配好合适的 Skills。Library 分别呈现 Codex、Claude Code、Pi 的精选 Roster，其余能力仍可按需查找；变更先预览，执行后可撤销。">
</p>

<p align="center">
  <strong>中文</strong> · <a href="README.en.md">English</a>
</p>

<h1 align="center">装了 200 个 Skill，Agent 也只带常用的。</h1>

<p align="center">
  常用配进 <strong>Core</strong>，低频留作 <strong>On-demand</strong>，用时本地查找。<br>
  一条命令体检，看清默认暴露的数量和元数据体积。<br>
  <strong>整理先预览，确认后执行，凭 Receipt 可撤销。</strong>
</p>

<p align="center">
  <a href="https://github.com/tt-a1i/skillroster/releases/latest"><img alt="最新版本" src="https://img.shields.io/github/v/release/tt-a1i/skillroster?style=flat-square&color=4ADE80"></a>
  <a href="https://github.com/tt-a1i/skillroster/actions/workflows/ci.yml"><img alt="CI 状态" src="https://img.shields.io/github/actions/workflow/status/tt-a1i/skillroster/ci.yml?branch=main&style=flat-square&label=CI"></a>
  <a href="https://github.com/tt-a1i/homebrew-skillroster"><img alt="Homebrew Tap" src="https://img.shields.io/badge/Homebrew-tap-FBB040?style=flat-square&logo=homebrew&logoColor=111111"></a>
  <a href="https://www.rust-lang.org"><img alt="Rust 1.85 或更高版本" src="https://img.shields.io/badge/Rust-1.85%2B-000000?style=flat-square&logo=rust"></a>
  <a href="LICENSE"><img alt="Apache 2.0 许可证" src="https://img.shields.io/badge/License-Apache--2.0-60A5FA?style=flat-square"></a>
</p>

<p align="center">
  <a href="#30-秒开始">立即开始</a> ·
  <a href="#什么时候用-skillroster">使用场景</a> ·
  <a href="#一眼看懂治理结果">实际效果</a> ·
  <a href="docs/installation.md">安装指南</a>
</p>

## 什么时候用 SkillRoster

你同时用着几个编程 Agent，Skill 越装越多：同一个能力分散在几个目录，同名文件不一定是同一版本，偶尔才用的能力也挂在默认列表里。SkillRoster 先把本地事实查清楚，让 Agent 提出一份你能判断、能撤销的整理方案。

| 你的场景 | 可以这样告诉 Agent | 你会得到什么 |
| --- | --- | --- |
| **几个 Agent，Skills 散得到处都是** | “查查哪些重复了、链接坏了、同名但版本不同。” | 带路径和证据的清单，先看清楚再决定保留哪份。 |
| **默认能力太多，想精简又怕丢能力** | “帮我挑出 Codex 常用的 Skills，其余保留为按需查找。” | 按 Agent 规划的 Roster，以及整理前后的暴露变化，供你确认。 |
| **想整理目录，又怕改坏现有环境** | “先告诉我会改哪些地方，以及怎么撤销。” | 变更前的完整 Plan、执行后的验证凭据 Receipt，以及有边界的 Undo。 |

**一个 Library，各自的 Roster。** Library 是已知 Skills 的逻辑全集，Roster 是某个 Agent 可见的精选视图；原始文件可以留在原处。宣传图中的能力搭配仅作示意，不代表 Codex、Claude Code 或 Pi 必须承担特定任务。

如果只用一个 Agent、少量 Skills，原生列表已经清楚，可以保持现状。SkillRoster 更适合跨 Agent 整理、比较版本和需要撤销的变更。没有使用记录不等于没用；按名称补入的 Core 项也不代表更适合你，需要结合接下来的工作审阅。

普通任务可以直接使用已有能力；需要专门的 Skill 时再查找。查不到合适的可选 Skill，不必因此中断任务。Claude 的本地暴露统计会区分手动调用、关闭和仅显示名称等状态；它不等于运行中会话的完整目录或 token 消耗。[统计范围与验证](docs/practical-governance.md)

## 30 秒开始

CLI 装好后，一条命令看结果；想通过 Bootstrap 接入 Agent，再运行一步初始化：

```bash
skillroster check
skillroster init --agent codex
```

`check` 只读：需要时自动扫描，随后显示核心指标、前三项诊断和下一步。
`init` 在终端展示完整安装或升级影响，按 Enter 确认、Esc 取消；成功后给出
Receipt、撤销入口和可复制给 Agent 的一句话。只检查时无需初始化。

v1.10.0 可通过 `brew install tt-a1i/skillroster/skillroster` 或
[Release/Cargo/Windows](docs/installation.md) 安装。

也可以选用本地只读 MCP，无需向各 Agent 的默认目录安装 Bootstrap：

```bash
claude mcp add --transport stdio skillroster -- skillroster mcp
codex mcp add skillroster -- skillroster mcp
```

连接后可以说：

> 使用 SkillRoster 检查我的 Skills。常用的保留在 Core，低频的按需查找；先展示方案，等我确认再修改。

MCP 提供检索和诊断；修改仍走 CLI 的 Plan、确认、Apply、Receipt。
[npx 包装方案与 Cursor 配置](docs/installation.md#optional-local-stdio-mcp)
也已提供，可使用 `npx skillroster check`。npm 当前版本为 v1.9.1。v1.10.0 的 npm 包待发布。
已有用户可先用 `setup --check --json` 检查 Bootstrap 版本。

### v1.10.0 新功能

`skillroster find --project . --hint "review a Pull Request on GitHub" --load -- "审查 Pull Request"` 可在任务中同时检索用户 Skill 和当前项目的 `.agents/skills`、`.claude/skills`。MCP 调用 `find_skill` 时传入 `project_root` 即可切换项目。结果标明来源，同名不同内容需要显式选择。项目查询复用用户快照。外部工具安装或升级 Skill 后，`check` 和 `inspect_skills` 会对比最近两份可比快照，显示变更和默认暴露数。

`check` 会点名最多三组同名分叉或精确重复，`inspect_skills`
也会返回 `group_review`。用 `report --finding ID` 查看 Agent、入口路径和可选
Placement。需要对比原文时加 `--diff LEFT RIGHT`。对可治理的精确重复组，
用 `plan --finding ID --keep-placement PLACEMENT_ID` 预览保留哪个原件。

`check` 也会点名一对共享路由词、且列在同一个本地 Agent 中的 Skill。
运行显示的 `skillroster report --routing-overlap REPORT_ID 1`，即可同时查看
双方的描述、声明触发词、可见性、磁盘 frontmatter 字节和已观测使用阶段。
`check --json` 和 MCP `inspect_skills` 返回最多三对；这些证据供人工检查。

## 一眼看懂治理结果

在同一份确定性的 120-Skill 清单上，公开 CLI 验收会实际执行 Scan、Report、Plan、
Apply 和 Undo，而不是加载预先写好的结果：

| 受控场景 | 默认暴露 | 重复 Placement | 可验证恢复 |
| --- | ---: | ---: | --- |
| 未治理 | 200 | 80 | 无 |
| 谨慎人工治理 | 64 | 10 | 无 Receipt |
| SkillRoster Apply 后 | **36** | **0** | Receipt 验证；Undo 按字节恢复 Agent tree（200 / 80） |

这说明 SkillRoster 能在保留 On-demand 检索的同时减少默认暴露、消除这份清单中的重复
Placement，并把变更限制在可验证、可撤销的 Receipt 内。完整的三臂过程（包含谨慎人工
治理对照）见[可重复验收记录](docs/acceptance.md#executed-three-arm-value-comparison)。

这些数字来自受控清单；不代表实际 token、人工成本或任务质量收益。
新增的暴露体积是本地磁盘实测 UTF-8 字节数，未知项单列，不换算为运行态 token。

另有一份[真实环境的历史只读记录](docs/acceptance/release-v1.8.28-candidate.md)：252 个独立 Skills、892 个安装位置。那次会话覆盖不完整；没有观察到使用记录，不代表某个 Skill 没有用。

## 工作原理

```mermaid
flowchart LR
    P[用户] --> A[AI Agent]
    A --> B[skillroster 引导 Skill]
    B --> C[Rust CLI]
    C --> S[Snapshot + Evidence]
    S --> F[Findings]
    F --> L[不可变 Plan]
    L -->|一次确认| R[Apply + Receipt]
    R -. 有边界的 Undo .-> C
    C --> D[(本地 Library)]
    D --> V[每个 Agent 的 Roster]
```

整个模型建立在三个概念上：

| 概念 | 含义 |
| --- | --- |
| **Library** | SkillRoster 已知的全部本地 Skill，是一份逻辑集合。 |
| **Roster** | 暴露给某个 Agent 的精选视图，不是 Library 的又一份副本。 |
| **On-demand Skill** | 不占用默认暴露，但仍可在本地检索并精确加载的有效 Skill。 |

主要调用者是 Agent。语义判断交给模型；身份识别、文件系统边界、持久化、校验和变更
执行交给 CLI。

<details>
<summary>Agent 集成：展开查看 CLI 主流程</summary>

```bash
# 观察
skillroster scan --summary --json
skillroster report --findings --limit 20 --json

# 检索并完整加载一份经过指纹校验的 Skill
skillroster find --hint "review a Pull Request on GitHub" --load --limit 1 --json -- "审查这个 Pull Request"

# 预览为已检测 Agent 安装引导 Skill 的方案
skillroster setup --json

# 检查并执行由 Agent 编写的治理决策
skillroster plan --stdin --json
skillroster plan --show <plan-id> --json
skillroster apply <plan-id> --json
skillroster undo <receipt-id> --json

# 检查恢复状态和保留在本地的数据
skillroster status --json
```

CLI 还支持 Finding 下钻、同名不同内容的精确选择、已确认的 Source Root，以及生命周期
导出和保留策略。完整契约见[产品规范](docs/product-spec.md)。清理历史记录前，请先阅读
[本地数据生命周期](docs/local-data-lifecycle.md)。

</details>

## 安全约束

- **默认只读。** Scan、Report、Find、Setup 预览和 Status 都不会修改 Agent 文件。
- **先看证据。** Finding 只描述观察到的情况，本身不授权任何变更。
- **一次明确确认。** Agent 先解释完整 Plan，再执行 Apply。
- **发现漂移就停止。** 目标发生变化、存在歧义、无法读取或不受支持时，直接阻止变更，
  不会返回一个看似成功的残缺结果。
- **Receipt 与恢复。** 每次成功变更都会写入 journal、完成校验，并提供有边界的 Undo。
- **数据默认留在本地。** Inventory、指纹、有限的使用观察、Plan 和 Receipt 保存在本机，
  不存储原始会话文本。

## 支持的本地 Agent

| Codex | Claude Code | Pi | OpenCode |
| :---: | :---: | :---: | :---: |
| ✓ | ✓ | ✓ | ✓ |

| Hermes | Cursor | Gemini CLI | GitHub Copilot |
| :---: | :---: | :---: | :---: |
| ✓ | ✓ | ✓ | ✓ |

支持范围会按能力区分。能被发现，不等于对应 harness 一定允许相同的激活或变更方式。
SkillRoster 会报告这些边界，不会假设所有 Adapter 都一样。

## 项目状态

当前公开版本为 **v1.10.0**，已覆盖发现、报告、检索、规划、Apply/Undo、恢复和 8 个直接 Agent Adapter。发布产物、受控验收与独立用户使用证据分别记录。

- [最新版本](https://github.com/tt-a1i/skillroster/releases/latest)
- [v1.10.0 发布收据](docs/acceptance/release-v1.10.0.md)
- [v1.9.0 发布与平台证据](docs/acceptance/release-v1.9.0.md)
- [v1.8.48 发布与平台证据](docs/acceptance/release-v1.8.48.md)
- [验收记录](docs/acceptance.md)
- [产品简介](docs/product-brief.md)
- [统一术语](CONTEXT.md)

## 开发

需要 Rust 1.85 或更高版本。

```bash
cargo fmt --check
cargo test
cargo clippy --all-targets --all-features -- -D warnings
cargo run -- --help
```

测试集中覆盖核心逻辑和高风险变更边界。仓库约定见 [AGENTS.md](AGENTS.md)。

## 许可证

SkillRoster 使用 [Apache License 2.0](LICENSE)。
