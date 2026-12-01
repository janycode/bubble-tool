# Issue tracker: GitHub

Issues and specs for this repo live as GitHub issues in `janycode/bubble-tool`. Use the `gh` CLI for all operations.

## Conventions

- **Create an issue**: `gh issue create --title "..." --body "..."`（多行正文用 heredoc 或 `--body-file`）
- **Read an issue**: `gh issue view <number> --json number,title,body,labels,comments`
- **List issues**: `gh issue list --state open --json number,title,body,labels,comments`，配合 `--label` 过滤
- **Comment / label / close**: `gh issue comment <n>`、`gh issue edit <n> --add-label/--remove-label`、`gh issue close <n>`
- **Sub-issues**: `gh issue create --parent <parent>` 或 `gh issue edit <parent> --add-sub-issue <child>`

## Blocking edges

阻塞关系优先用 GitHub 原生 issue dependencies：

```
gh api --method POST repos/<owner>/<repo>/issues/<child>/dependencies/blocked_by -F issue_id=<blocker-db-id>
```

`<blocker-db-id>` 是阻塞 issue 的数字 database id（`gh api repos/<owner>/<repo>/issues/<n> --jq .id`），不是 `#number`。接口不可用时，在子 issue 正文写 `Blocked by: #<n>, #<n>` 作为回退。全部阻塞项关闭后，工单才视为可开始。

## Pull requests as a triage surface

**PRs as a request surface: no.**

## When a skill says "publish to the issue tracker"

Create a GitHub issue（默认加 `ready-for-agent` 标签，除非另有指示）。
