# 托盘监控预览卡片手动排序实施方案

状态：已实施（0.1.9）
日期：2026-12-09
依据：两轮 grilling 已确认决策 + 本地代码核实（设置页 `src/ui/settings/pages/preview_cards.rs`、预览面板 `src/ui/preview.rs`、配置 `src/core/config.rs`、应用分发 `src/app.rs`）
术语：见 `GLOSSARY.md`

## 一、决策总表

| 编号 | 决策 |
| --- | --- |
| D1 | 设置页「托盘监控预览」每行左侧增加拖动手柄，可手动拖动排序 |
| D2 | 排序结果在预览面板即时生效，预览面板完全按用户顺序平铺渲染 |
| D3 | 预览面板去掉分类分组标题，卡片间以现有间距分隔，不额外加分割线 |
| D4 | 内建的性能、电量卡片同样参与拖动，不固定位置 |
| D5 | 新安装插件追加到当前排序末尾；卸载后其占位自动失效 |
| D6 | 新增 `card_order: Vec<String>`，空 Vec 表示未自定义、回退默认排序；旧配置缺字段等价于未自定义 |
| D7 | 设置页列表提供「恢复默认排序」文字按钮，空排序时禁用 |
| D8 | 隐藏（可见性关闭）的卡片仍在设置页显示并允许拖动 |
| D9 | 自研轻量拖拽，不引入 egui_dnd 等第三方 crate |
| D10 | 拖动过程只改内存顺序，释放时一次性落盘 |
| D11 | 落盘时只写当前存在的卡片 id，顺带清理已卸载插件的失效 id |
| D12 | 卡片级排序与卡内 Nacos 服务置顶排序相互独立，互不影响 |
| D13 | 拖拽热区限定为手柄图标，避免与行内开关、行点击误触 |

## 二、影响文件

| 区域 | 文件 |
| --- | --- |
| 配置 | `src/core/config.rs` |
| 公共排序 | `src/core/sources/status_card.rs` |
| 设置页 | `src/ui/settings/pages/preview_cards.rs`、`src/ui/settings/widgets.rs`、`src/ui/settings.rs`、`src/ui/icons.rs` |
| 预览面板 | `src/ui/preview.rs`、`src/app.rs` |
| 文案 | `src/i18n/mod.rs` |
| 文档 | `GLOSSARY.md`、`docs/plan.md`、`docs/adr/0021-preview-card-order.md` |

## 三、排序规则与公共函数

在 `src/core/sources/status_card.rs` 新增公共排序函数，供设置页与预览面板共用，保证两处顺序定义唯一：

- 输入：卡片集合（含 id、title、category）与 `card_order: &[String]`。
- 规则：
  1. `card_order` 为空：按默认排序键 `(分类 rank, title, id)` 升序，内建卡片 rank 为 0 在最前。
  2. `card_order` 非空：已登记卡片按其下标升序；未登记卡片（新装插件）按默认排序键排在已登记卡片之后，保持注册顺序。
- 默认排序键沿用现有 `card_order_key` 的口径，不新增排序维度。

## 四、配置变更

| 字段 | 类型 | 默认 | 说明 |
| --- | --- | --- | --- |
| `card_order` | `Vec<String>` | `[]` | 用户自定义卡片顺序；空为未自定义，回退默认排序 |

- `Settings` 新增字段并 `#[serde(default)]`；`Settings::default()` 取空 Vec。
- 新增 `SettingsStore::set_preview_card_order(Vec<String>)`，复用 `update_and_save`，失败回滚。
- 新增 `SettingsAction::SetPreviewCardOrder(Vec<String>)`，由 `app.rs` 分发到上述 setter，并 `report_persist("预览卡片排序", result)`。
- 落盘前用当前卡片 id 集合过滤，移除失效 id。

## 五、设置页改造

`src/ui/settings/pages/preview_cards.rs`：

1. `PreviewCardRow` 保持 `id / label / expandable`，列表构造后按公共排序函数重排（自定义顺序为空时即默认顺序）。
2. 每行左侧插入拖动手柄：`widgets` 新增 `drag_handle`（私有字形 + tooltip「拖动排序」），作为独立可交互控件。
3. 拖拽状态：结构体内持有 `drag_index: Option<usize>`，手柄按下时记录起点；帧内跟随指针，目标行高亮；释放时重排并产出 `SettingsAction::SetPreviewCardOrder`，一次性落盘。
4. 行布局：手柄 | 卡片名 | 右侧开关组，沿用现有 `row_control` / `row` 结构，不显示序号与分组标题。
5. 可见性开关逻辑不变；隐藏卡片照常显示与拖动。
6. 列表上方右侧新增「恢复默认排序」文字按钮：`card_order` 为空时禁用并降低对比度；点击产出 `SetPreviewCardOrder(Vec::new())`。

`src/ui/icons.rs`：新增拖拽把手字形（私有区），渲染实测通过后写入；字形异常则换备选码位并回报。

`src/ui/settings/widgets.rs`：新增 `drag_handle`，复用既有图标按钮的视觉与 tooltip 机制，光标为手型/抓取型。

## 六、预览面板改造

`src/ui/preview.rs`：

1. `PreviewView` / `PreviewFrame` 增加 `card_order: Option<&[String]>`（或 `Vec<String>` 克隆），由 `app.rs` 两处构造点（约 L2137、L3057）从 `settings().card_order` 注入。
2. `visible_cards` 与 `panel_height_pts` 改接公共排序函数，保证高度估算与实际渲染顺序一致。
3. 删除 `PreviewGroup` 枚举、`group_header` 及渲染循环中的分组标题插入；卡片改为纯平铺循环。
4. `card_order_key` 保留，作为默认排序键供公共函数使用。
5. 更新受影响测试：`preview_groups_cards_by_category` 删除或改写为「平铺顺序与自定义顺序一致」；`panel_orders_builtin_cards_first_then_plugins_by_title` 改为断言默认顺序；高度相关测试补充自定义顺序用例。

## 七、测试用例清单

### 旧场景回归

| 编号 | 场景 | 步骤 | 预期结果 |
| --- | --- | --- | --- |
| R1 | 旧配置缺 `card_order` | 以无该字段的 settings.json 启动 | 预览面板与设置页顺序均等于默认排序，行为与升级前一致 |
| R2 | 可见性过滤 | 关闭某插件可见性 | 该卡不出现在预览，其余卡片顺序不变 |
| R3 | 明细卡展开与高度 | 展开 Nacos 明细卡 | 面板高度与内容一致，无滚动错位 |
| R4 | 服务置顶排序 | 置顶某 Nacos 服务 | 卡内服务顺序按置顶规则，卡片顺序不受影响 |
| R5 | 可见性与排序并发 | 排序后修改可见性 | 可见性落盘不影响已保存顺序 |

### 新场景

| 编号 | 场景 | 步骤 | 预期结果 |
| --- | --- | --- | --- |
| N1 | 手柄渲染 | 打开设置页 | 每行左侧出现拖动手柄，tooltip 为「拖动排序」 |
| N2 | 拖动重排 | 拖动某行到另一位置并释放 | 设置页顺序立即更新，松手后落盘一次 |
| N3 | 重启保持 | 拖动后重启应用 | 顺序与重启前一致 |
| N4 | 预览生效 | 拖动后打开预览面板 | 卡片顺序与设置页完全一致 |
| N5 | 内建卡参与 | 拖动性能/电量 | 位置生效，规则不特殊化 |
| N6 | 新装插件 | 安装新插件 | 该卡追加到排序末尾 |
| N7 | 卸载清理 | 卸载已排序插件 | 该 id 从顺序中移除，其余顺序不变 |
| N8 | 恢复默认 | 点击「恢复默认排序」 | 顺序回到默认排序，按钮转为禁用 |
| N9 | 空顺序回退 | 直接写入空 `card_order` | 预览按默认排序渲染 |
| N10 | 隐藏卡拖动 | 拖动可见性关闭的卡片 | 顺序改变并保存，预览中仍不显示该卡 |
| N11 | 未登记追加 | 自定义顺序后安装新插件 | 新插件排最后，不打断已登记顺序 |
| N12 | 高度一致 | 自定义乱序后打开预览 | 面板高度估算与实际卡片顺序一致 |

## 八、预演结果清单

实施完成后逐项填写；未填即视为未完成。

| 编号 | 场景 | 预演结果 | 是否符合预期 |
| --- | --- | --- | --- |
| R1 | 旧配置启动顺序 | 通过：`legacy_settings_default_card_order_to_empty_vec` | 是 |
| R2 | 可见性过滤 | 通过：`visibility_filters_cards_while_keeping_the_preview_order` | 是 |
| R3 | 明细卡高度 | 通过：`panel_height_pts_*` 全部分支 | 是 |
| R4 | 服务置顶排序 | 通过：`preview_orders_pinned_services_and_hides_status_words` | 是 |
| R5 | 可见性与排序并发 | 通过：`hidden_cards_stay_in_the_sortable_rows` | 是 |
| N1 | 手柄渲染 | 通过：`drag_handle_uses_private_use_gripper_bar_vertical` + 设置页 headless 渲染 | 是 |
| N2 | 拖动重排与落盘 | 通过：`reorder_on_drop_inserts_before_the_target_row`、`target_index_picks_the_row_under_pointer`、`card_order_setter_persists_and_empty_vec_restores_default` | 是 |
| N3 | 重启保持 | 通过：`card_order_setter_persists_and_empty_vec_restores_default` | 是 |
| N4 | 预览生效 | 通过：`preview_honors_custom_card_order` | 是 |
| N5 | 内建卡参与 | 通过：`rows_keep_default_order_when_custom_order_is_empty`、`panel_orders_builtin_cards_first_then_plugins_by_title` | 是 |
| N6 | 新装插件追加 | 通过：`custom_order_places_registered_first_and_appends_unregistered_by_default_key`、`custom_order_reorders_rows_and_appends_unknown_plugins_last` | 是 |
| N7 | 卸载清理 | 通过：`custom_order_ignores_unknown_ids`（残留 id 被忽略） | 是 |
| N8 | 恢复默认 | 通过：`card_order_setter_persists_and_empty_vec_restores_default`（空顺序回退默认） | 是 |
| N9 | 空顺序回退 | 通过：`empty_custom_order_falls_back_to_default_key` | 是 |
| N10 | 隐藏卡拖动 | 通过：`hidden_cards_stay_in_the_sortable_rows` | 是 |
| N11 | 未登记追加 | 通过：`custom_order_places_registered_first_and_appends_unregistered_by_default_key` | 是 |
| N12 | 高度一致 | 通过：`panel_height_pts_*` 与 `preview_honors_custom_card_order` 共用同一排序源 | 是 |

回归：`cargo test --bin BubbleTool` 956 项全通过；`cargo clippy --bin BubbleTool --all-targets` 与 `cargo fmt --check` 均无告警。

## 九、实施批次

1. 配置层：`card_order` 字段、setter、serde 默认与旧配置兼容测试。
2. 公共排序函数：`status_card.rs` 新增排序函数与单测（默认、自定义、未登记追加、空回退）。
3. 设置页：拖动手柄、拖拽交互、恢复默认按钮、行顺序接入。
4. 预览面板：删除分组标题、接入 `card_order`、高度估算同步、更新受影响测试。
5. 文档与回归：ADR-0021、GLOSSARY 术语、`docs/plan.md` 口径、全量 `cargo test`、手动冒烟、构建便携包。

## 十、文档更新

- 新增 `docs/adr/0021-preview-card-order.md`：记录「手动卡片排序取代分类分组渲染」的取舍（平铺 vs 分组、配置字段语义、新插件追加策略）。
- `GLOSSARY.md`：新增术语「卡片排序 (Card Order)」。
- `docs/plan.md`：同步预览面板排序口径为「默认排序 + 用户自定义顺序」。

## 十一、待确认

1. 方案整体是否通过？已通过，进入实施。
2. 是否随本次改动 bump 补丁版本（当前 0.1.8）？已确认 bump 到 0.1.9，并走 release 流程发布应用与插件。
3. ADR-0021 是否按上述口径记录？已按「手动卡片排序取代分类分组渲染」口径记录。
