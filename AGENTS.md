# Bubble Tool

Windows 托盘气泡通知工具（Rust + egui/eframe）。设计文档见 `docs/plan.md` 与 `docs/plugin-protocol.md`；领域词汇见 `GLOSSARY.md`；架构决策见 `docs/adr/`。

## Agent skills

### Issue tracker

Issues live in this repo's GitHub Issues (`janycode/bubble-tool`) and are managed with the `gh` CLI. See `docs/agents/issue-tracker.md`.

### Triage labels

Default five-role vocabulary: `needs-triage`, `needs-info`, `ready-for-agent`, `ready-for-human`, `wontfix`. See `docs/agents/triage-labels.md`.

### Domain docs

Single-context: root `GLOSSARY.md` plus `docs/adr/`. See `docs/agents/domain.md`.
