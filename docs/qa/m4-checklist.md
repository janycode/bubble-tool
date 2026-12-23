# M4 集成验收清单（#33）

日期：2026-12-02 · 集成分支：`m4-core` · 关联：issues #29–#33、`docs/plan.md` §8

## 自动化结果

| 项目 | 结果 |
| --- | --- |
| `cargo fmt -- --check` | 通过 |
| `cargo clippy --all-targets -- -D warnings` | 通过 |
| `cargo test` | 702 passed / 0 failed（含 signer 8 项） |
| `cargo build --release` | 通过，0 警告 |
| actionlint（release.yml） | 通过 |
| code review（Standards + Spec） | 已完成；播种覆盖集市更新、索引/包内权限不一致、更新通道术语已修复 |

## 已具备的交付链路

- 集市：ed25519 验签索引、安装/更新/卸载、权限确认（hosts/methods/secret 字段）、自动更新开关（默认关）。
- 自更新：latest.json 验签（version|sha256|channel）、SHA256、跳过版本、仅稳定通道（beta 已移除，见 ADR-0005）、启动即检查 + 每 6 小时检查、就绪后每 24 小时重弹提醒（ADR-0043）、更新助手替换 exe 并重启（调试构建默认禁止真实替换）。
- 交付：NSIS 每用户安装器（官方 11 包随包、卸载保留用户数据、AUMID 由首次运行写入/重建）、便携 zip；均已本地实测安装/卸载与播种。
- CI：tag 发布流水线（fmt/clippy/test/build/NSIS/便携包/latest.json 签名/Release）；签名工具 `bubble-sign` 与密钥/集市初始化文档（`docs/release-keys.md`）。

## 发布前必须由人工完成

- [ ] 生成两把 ed25519 密钥：替换 `src/core/updater.rs` 的 `UPDATE_PUBKEY_HEX`、`src/core/marketplace/mod.rs` 的 `MARKETPLACE_PUBLIC_KEY_HEX`。
- [ ] GitHub Secrets：`APP_SIGNING_KEY`、`MARKETPLACE_SIGNING_KEY`（可选轮换变量 `APP_SIGNING_KEY_NEXT_PUBKEY`）。
- [ ] 创建公开仓库 `bubble-tool-marketplace`，按 `docs/release-keys.md` 发布插件 zip、`index.json` + 签名。
- [ ] 打首枚 `vX.Y.Z` tag，验证 CI 产物与 latest.json 可被应用接受；完成一次真实自更新。
- [ ] 交互式安装器 UI、干净 Win10 1809 实机、SmartScreen/证书策略确认。

## 已知问题与遗留

1. 集市安装顺序：当前下载/校验发生在权限确认之前，取消确认会留下已下载 zip（plan §5.13 期望"确认→下载"）。
2. `marketplace::compare_versions` 对非三段版本/预发布较宽松，未复用 semver（可能导致误判可更新）。
3. 自更新：更新助手 `Start-Process` 失败时无回滚（替换失败有回滚）。
4. plan 中"空闲时静默重启"（可选，默认关）未实现。
5. 公钥仍为占位（64 个 0），真实发布前必须替换；首枚 Release 前不可用于生产自更新。
6. 安装器快捷方式在应用首次运行前为普通 lnk，AUMID 由首次运行重写。
7. 代码味道遗留：hex/SHA256/签名解码在 marketplace/updater/signing 三处重复；版本解析两套；settings/app 字段与分支继续膨胀；marketplace 权限视图与索引/包内字段转换重复。
8. 安装器卸载按映像名结束所有 BubbleTool 实例（含便携版），已在文档说明。
