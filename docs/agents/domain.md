# Domain Docs

本仓库为单上下文：`GLOSSARY.md` 与 `docs/adr/` 位于根目录。

## Before exploring, read these

- `GLOSSARY.md`
- `docs/adr/` 中与当前工作相关的 ADR

这些文件缺失时静默跳过，不要主动创建；由 `/domain-modeling` 在术语或决策真正落定时惰性生成。

## Use the glossary's vocabulary

issue 标题、测试名、重构提案中使用 `GLOSSARY.md` 定义的术语，不要漂移到其 `_Avoid_` 列出的同义词。

## Flag ADR conflicts

若输出与既有 ADR 冲突，显式标注而不是静默覆盖：

> _Contradicts ADR-000N (……)，但值得重新讨论，因为……_
