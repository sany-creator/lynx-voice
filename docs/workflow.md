# 开发流程

本项目使用 **Issue → Spec（按需）→ PR** 的协作流程：先用 Issue 留下问题、目标和决策，用编号 Spec 固化需要长期维护的设计契约，再通过 PR 交付实现与验证证据。

## 1. 核心原则

- **先记录，再动手**：新需求、bug fix、架构调整都先创建 GitHub Issue。
- **单一事实来源**：Issue 管“为什么和决定”，Spec 管“当前系统应是什么样”，代码管“实际实现”，PR 管“这次改了什么及如何验证”。
- **不重复、不串位**：Issue 不复制 Spec 正文和讨论过程，Spec 不记录任务进度和一次性讨论，PR 不替代设计文档。
- **主分支只通过 PR 变更**：`main` 已启用分支保护，禁止直接推送、强推和删除。
- **验证透明**：PR 中明确列出已验证和未验证的平台/场景；未验证项要有人跟进，不能默认通过。

## 2. 各载体的职责

| 载体 | 负责回答 | 典型内容 | 生命周期 |
| --- | --- | --- | --- |
| **GitHub Issue** | 为什么做？要解决什么问题？ | 背景/动机、初步方案、讨论与取舍、范围与非目标、验收条件、bug 复现步骤 | 完成后关闭，保留决策历史 |
| **Spec** | 最终系统应该是什么样？ | 架构、接口/协议、线程/进程模型、约束与不变量、平台差异、验证矩阵 | 随代码长期维护，持续演进 |
| **PR** | 这次具体怎么改？验证了什么？ | 代码与文档 diff、关联 Issue/Spec、改动摘要、测试与平台验证结果、未验证项 | 合并后关闭 |
| **代码/测试** | 当前实际行为是什么？ | 实现、回归测试、脚本 | 随提交演进 |

### Issue 与 Spec 的边界

- Issue 可以提出初步方案，但不要求一次写全设计细节；方向确定后，将稳定的设计结论写入 Spec，并在 Issue 中链接 Spec。
- Spec 描述**当前有效设计**，不记录“先尝试了 A，后来改成 B”的过程；这类历史保留在 Issue/PR 中。需要背景时可从 Spec 链接 Issue。
- 讨论中改变设计时，在 Issue/PR 保留讨论，并通过 PR 更新 Spec；不要只改代码让 Spec 过期。
- bug fix 通常只需要 Issue + PR；当 bug 暴露了架构或行为契约问题、需要改变长期约束时，再新增或更新 Spec。

## 3. 端到端流程

### 3.1 创建 Issue

在开始实现前创建 Issue，按 `.github/ISSUE_TEMPLATE/` 对应模板填写：

- **Bug report**
  - 现象与影响范围
  - 复现步骤
  - 期望结果 / 实际结果
  - 环境（OS、桌面环境、版本/commit、相关配置与脱敏日志）
  - 是否有 workaround、是否回归
- **Feature / design request**
  - 问题与动机
  - 期望结果
  - 范围与非目标
  - 验收条件
  - 需要 spec 时预留 Spec 编号

标签使用 `bug` / `enhancement`。跨平台问题需注明受影响平台。

### 3.2 判断是否需要 Spec

| 变更类型 | 是否需要 Spec | 说明 |
| --- | --- | --- |
| 局部 bug fix、文案/样式小修 | 通常不需要 | Issue 写清复现与验收，PR 带回归测试即可 |
| 小功能、参数/配置新增 | 视情况 | 如果改变用户可见行为契约或跨模块接口，则写 Spec |
| 架构/进程/线程/协议/IPC/窗口生命周期变更 | **需要** | 在 `docs/specs/` 新增或更新编号 Spec |
| 跨平台行为不一致或平台限制 | **需要** | Spec 记录平台边界和验证矩阵 |

### 3.3 编写或更新 Spec

- 目录：`docs/specs/`
- 文件名：`NNNN-kebab-case-title.md`，`NNNN` 从 `0001` 递增，分配后不复用。
- 开头元数据至少包含：

```markdown
# Spec NNNN: 标题

- Issue: [#N](https://github.com/.../issues/N)
- PR: [#M](https://github.com/.../pull/M)（如已创建）
- Status: Draft | In review | Accepted | Superseded
- Platforms: ...
```

- 正文写：
  - 背景与目标（只保留理解当前设计所必需的动机）
  - 架构与职责
  - 关键约束、不变量、线程/进程/协议规则
  - 跨平台差异与限制
  - 验证矩阵与待验证平台（验证要求和步骤属于 Spec；实际验证结果发在 PR/Issue）
- 新增或变更 Spec 后更新 `docs/specs/README.md` 索引。
- Spec 被替代时在旧文档标记 `Superseded by Spec NNNN`，保留历史文件不删除。

### 3.4 分支实现

- 从最新 `main` 创建分支：
  - `feat/<short-name>`
  - `fix/<short-name>`
  - `docs/<short-name>`
- 实现、测试和必要的 Spec/文档更新放在同一个 PR 中保持同步。
- 提交信息只描述实际改动及改动原因，不写执行报告。
- 运行与改动相关的验证；UI 测试必须遵守隔离规则（Linux 用 `scripts/run-in-isolated-wayland.sh` / 对应回归脚本，禁止往真实桌面弹测试窗口）。

### 3.5 提交 PR

- PR 描述按 `.github/PULL_REQUEST_TEMPLATE.md` 填写。
- 关联 Issue：
  - 直接解决：`Closes #N` 或 `Fixes #N`
  - 仅关联背景：`Refs #N`
- 注明关联 Spec（例如 `Spec 0001`）或说明“不需要 Spec”的原因。
- 列出验证矩阵：
  - 已验证的平台、命令、场景和结果
  - 未验证的平台/场景及原因（例如“macOS 需真机验证”）
  - 跨平台改动必须列明 Mac/Windows/Linux 各自的验证状态
- 代码评审意见在 PR 中逐项回复；需要修改时继续提交到同一分支。

### 3.6 验证与评审

- Linux：单元测试 + 隔离 Wayland 回归脚本。
- macOS：按 Spec 中列出的真机/VM 检查项执行，包括 LaunchServices/TCC、app bundle、activation policy、设置窗口生命周期等。
- Windows：注意 `legacy-windows` 过渡路径与当前验证边界。
- 实际验证结果（谁在哪个平台跑了什么）记录在 PR 评论或 Issue 评论中；只有在需要改变验证要求或平台约定时才更新 Spec。
- 解决所有 review threads 后合并（`main` 要求 conversation resolution）。

### 3.7 合并与收尾

- 通过 PR 合并到 `main`（分支保护禁止直接推送、强推、删除）。
- Issue 通过 `Closes/Fixes` 自动关闭；需要后续跟进的新问题新建 Issue，不在已关闭 Issue 中追加无关需求。
- 合并后更新 Spec：
  - `Status` 从 `In review` /`Draft` 更新为 `Accepted`（或保留未验证平台的说明）
  - 更新 Spec 索引中的状态和 PR/Issue 链接
- 删除已合并的功能分支。

## 4. Spec 编号与文档清单

当前 Spec 清单维护在 [`docs/specs/README.md`](specs/README.md)。新增 Spec 时必须同步索引；不要跳号、不要复用已分配的编号。

## 5. 模板与保护规则

- Issue 模板：`.github/ISSUE_TEMPLATE/bug_report.md`、`feature_request.md`
- PR 模板：`.github/PULL_REQUEST_TEMPLATE.md`
- `main` 分支保护（由仓库管理员配置）：
  - 必须通过 Pull Request 合并，禁止直接推送
  - 禁止 force push 和删除 `main`
  - 要求解决所有 review conversations
  - 管理员同样受保护规则约束
  - 暂无必填 CI checks；如后续接入 CI，再把必填检查加入保护规则

## 6. 示例

- 需求 Issue：说明统一进程架构的目标与范围 → 在分支中新增 `docs/specs/0001-process-unification.md` 并登记索引 → PR 描述 `Closes #1` 并引用 `Spec 0001` → Mac Agent 在 PR/Issue 评论验证结果 → 合并后更新 Spec 状态。
- Bug Issue：填写复现步骤、期望/实际和平台环境 → PR `Fixes #N`，通常无需 Spec；若架构/生命周期约束因此改变，则在同一 PR 中更新编号 Spec。
