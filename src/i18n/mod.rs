//! 界面文案：zh-CN 文案表，界面只通过 key 取文案。

/// zh-CN 文案表（key → 文案）。新增界面文案必须先在这里登记。
pub const ZH_CN: &[(&str, &str)] = &[
    ("app.name", "气泡工具 Bubble Tool"),
    ("app.tray_tooltip", "气泡工具 Bubble Tool"),
    ("app.fatal", "气泡工具启动失败"),
    ("settings.title", "设置"),
    ("settings.general", "通用"),
    ("settings.tab.general", "通用"),
    ("settings.tab.appearance", "外观"),
    ("settings.tab.dnd", "免打扰"),
    ("settings.tab.performance", "性能与电量"),
    ("settings.tab.preview_cards", "托盘监控预览"),
    ("settings.nav.group.general", "常规"),
    ("settings.nav.group.interface", "界面"),
    ("settings.nav.group.extensions", "扩展"),
    ("settings.nav.group.records", "记录"),
    ("settings.nav.group.notifications", "通知与提醒"),
    ("settings.nav.group.monitoring", "监控"),
    ("settings.general.autostart", "开机自启"),
    (
        "settings.general.autostart_hint",
        "登录 Windows 后自动启动气泡工具",
    ),
    ("settings.brand", "泡泡工具"),
    ("settings.general.brand_title", "轻量 · 高效 · 有趣"),
    ("settings.general.brand_subtitle", "让信息恰到好处"),
    ("settings.general.preview_card", "窗口预览"),
    ("settings.general.motion", "动效偏好"),
    (
        "settings.general.motion_hint",
        "控制界面过渡与气泡进退场；默认完整动效。减少动效以短淡化替代位移、缩放与弹簧。",
    ),
    ("settings.general.motion.full", "完整动效"),
    ("settings.general.motion.system", "跟随系统"),
    ("settings.general.motion.reduced", "减少动效"),
    ("settings.group.test", "通知测试"),
    ("settings.appearance", "外观"),
    ("settings.appearance.anchor", "气泡位置"),
    (
        "settings.appearance.anchor_hint",
        "选择气泡停靠的位置，默认右下角（与 Windows 通知一致）。",
    ),
    (
        "settings.appearance.follow_cursor_monitor",
        "跟随鼠标所在屏",
    ),
    (
        "settings.appearance.follow_cursor_hint",
        "开启后气泡显示在鼠标所在的显示器，关闭时固定显示在主屏。",
    ),
    ("settings.appearance.opacity", "不透明度"),
    (
        "settings.appearance.opacity_hint",
        "只影响气泡卡片背景，文字与图标保持不透明；范围 40%–100%，默认 96%。",
    ),
    ("settings.appearance.theme", "主题"),
    (
        "settings.appearance.theme_hint",
        "设置窗口、气泡与迷你条的深浅配色；跟随系统时随 Windows 主题自动切换。",
    ),
    ("settings.appearance.theme.system", "跟随系统"),
    ("settings.appearance.theme.light", "浅色"),
    ("settings.appearance.theme.dark", "深色"),
    ("settings.appearance.bubble_size", "气泡大小"),
    (
        "settings.appearance.bubble_size_hint",
        "按比例缩放提醒气泡的卡片、文字与按钮，范围 80%–150%，默认 100%。",
    ),
    ("settings.appearance.bubble_capacity", "同屏气泡数量"),
    (
        "settings.appearance.bubble_capacity_hint",
        "同屏最多同时显示的气泡条数，范围 1–10，默认 3；超出屏幕高度时自动收敛。",
    ),
    ("settings.appearance.font_family", "气泡字体"),
    (
        "settings.appearance.font_family_hint",
        "只作用于气泡与预览样例，默认 JetBrains Mono；字体缺失时回退内置字体。",
    ),
    ("settings.appearance.font_size", "气泡字号"),
    (
        "settings.appearance.font_size_hint",
        "气泡基准字号，范围 10–20 pt，默认 14；标题与正文按基准增减。",
    ),
    ("settings.appearance.gallery_title", "通知气泡样式合集"),
    ("settings.appearance.gallery_subtitle", "多种风格 · 统一体验 · 适配不同场景"),
    ("settings.appearance.bubble_style", "气泡样式"),
    (
        "settings.appearance.bubble_style_hint",
        "决定气泡的配色与形状，深浅色各一套，跟随上方主题",
    ),
    ("bubble_style.native", "原生"),
    ("bubble_style.frosted", "磨砂玻璃"),
    ("bubble_style.ink", "水墨"),
    ("bubble_style.sakura", "樱"),
    ("bubble_style.aurora", "极光"),
    ("bubble_style.obsidian", "曜石"),
    ("bubble_style.cream", "奶油"),
    ("bubble_style.neon", "霓虹"),
    ("bubble_style.pixel", "像素"),
    ("settings.appearance.preview", "气泡预览"),
    (
        "settings.appearance.preview.hint",
        "三条样例只展示当前外观参数，不会发送通知、写入历史或播放提示音。",
    ),
    ("settings.appearance.preview.sample_title", "示例通知"),
    ("settings.appearance.preview.sample_body", "仅预览外观"),
    ("settings.appearance.preview.duration_label", "时长"),
    (
        "settings.appearance.preview.duration_urgent",
        "常驻，需手动关闭",
    ),
    ("settings.preview_cards", "托盘监控预览"),
    (
        "settings.preview_cards.hint",
        "逐项控制预览面板是否显示对应卡片；隐藏不影响采集、提醒、冷却与历史。",
    ),
    ("settings.preview_cards.performance", "性能"),
    ("settings.preview_cards.battery", "电量"),
    ("settings.preview_cards.minibar_preview", "迷你条预览"),
    ("settings.preview_cards.minibar_preview_hint", "实际效果"),
    ("settings.preview_cards.minibar_drag_hint", "拖动左侧把手调整显示顺序"),
    ("settings.preview_cards.visible", "可见性"),
    ("settings.preview_cards.default_expanded", "默认展开"),
    ("settings.preview_cards.drag", "拖动排序"),
    ("settings.preview_cards.reset_order", "恢复默认排序"),
    ("unit.percent", "%"),
    ("unit.celsius", "°C"),
    ("unit.seconds", "秒"),
    ("unit.minutes", "分钟"),
    ("unit.bars", "条"),
    ("unit.hour", "时"),
    ("unit.minute", "分"),
    ("unit.year", "年"),
    ("unit.month", "月"),
    ("unit.day", "日"),
    ("settings.performance", "性能与电量"),
    (
        "settings.performance.hint",
        "默认：CPU/内存占用 ≥90% 持续 5 分钟、系统盘剩余 <10%、电量 ≤20% 警告 / ≤10% 紧急。提醒遵循免打扰与冷却策略。",
    ),
    ("settings.performance.cpu_threshold", "CPU 占用阈值"),
    ("settings.performance.memory_threshold", "内存占用阈值"),
    ("settings.performance.sustain", "高负载持续时长"),
    ("settings.performance.disk_free", "磁盘剩余阈值"),
    ("settings.performance.battery_warn", "低电量警告阈值"),
    ("settings.performance.battery_urgent", "低电量紧急阈值"),
    ("settings.performance.temperature_monitoring", "温度监测"),
    (
        "settings.performance.temperature_monitoring_hint",
        "关闭后不再采集 CPU 与显卡温度，性能控制台对应项显示不可用。",
    ),
    ("settings.performance.process_ranking", "程序排行"),
    (
        "settings.performance.process_ranking_hint",
        "仅在性能控制台打开时采集进程列表，关闭可减少开销。",
    ),
    ("settings.performance.console", "性能控制台"),
    (
        "settings.performance.console_hint",
        "控制台开关即时生效并保存；温度与进程只在控制台打开时采集。",
    ),
    ("settings.dnd", "免打扰"),
    ("settings.dnd.status", "当前状态"),
    ("settings.dnd.paused_until", "已暂停至"),
    ("settings.dnd.not_paused", "通知未被暂停"),
    (
        "settings.dnd.in_schedule",
        "正处于计划免打扰时段：提醒与警告静默，紧急仍会弹出。",
    ),
    (
        "settings.dnd.locked",
        "屏幕已锁定：全部通知静默，解锁后自动恢复。",
    ),
    (
        "settings.dnd.fullscreen",
        "正在运行全屏程序：提醒与警告静默，紧急改走系统通知。",
    ),
    ("settings.dnd.resume", "恢复通知"),
    ("settings.dnd.schedule_enabled", "启用计划免打扰"),
    ("settings.dnd.schedule_start", "开始时间"),
    ("settings.dnd.schedule_end", "结束时间"),
    (
        "settings.dnd.schedule_hint",
        "默认关闭；开启后默认 23:00–08:00。时段内提醒与警告静默、紧急仍会弹出，支持跨午夜。",
    ),
    ("severity.reminder", "提醒"),
    ("severity.warning", "警告"),
    ("severity.urgent", "紧急"),
    ("keyhint.state.on", "开"),
    ("keyhint.state.off", "关"),
    ("keyhint.state.insert", "插入"),
    ("keyhint.state.overwrite", "改写"),
    ("history.title", "通知历史"),
    ("history.count_prefix", "共"),
    ("history.count_suffix", "条"),
    (
        "history.limit_hint",
        "最多保留最近 200 条通知，含被冷却抑制与队列溢出的记录；重启后仍保留。",
    ),
    ("history.filter", "严重级别"),
    ("history.filter.all", "全部"),
    ("history.clear", "清空历史"),
    (
        "history.clear_confirm",
        "确认清空全部通知历史？此操作不可撤销。",
    ),
    ("history.clear_yes", "确认清空"),
    ("history.clear_no", "取消"),
    ("history.cleared", "通知历史已清空"),
    ("history.clear_failed", "清空通知历史失败"),
    ("history.column.time", "时间"),
    ("history.column.severity", "级别"),
    ("history.column.source", "来源"),
    ("history.column.title", "标题"),
    ("history.column.title_source", "标题 / 来源"),
    ("history.column.status", "通道/原因"),
    (
        "history.corrupt",
        "历史文件有损坏，已跳过无法解析的行并重建",
    ),
    ("history.unreadable", "无法读取历史文件，本次从空历史开始"),
    ("history.skipped_lines", "行"),
    ("history.channel.bubble", "气泡"),
    ("history.channel.system", "系统通知"),
    ("history.channel.suppressed", "已抑制"),
    ("history.reason.cooldown", "冷却抑制"),
    ("history.reason.overflow", "溢出丢弃"),
    ("history.reason.manual_pause", "手动暂停"),
    ("history.reason.schedule", "计划免打扰"),
    ("history.reason.lock_screen", "锁屏静默"),
    ("history.reason.fullscreen", "全屏或专注模式静默"),
    ("history.reason.system_failed", "系统通知发送失败"),
    ("history.empty", "暂无通知历史"),
    ("anchor.top_left", "左上"),
    ("anchor.top_center", "上中"),
    ("anchor.top_right", "右上"),
    ("anchor.left_center", "左中"),
    ("anchor.center", "中心"),
    ("anchor.right_center", "右中"),
    ("anchor.bottom_left", "左下"),
    ("anchor.bottom_center", "下中"),
    ("anchor.bottom_right", "右下"),
    ("settings.notification", "通知"),
    ("settings.notification.channel", "测试源通道"),
    ("settings.notification.channel.auto", "自动"),
    ("settings.notification.channel.bubble", "仅气泡"),
    ("settings.notification.channel.system", "仅系统通知"),
    (
        "settings.notification.channel_hint",
        "自动：按全屏/锁屏规则送达，必要时回退系统通知；仅系统：使用 Windows 通知，Toast 不可用时回退托盘 balloon。",
    ),
    ("settings.notification.toast_silent", "系统通知静音"),
    (
        "settings.notification.toast_silent_hint",
        "勾选后 Toast 不播放系统提示音；气泡提示音不受影响。",
    ),
    ("settings.notification.send_test", "发送测试通知"),
    (
        "settings.notification.test_hint",
        "按上方通道偏好发送一条提醒级测试通知；气泡通道 6 秒后自动消失，悬停暂停计时。",
    ),
    ("settings.notification.sent", "测试通知已发送"),
    ("settings.experimental.title", "实验性功能"),
    (
        "settings.experimental.hint",
        "这里的功能仍在实验阶段，可能不稳定或较打扰。",
    ),
    ("settings.tab.experimental", "鬼畜模式"),
    (
        "settings.nav.group.experimental",
        "实验性功能",
    ),
    ("settings.experimental.burst", "鬼畜模式"),
    (
        "settings.experimental.burst_hint",
        "开启后，勾选的提醒会以爆发方式弹出：九个位置依次炸开并同步放大强调。实验性功能，可能较打扰。",
    ),
    ("settings.experimental.send_burst_test", "发送鬼畜测试"),
    (
        "settings.experimental.send_burst_hint",
        "发送一条测试提醒验证爆发效果；声音只响一次，历史只记一条。",
    ),
    ("settings.experimental.burst_test_sent", "鬼畜测试已发送"),
    ("settings.experimental.burst_test_title", "鬼畜测试"),
    (
        "settings.experimental.burst_test_body",
        "这是爆发式提醒的测试，应看到多条气泡依次弹出并放大。",
    ),
    ("settings.page.reminders", "气泡提醒"),
    (
        "settings.reminders.hint",
        "这里列出应用可能产生的所有气泡提醒。勾选「鬼畜」后，该提醒会以爆发方式弹出；按键提示不支持鬼畜。",
    ),
    ("settings.reminders.column.burst", "鬼畜"),
    ("settings.reminders.column.mute", "免打扰"),
    (
        "settings.reminders.mute_hint",
        "开启「免打扰」的提醒不再弹出气泡，也不再走系统通知，但仍记入通知历史。",
    ),
    ("settings.reminders.search_hint", "搜索提醒项…"),
    ("settings.reminders.search_clear", "清除"),
    ("settings.reminders.no_match", "没有匹配的提醒项"),
    ("history.reason.reminder_muted", "提醒已静音"),
    ("settings.reminders.burst_unsupported", "不支持"),
    ("settings.reminders.severity.multi", "多级"),
    ("reminder.source.performance", "系统性能"),
    ("reminder.source.battery", "电量"),
    ("reminder.source.todo", "待办"),
    ("reminder.source.app", "应用"),
    ("reminder.source.keyhint", "按键提示"),
    ("reminder.source.plugin", "插件"),
    (
        "reminder.scenario.threshold_sustained",
        "指标超过阈值并持续一段时间",
    ),
    ("reminder.scenario.disk", "磁盘剩余空间低于阈值"),
    ("reminder.scenario.battery", "电量低于阈值"),
    ("reminder.scenario.todo", "到达待办截止时间"),
    ("reminder.scenario.update", "发现新版本或下载就绪"),
    ("reminder.scenario.keyhint", "按下对应按键或组合键"),
    ("reminder.scenario.plugin", "插件脚本主动推送"),
    ("reminder.builtin.todo", "待办到期"),
    ("reminder.builtin.app_update", "新版本提醒"),
    ("reminder.builtin.keyhint.copy", "复制提示"),
    ("reminder.builtin.keyhint.save", "保存提示"),
    ("reminder.builtin.keyhint.caps_lock", "大小写锁定提示"),
    ("reminder.builtin.keyhint.insert", "插入模式提示"),
    ("reminder.builtin.keyhint.custom", "自定义组合键提示"),
    ("settings.tab.sound", "声音"),
    ("settings.tab.keyhint", "按键提示"),
    ("settings.tab.todos", "待办"),
    ("settings.todos", "待办"),
    (
        "settings.todos.hint",
        "本地待办到期后按所选类型弹出气泡，只提醒一次；停机期间错过的到期提醒会在下次启动后补提醒一次。",
    ),
    ("settings.todos.add", "添加待办"),
    ("settings.todos.title", "标题"),
    ("settings.todos.title_hint", "输入待办标题"),
    ("settings.todos.due", "到期时间"),
    ("settings.todos.invalid_due", "日期时间无效"),
    ("settings.todos.alert", "通知类型"),
    (
        "settings.todos.alert_hint",
        "提醒 / 警告 / 紧急 / 强烈；强烈 = 紧急 + 爆发（鬼畜）。"
    ),
    ("settings.todos.alert.reminder", "提醒"),
    ("settings.todos.alert.warning", "警告"),
    ("settings.todos.alert.urgent", "紧急"),
    ("settings.todos.alert.intense", "强烈（鬼畜）"),
    ("settings.todos.column.done", "完成"),
    ("settings.todos.column.title", "待办"),
    ("settings.todos.column.due", "到期时间"),
    ("settings.todos.edit", "编辑"),
    ("settings.todos.edit_save", "保存"),
    ("settings.todos.edit_cancel", "取消"),
    ("settings.todos.delete", "删除"),
    ("settings.todos.empty", "暂无待办"),
    ("settings.todos.added", "待办已添加"),
    ("settings.todos.add_failed", "添加待办失败"),
    ("settings.todos.deleted", "待办已删除"),
    ("settings.todos.delete_failed", "删除待办失败"),
    ("settings.todos.update_failed", "保存待办失败"),
    (
        "settings.todos.corrupt",
        "待办文件有损坏，已重建为空列表",
    ),
    (
        "settings.todos.unreadable",
        "无法读取待办文件，本次从空列表开始",
    ),
    ("bubble.todo.body", "待办已到期，截止时间"),
    ("bubble.todo.action.later_5", "稍后 5 分钟"),
    ("bubble.todo.action.later_30", "稍后 30 分钟"),
    ("bubble.todo.action.done", "已完成"),
    ("settings.sound", "声音"),
    (
        "settings.sound.hint",
        "按严重级别选择提示音；内置音效由程序合成，不依赖外部素材。同一批通知（500ms 内）只响一次，取最高级别。",
    ),
    ("settings.sound.reminder", "提醒提示音"),
    ("settings.sound.warning", "警告提示音"),
    ("settings.sound.urgent", "紧急提示音"),
    ("settings.sound.choice.builtin", "内置音效"),
    ("settings.sound.choice.system", "系统事件音"),
    ("settings.sound.choice.custom", "自定义 wav"),
    ("settings.sound.choice.silent", "静音"),
    ("settings.sound.custom_path", "wav 路径"),
    (
        "settings.sound.custom_path_hint",
        "填写 .wav 文件路径；文件不存在或无法解码时会自动回退为内置音效，并在设置页提示。",
    ),
    (
        "settings.sound.custom_missing",
        "找不到该 wav 文件：播放时会回退为内置音效。",
    ),
    ("settings.sound.volume", "音量"),
    (
        "settings.sound.volume_hint",
        "应用内音量只影响内置音效与自定义 wav；系统事件音跟随 Windows 提示音音量，不受此滑杆控制。",
    ),
    ("settings.sound.preview", "试听"),
    (
        "settings.sound.custom_fallback",
        "自定义音效不可用，已回退为内置音效",
    ),
    ("settings.sound.play_failed", "音效播放失败（不影响通知送达）"),
    (
        "settings.sound.preview_hint",
        "试听会忽略批次合并与免打扰静默，按当前音量立即播放。",
    ),
    ("settings.tab.plugins", "插件"),
    ("settings.plugins.title", "插件"),
    (
        "settings.plugins.hint",
        "声明式插件按轮询间隔采集数据并触发通知；启用/保存配置后插件运行时会重启。更多插件可在「集市」页签安装。",
    ),
    ("settings.plugins.reload", "重新加载"),
    (
        "settings.plugins.empty",
        "尚未安装插件。插件包可放置于数据目录的 plugins/<id>/package 下。",
    ),
    ("settings.plugins.enabled", "启用"),
    ("settings.plugins.version", "版本"),
    ("settings.plugins.interval", "轮询间隔"),
    ("settings.plugins.load_failed", "插件加载失败"),
    ("settings.plugins.last_error", "最近错误"),
    ("settings.plugins.last_poll", "最近轮询"),
    ("settings.plugins.never_polled", "尚未轮询"),
    ("settings.plugins.config", "配置"),
    ("settings.plugins.card_expanded", "托盘监控预览默认展开"),
    ("settings.plugins.save", "保存配置"),
    ("settings.plugins.verify_save", "验证连接并保存"),
    ("settings.plugins.probing", "验证中…"),
    ("settings.plugins.probe.success", "连接成功"),
    (
        "settings.plugins.probe.unreachable",
        "网络不可达，请检查地址",
    ),
    (
        "settings.plugins.probe.unauthorized",
        "认证被拒绝，请检查账号与密码",
    ),
    (
        "settings.plugins.probe.not_found",
        "地址不存在，请检查服务器地址",
    ),
    ("settings.plugins.probe.other", "连接失败"),
    (
        "settings.plugins.secret_saved",
        "已保存密钥，留空保持不变",
    ),
    ("settings.plugins.clear_secret", "清除已保存密钥"),
    (
        "settings.plugins.show_password",
        "按住显示密码明文，松开恢复掩码",
    ),
    ("settings.plugins.select_placeholder", "请选择"),
    ("settings.plugins.kind.declarative", "声明式"),
    ("settings.plugins.kind.quickjs", "QuickJS"),
    ("settings.plugins.config_hint", "配置"),
    ("settings.plugins.config_none", "该插件没有可配置项"),
    ("settings.plugins.saved", "插件配置已保存，运行时已重启"),
    ("settings.plugins.save_failed", "保存插件配置失败"),
    ("settings.plugins.enable_failed", "切换插件启停失败"),
    ("settings.plugins.reloaded", "插件列表已重新加载"),
    ("settings.plugins.reload_failed", "重新加载插件失败"),
    (
        "settings.plugins.weather_switched",
        "已切换天气数据源，同组仅保留一个天气插件",
    ),
    ("plugins.category.weather", "天气"),
    ("plugins.category.ai_balance", "AI 余量"),
    ("plugins.category.middleware", "中间件"),
    ("plugins.category.other", "其他"),
    (
        "plugins.category.desc.weather",
        "都必须添加城市才能生效，轮询间隔默认 10 分钟",
    ),
    (
        "plugins.category.desc.ai_balance",
        "相同模型可添加多个，余量告警使用紧急气泡，轮询间隔默认 1 分钟",
    ),
    (
        "plugins.category.desc.middleware",
        "服务与构建监控，按需启用",
    ),
    ("plugins.category.desc.other", "未归类插件"),
    ("settings.marketplace.filter.all", "全部"),
    ("settings.cancel", "取消"),
    ("settings.plugins.instance_chip", "实例"),
    ("settings.plugins.add_instance", "添加实例"),
    ("settings.plugins.rename_instance", "重命名"),
    ("settings.plugins.delete_instance", "删除实例"),
    ("settings.plugins.instance_name", "实例名称"),
    (
        "settings.plugins.instance_added",
        "已新增插件实例",
    ),
    ("settings.plugins.instance_add_failed", "新增插件实例失败"),
    ("settings.plugins.instance_deleted", "已删除插件实例"),
    (
        "settings.plugins.instance_delete_failed",
        "删除插件实例失败",
    ),
    ("settings.tab.marketplace", "集市"),
    ("settings.marketplace.title", "插件集市"),
    (
        "settings.marketplace.hint",
        "集市索引经 ed25519 签名校验，安装包校验 SHA256；v1 仅收录官方插件。刷新需要连接网络。",
    ),
    ("settings.marketplace.refresh", "刷新集市"),
    ("settings.marketplace.loading", "正在与集市通信…"),
    (
        "settings.marketplace.empty",
        "集市暂无插件（或尚未加载）；点击「刷新集市」重试。",
    ),
    ("settings.marketplace.auto_update", "自动更新集市插件"),
    (
        "settings.marketplace.auto_update_hint",
        "默认关闭。开启后刷新集市时会自动更新权限未变化的已安装插件；权限变化仍需手动确认。",
    ),
    ("settings.marketplace.auto_update_saved", "自动更新设置已保存"),
    ("settings.marketplace.auto_update_failed", "保存自动更新设置失败"),
    ("settings.marketplace.state.not_installed", "未安装"),
    ("settings.marketplace.state.installed", "已安装"),
    ("settings.marketplace.state.update", "可更新（当前 {version}）"),
    ("settings.marketplace.install", "安装"),
    ("settings.marketplace.update", "更新"),
    ("settings.marketplace.uninstall", "卸载"),
    ("settings.marketplace.permissions", "网络权限"),
    ("settings.marketplace.hosts", "域名"),
    (
        "settings.marketplace.dynamic_hosts",
        "配置派生域名（你在配置中填写的服务器）",
    ),
    ("settings.marketplace.methods", "HTTP 方法"),
    ("settings.marketplace.no_hosts", "无"),
    (
        "settings.marketplace.password_fields",
        "需要填写的敏感配置（DPAPI 加密存储）",
    ),
    ("settings.marketplace.no_password_fields", "无"),
    (
        "settings.marketplace.prepared_hint",
        "安装包已下载并通过 SHA256 校验，请确认权限后安装。",
    ),
    ("settings.marketplace.confirm_title", "确认安装 {name} {version}"),
    ("settings.marketplace.confirm_install", "确认安装"),
    ("settings.marketplace.cancel", "取消"),
    (
        "settings.marketplace.uninstall_confirm",
        "确认卸载 {name}？将删除插件包与安装记录，保留配置与状态数据。",
    ),
    ("settings.marketplace.uninstall_yes", "确认卸载"),
    ("settings.marketplace.installed", "已安装 {name} {version}"),
    ("settings.marketplace.updated", "已更新 {name} 到 {version}"),
    ("settings.marketplace.uninstalled", "已卸载 {name}"),
    (
        "settings.marketplace.auto_update_skipped",
        "插件 {id} 的权限有变化，已跳过自动更新，请手动确认",
    ),
    ("settings.marketplace.install_failed", "集市安装失败"),
    ("settings.marketplace.failed", "集市操作失败"),
    (
        "settings.marketplace.error.fetch",
        "无法连接集市（离线或网络错误）",
    ),
    ("settings.marketplace.error.public_key", "集市公钥不可用"),
    (
        "settings.marketplace.error.signature",
        "索引签名校验失败，已拒绝加载",
    ),
    ("settings.marketplace.error.index", "集市索引无效"),
    ("settings.marketplace.error.too_large", "集市响应超过大小上限"),
    ("settings.marketplace.error.download", "安装包下载失败"),
    ("settings.marketplace.error.size", "安装包大小与索引不一致"),
    ("settings.marketplace.error.checksum", "安装包 SHA256 校验失败"),
    ("settings.marketplace.error.package", "安装包内容校验失败"),
    ("settings.marketplace.error.install", "安装失败"),
    ("settings.marketplace.error.uninstall", "卸载失败"),
    ("settings.marketplace.error.not_installed", "插件未安装"),
    ("settings.marketplace.error.registry", "读取已安装插件失败"),
    ("settings.marketplace.error.unknown", "集市操作失败"),
    ("settings.keyhint", "按键提示"),
    (
        "settings.keyhint.hint",
        "由指定按键或组合键触发的轻量反馈气泡，默认关闭。",
    ),
    ("settings.keyhint.enabled", "启用按键提示"),
    (
        "settings.keyhint.global_hint",
        "关闭时不安装键盘钩子；只做组合键匹配，不记录、不落盘任何按键内容。",
    ),
    ("settings.keyhint.presets", "预设"),
    ("settings.keyhint.preset.copy", "Ctrl+C（复制）"),
    ("settings.keyhint.preset.save", "Ctrl+S（保存）"),
    ("settings.keyhint.preset.caps_lock", "Caps Lock（大写状态）"),
    ("settings.keyhint.preset.insert", "Insert（插入/改写）"),
    ("settings.keyhint.text_hint", "提示文案"),
    (
        "settings.keyhint.state_hint",
        "用 {state} 表示切换后的状态",
    ),
    ("settings.keyhint.custom", "自定义规则"),
    (
        "settings.keyhint.custom_hint",
        "最多 20 条；组合键写法如 Ctrl+Alt+P、Shift+F1，需完整精确匹配。",
    ),
    ("settings.keyhint.custom_chord_hint", "如 Ctrl+Alt+P"),
    (
        "settings.keyhint.custom_invalid",
        "组合键或文案无效，本条不会触发",
    ),
    ("settings.keyhint.custom_add", "添加规则"),
    ("settings.keyhint.custom_remove", "删除"),
    (
        "settings.keyhint.custom_full",
        "自定义规则已达 20 条上限",
    ),
    ("settings.keyhint.custom_default_text", "自定义提示"),
    (
        "settings.keyhint.throttle_hint",
        "同一规则 2 秒内只提示一次；气泡为可丢弃类型，不响铃、不入历史，队列满时优先丢弃。",
    ),
    (
        "settings.keyhint.admin_hint",
        "已知限制：以管理员权限运行的窗口内，按键监听不到（Windows 对低级键盘钩子的限制）。",
    ),
    ("bubble.test.title", "测试通知"),
    (
        "bubble.test.body",
        "这是一条提醒级气泡：悬停暂停计时，点击动作按钮打开链接，整卡点击执行主动作。",
    ),
    ("bubble.system.test.title", "系统通知测试"),
    (
        "bubble.system.test.body",
        "这是通过 WinRT Toast 发送的系统通知：点击应打开设置窗口；系统通知不可用时自动回退为托盘气泡。",
    ),
    ("bubble.test.action.repo", "项目主页"),
    ("bubble.test.action.issue", "工单 #4"),
    ("bubble.test.warning.title", "测试警告"),
    (
        "bubble.test.warning.body",
        "警告级气泡默认显示 10 秒，时长可在外观设置中调整；点右上角 × 立即移除。",
    ),
    ("bubble.test.urgent.title", "测试紧急"),
    (
        "bubble.test.urgent.body",
        "紧急级气泡常驻直到手动关闭，悬停不会暂停或改变常驻语义。",
    ),
    ("bubble.close", "关闭"),
    ("settings.version", "版本"),
    ("settings.tab.about", "关于与更新"),
    ("settings.about", "关于"),
    ("settings.about.author", "作者"),
    ("settings.about.email", "邮箱"),
    ("settings.update", "应用更新"),
    ("settings.update.current_version", "当前版本"),
    ("settings.update.channel", "更新通道"),
    ("settings.update.channel.badge", "稳定通道"),
    (
        "settings.update.channel_hint",
        "仅提供稳定通道，自动接收正式版本。",
    ),
    ("settings.update.auto_check", "自动检查更新"),
    (
        "settings.update.auto_check_hint",
        "启动 5 分钟后首次检查，此后每 6 小时检查一次；也可随时手动检查。",
    ),
    ("settings.update.auto_download", "后台自动下载"),
    (
        "settings.update.auto_download_hint",
        "关闭后只提示新版本，由你确认后再下载；下载始终校验签名与 SHA256。",
    ),
    ("settings.update.status", "状态"),
    ("settings.update.phase.idle", "尚未检查"),
    ("settings.update.phase.checking", "正在检查…"),
    ("settings.update.phase.up_to_date", "已是最新版本"),
    ("settings.update.phase.available", "发现新版本，等待下载"),
    ("settings.update.phase.downloading", "正在下载…"),
    ("settings.update.phase.verifying", "正在校验…"),
    ("settings.update.phase.ready", "新版本已就绪，重启后安装"),
    ("settings.update.phase.skipped", "已跳过此版本"),
    ("settings.update.phase.failed", "更新检查失败"),
    ("settings.update.latest_version", "最新版本"),
    ("settings.update.notes", "更新说明"),
    ("settings.update.no_notes", "（无更新说明）"),
    ("settings.update.last_checked", "上次检查"),
    ("settings.update.never_checked", "从未检查"),
    ("settings.update.check_now", "立即检查"),
    ("settings.update.download_now", "下载更新"),
    ("settings.update.download_progress", "{downloaded} / {total}（{percent}%）"),
    ("settings.update.skip_version", "跳过此版本"),
    ("settings.update.clear_skipped", "不再跳过"),
    ("settings.update.skipped_prefix", "已跳过版本"),
    ("settings.update.restart_install", "重启并安装"),
    (
        "settings.update.restart_hint",
        "点击后应用退出，更新助手在后台替换 exe 并重新启动；替换失败会自动回滚旧版。",
    ),
    (
        "settings.update.debug_blocked",
        "调试构建禁止替换正在运行的 exe；设置 BUBBLETOOL_ALLOW_DEBUG_UPDATE=1 后可手工验证。",
    ),
    ("settings.update.error", "错误"),
    ("settings.update.checked", "已开始检查更新"),
    ("settings.update.download_started", "已开始下载更新"),
    ("settings.update.not_ready", "没有已下载完成的更新"),
    ("settings.update.skipped_saved", "已跳过该版本"),
    ("settings.update.skip_cleared", "已取消跳过该版本"),
    (
        "settings.update.install_failed",
        "无法启动更新助手",
    ),
    ("update.notify.ready.title", "新版本已就绪"),
    (
        "update.notify.ready.body",
        "BubbleTool {version} 已下载并通过校验，点击【重启软件】立即完成升级。",
    ),
    ("update.notify.action.restart", "重启软件"),
    ("update.notify.available.title", "发现新版本"),
    (
        "update.notify.available.body",
        "BubbleTool {version} 可以更新，请在设置窗口的关于与更新页下载。",
    ),
    ("settings.saved", "设置已保存"),
    ("settings.autostart_failed", "开机自启设置失败"),
    ("settings.persist_failed", "设置保存失败"),
    (
        "settings.close_hint",
        "关闭窗口后程序仍在托盘运行，可从托盘菜单退出。",
    ),
    ("tray.menu.preview", "监控预览"),
    ("tray.menu.pause", "暂停通知"),
    ("tray.menu.pause.one_hour", "暂停 1 小时"),
    ("tray.menu.pause.today", "暂停今天"),
    ("tray.menu.pause.resume", "恢复通知"),
    ("tray.menu.history", "通知历史"),
    ("tray.menu.settings", "设置"),
    ("tray.menu.check_updates", "检查更新"),
    ("tray.menu.exit", "退出"),
    ("tray.tooltip.paused_until", "已暂停至"),
    ("tray.tooltip.schedule", "计划免打扰"),
    ("tray.pause.saved_until", "已暂停通知至"),
    ("tray.pause.resumed", "已恢复通知"),
    (
        "single_instance.failed",
        "气泡工具已在运行，但暂时无法唤出设置窗口。\n请稍后重试。",
    ),
    ("notification.performance.cpu.title", "CPU 占用过高"),
    (
        "notification.performance.cpu.body",
        "CPU 使用率 {current}%，已持续 {minutes} 分钟不低于 {threshold}%。",
    ),
    ("notification.performance.memory.title", "内存占用过高"),
    (
        "notification.performance.memory.body",
        "内存使用率 {current}%，已持续 {minutes} 分钟不低于 {threshold}%。",
    ),
    ("notification.performance.disk.title", "磁盘剩余空间不足"),
    (
        "notification.performance.disk.body",
        "系统盘剩余 {free}%，低于 {threshold}% 的提醒阈值，请清理磁盘。",
    ),
    ("notification.battery.low.title", "电量不足"),
    (
        "notification.battery.low.body",
        "当前电量 {current}%，已达到或低于 {threshold}% 的警告阈值，请及时充电。",
    ),
    ("notification.battery.critical.title", "电量严重不足"),
    (
        "notification.battery.critical.body",
        "当前电量 {current}%，已达到或低于 {threshold}% 的紧急阈值，请立即充电。",
    ),
    ("status.card.performance.title", "性能"),
    ("status.card.battery.title", "电量"),
    ("status.card.cpu", "CPU"),
    ("status.card.memory", "内存"),
    ("status.card.disk", "磁盘"),
    ("status.card.network", "网络"),
    ("status.card.battery.level", "电量"),
    ("status.card.battery.state", "状态"),
    ("status.card.battery.charging", "充电中"),
    ("status.card.battery.discharging", "使用电池"),
    ("status.card.battery.none", "无电池"),
    ("status.card.value.unavailable", "--"),
    ("status.card.memory.value", "{used} / {total}（{percent}%）"),
    ("status.card.disk.value", "{free} 可用（{percent}%）"),
    ("status.card.network.value", "↓ {down}  ↑ {up}"),
    ("preview.title", "监控预览"),
    ("preview.refresh", "刷新"),
    ("preview.close", "关闭"),
    ("preview.manage_cards", "管理卡片"),
    ("preview.footer_title", "保持专注，一切尽在掌握"),
    ("preview.footer_subtitle", "高效工作，从桌面开始"),
    ("preview.cards_hidden", "暂无显示的卡片"),
    (
        "preview.cards_hidden_hint",
        "预览卡片已全部隐藏，可在设置中逐项开启；采集与提醒不受影响。"
    ),
    ("preview.empty", "尚未采集"),
    (
        "preview.empty_hint",
        "系统指标每秒自动采样；稍候会自动出现，或点击刷新立即采集。"
    ),
    ("preview.last_refresh", "上次刷新 {time}"),
    ("preview.paused", "通知已暂停"),
    ("preview.card_hint", "点击卡片进入对应设置"),
    ("preview.tone.neutral", "正常"),
    ("preview.tone.good", "良好"),
    ("preview.tone.warning", "注意"),
    ("preview.tone.critical", "严重"),
    ("preview.open_console", "打开控制台"),
    ("performance_console.title", "性能控制台"),
    ("performance_console.local_device", "本机"),
    ("performance_console.open_settings_hint", "性能设置"),
    ("performance_console.close_hint", "关闭"),
    ("performance_console.tab.overview", "总览"),
    ("performance_console.tab.cpu", "CPU"),
    ("performance_console.tab.gpu", "显卡"),
    ("performance_console.tab.memory", "内存"),
    ("performance_console.tab.disk", "磁盘"),
    ("performance_console.tab.network", "网络"),
    ("performance_console.unavailable", "不可用"),
    ("performance_console.detail", "详情"),
    ("performance_console.cpu", "CPU"),
    ("performance_console.gpu", "显卡"),
    ("performance_console.memory", "内存"),
    ("performance_console.frequency", "频率"),
    ("performance_console.temperature", "温度"),
    ("performance_console.cores", "核心数"),
    ("performance_console.vram", "显存"),
    ("performance_console.used", "已用"),
    ("performance_console.total", "总量"),
    ("performance_console.available", "可用"),
    ("performance_console.disk", "磁盘"),
    ("performance_console.network", "网络"),
    ("performance_console.download", "下载"),
    ("performance_console.upload", "上传"),
    ("performance_console.link_speed", "链路速率"),
    ("performance_console.processes", "程序排行"),
    ("performance_console.process_disabled", "进程排行已在设置中关闭"),
    ("performance_console.process_empty", "暂无进程数据"),
    ("performance_console.no_gpu", "未检测到独立显卡"),
    ("performance_console.back", "返回"),
    ("performance_console.cpu_usage", "CPU 使用率"),
    ("performance_console.gpu_usage", "显卡使用率"),
    ("performance_console.memory_usage", "内存使用率"),
    ("performance_console.per_core", "每核占用"),
    ("nacos_console.title", "Nacos 控制台"),
    ("nacos_console.empty", "暂无服务数据"),
    (
        "nacos_console.empty_hint",
        "启用 Nacos 插件并完成首次采集后，服务与实例会显示在这里。"
    ),
    ("nacos_console.alias_action", "备注"),
    ("nacos_console.alias_hover", "点击配置备注名"),
    ("nacos_console.footer_connected", "已连接到 Nacos 集群"),
    ("nacos_console.footer_counts", "服务 {services} · 实例 {instances} · 健康 {online}"),
    ("nacos_console.no_refresh", "暂无"),
    ("nacos_console.refresh", "刷新"),
    ("nacos_console.refresh_hint", "刷新 (F5)"),
    ("nacos_console.open_web_hint", "打开网页控制台"),
    ("nacos_console.open_settings_hint", "Nacos 监控设置"),
    ("nacos_console.pin", "置顶"),
    ("nacos_console.unpin", "取消置顶"),
    (
        "nacos_console.alias_hint",
        "备注名保存在插件配置中，只影响本机展示与提醒文案。"
    ),
    ("jenkins_console.title", "Jenkins 控制台"),
    ("jenkins_console.empty", "暂无构建数据"),
    (
        "jenkins_console.empty_hint",
        "启用 Jenkins 插件并完成首次采集后，构建明细会显示在这里。"
    ),
    ("jenkins_console.no_refresh", "暂无"),
    ("jenkins_console.refresh_hint", "刷新 (F5)"),
    ("jenkins_console.open_web_hint", "打开网页控制台"),
    ("jenkins_console.open_settings_hint", "Jenkins 监控设置"),
    (
        "jenkins_console.trigger_disabled",
        "未开启快捷触发，请在插件配置中启用。"
    ),
    ("jenkins_console.quick_group", "后端"),
    ("jenkins_console.quick_group_web", "前端"),
    ("jenkins_console.quick_test", "测试"),
    ("jenkins_console.quick_main", "生产"),
    ("jenkins_console.building", "构建中"),
    ("jenkins_console.never_built", "未构建"),
    (
        "jenkins_console.time_line",
        "开始 {start} · 用时 {duration}"
    ),
    (
        "jenkins_console.duration_minutes",
        "{minutes} 分 {seconds} 秒"
    ),
    ("jenkins_console.duration_seconds", "{seconds} 秒"),
    ("jenkins_console.confirm_main_title", "生产环境构建确认"),
    (
        "jenkins_console.confirm_main_body",
        "即将触发生产环境构建任务，请确认本次操作。"
    ),
    ("jenkins_console.confirm_row_project", "项目"),
    ("jenkins_console.confirm_row_branch", "分支"),
    ("jenkins_console.confirm_row_params", "构建参数"),
    ("jenkins_console.confirm_params_backend", "全量部署 · 后端"),
    ("jenkins_console.confirm_params_frontend", "全量部署 · 前端"),
    ("jenkins_console.confirm_ok", "确认构建"),
    ("jenkins_console.confirm_cancel", "取消"),
    ("jenkins_console.confirm_inline", "确认生产 {service}"),
    ("jenkins_console.action_failed_title", "Jenkins 操作失败"),
    ("jenkins_console.timeout_title", "Jenkins 构建超时"),
    (
        "jenkins_console.timeout_body",
        "{project}（{branch}）已构建超过 {minutes} 分钟仍未结束"
    ),
    ("jenkins_console.timeout_action", "打开控制台"),
    ("preview.service_port", "端口"),
    ("preview.service_online_count", "在线"),
    ("preview.instance_weight", "权重"),
    ("preview.instance_offline", "离线"),
    ("preview.alias_hint", "点击实例行编辑备注名"),
    ("preview.alias_placeholder", "备注名"),
    ("preview.alias_save", "保存"),
    ("preview.alias_cancel", "取消"),
    ("preview.nacos.expand_hint", "点击标题展开服务与实例"),
    ("preview.nacos.collapse_hint", "点击标题收起服务与实例"),
    ("preview.card.expand_hint", "点击卡片展开"),
    ("preview.card.collapse_hint", "点击卡片收起"),
    ("preview.recent_notifications", "最近通知"),
    ("preview.no_notifications", "暂无通知"),
    ("preview.recent.just_now", "刚刚"),
    ("preview.recent.minutes_ago", "{n} 分钟前"),
    ("preview.recent.hours_ago", "{n} 小时前"),
    ("preview.recent.days_ago", "{n} 天前"),
    ("preview.instance_online_action", "上线"),
    ("preview.instance_offline_action", "下线"),
    ("preview.instance_confirm_online", "确认上线"),
    ("preview.instance_confirm_offline", "确认下线"),
    ("preview.operation_pending", "操作中…"),
    ("preview.operation_success", "操作成功"),
    ("preview.operation_failed_title", "Nacos 操作失败"),
    ("preview.operation_failed", "操作失败：{message}"),
    ("preview.operation_write_disabled", "未开启上下线操作，请在插件配置中启用"),
    (
        "preview.no_plugins",
        "暂无插件卡片，点击打开插件设置"
    ),
    (
        "preview.no_plugins_hint",
        "安装并启用插件后，插件数据会显示在预览面板"
    ),
    ("settings.tab.minibar", "迷你条"),
    ("settings.minibar", "迷你条"),
    ("settings.minibar.enabled", "启用迷你条"),
    (
        "settings.minibar.hint",
        "贴主屏底部或嵌入 Win11 任务栏，置顶且不抢焦点；点击整条打开预览面板。"
    ),
    ("settings.minibar.embed", "嵌入任务栏（Win11 实验性）"),
    (
        "settings.minibar.embed_hint",
        "Win11：把迷你条放进任务栏「小组件与开始按钮之间」的空白区，自动跟随任务栏显隐、位置与 DPI；失败时回退悬浮。"
    ),
    ("settings.minibar.taskbar_position", "任务栏位置"),
    (
        "settings.minibar.taskbar_position_hint",
        "左侧贴小组件按钮，右侧贴开始按钮；默认右侧，避开其它驻留任务栏左侧的工具。"
    ),
    ("settings.minibar.taskbar_position.left", "左侧"),
    ("settings.minibar.taskbar_position.right", "右侧"),
    (
        "settings.minibar.embed_unsupported",
        "当前系统仅支持悬浮模式：任务栏嵌入需要 Windows 11。"
    ),
    (
        "settings.minibar.embed.fallback.unsupported",
        "未嵌入任务栏：当前系统仅支持悬浮模式。"
    ),
    (
        "settings.minibar.embed.fallback.taskbar",
        "未找到任务栏，已回退悬浮；explorer 重启后可重新打开嵌入开关重试。"
    ),
    (
        "settings.minibar.embed.fallback.layout",
        "无法读取任务栏按钮布局，已回退悬浮；系统更新后任务栏结构变化可能导致此问题。"
    ),
    (
        "settings.minibar.embed.fallback.vertical",
        "任务栏为纵向排列（屏幕左侧/右侧），暂不支持嵌入，已回退悬浮。"
    ),
    (
        "settings.minibar.embed.fallback.narrow",
        "任务栏空白区不足，已回退悬浮。"
    ),
    (
        "settings.minibar.embed.fallback.attach",
        "嵌入任务栏失败，已回退悬浮。"
    ),
    ("settings.minibar.items", "显示项（按顺序）"),
    ("settings.minibar.move_up", "上移"),
    ("settings.minibar.move_down", "下移"),
    (
        "settings.minibar.items_hint",
        "勾选需要显示的指标，用 ↑ ↓ 调整顺序；全部取消时迷你条只显示提示，仍可点击打开预览。"
    ),
    ("settings.minibar.style", "文字与颜色"),
    (
        "settings.minibar.auto_color_hint",
        "悬浮模式按系统主题、任务栏覆盖按任务栏明暗自动选择黑/白文字。"
    ),
    ("settings.minibar.auto_color", "自动反色"),
    ("settings.minibar.opacity", "不透明度"),
    (
        "settings.minibar.opacity_hint",
        "迷你条文字整体不透明度，0–100%，默认 100%。"
    ),
    ("settings.minibar.refresh", "刷新频率"),
    (
        "settings.minibar.refresh_hint",
        "系统指标采样与迷你条重绘间隔，1–10 秒，默认 2 秒。"
    ),
    ("settings.minibar.font_family", "字体"),
    (
        "settings.minibar.font_family_hint",
        "来自系统已安装字体，默认 JetBrains Mono；字体缺失时回退内置字体。"
    ),
    ("settings.minibar.font_size", "字号"),
    (
        "settings.minibar.font_size_hint",
        "迷你条文字大小，范围 9–16 pt，调整后立即生效。"
    ),
    ("settings.minibar.text_colors", "文字颜色（逐项）"),
    (
        "settings.minibar.text_colors_hint",
        "勾选「自定义」后选择颜色，优先于自动反色；未勾选时跟随自动反色。"
    ),
    (
        "settings.minibar.text_colors_empty",
        "暂无显示项，勾选显示项后可单独设置颜色。"
    ),
    ("settings.minibar.color_custom", "自定义"),
    ("minibar.item.weather", "天气"),
    ("minibar.item.ai_balance", "AI 余额"),
    ("minibar.item.todos", "待办"),
    ("minibar.item.nacos", "Nacos"),
    ("minibar.item.jenkins", "Jenkins"),
    ("minibar.tooltip", "点击打开监控预览"),
    ("minibar.no_items", "未选择显示项"),
];

/// 取带占位符的文案并替换 `{name}`，用于带数值的通知正文。
pub fn fill(key: &'static str, args: &[(&str, &str)]) -> String {
    let mut text = t(key).to_owned();
    for (name, value) in args {
        text = text.replace(&format!("{{{name}}}"), value);
    }
    text
}

/// 取文案；缺少 key 时在调试构建下触发断言，发布构建回退为 key 本身。
pub fn t(key: &'static str) -> &'static str {
    match ZH_CN.iter().find(|(candidate, _)| *candidate == key) {
        Some((_, text)) => text,
        None => {
            debug_assert!(false, "缺少 i18n 文案：{key}");
            key
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn zh_cn_keys_are_unique_and_non_empty() {
        let mut seen = HashSet::new();
        for (key, text) in ZH_CN {
            assert!(!key.is_empty(), "key 不能为空");
            assert!(!text.is_empty(), "文案不能为空：{key}");
            assert!(seen.insert(*key), "重复的 key：{key}");
        }
    }

    #[test]
    fn lookup_returns_zh_cn_text_for_every_key() {
        for (key, text) in ZH_CN {
            assert_eq!(t(key), *text);
        }
    }

    #[test]
    fn core_keys_have_expected_copy() {
        assert_eq!(t("app.name"), "气泡工具 Bubble Tool");
        assert_eq!(t("settings.general.autostart"), "开机自启");
        assert_eq!(t("tray.menu.exit"), "退出");
        assert_eq!(t("tray.menu.settings"), "设置");
        assert_eq!(t("settings.notification.send_test"), "发送测试通知");
        assert_eq!(t("bubble.test.title"), "测试通知");
    }

    #[test]
    fn preview_cards_page_is_named_tray_monitor_preview() {
        assert_eq!(t("settings.tab.preview_cards"), "托盘监控预览");
        assert_eq!(t("settings.preview_cards"), "托盘监控预览");
        assert_eq!(t("settings.preview_cards.visible"), "可见性");
        assert_eq!(t("settings.preview_cards.default_expanded"), "默认展开");
        assert_eq!(t("settings.preview_cards.drag"), "拖动排序");
        assert_eq!(t("settings.preview_cards.reset_order"), "恢复默认排序");
    }

    #[test]
    fn every_anchor_has_label_copy() {
        for anchor in crate::ui::bubble::layout::Anchor::ALL {
            let label = t(anchor.label_key());
            assert!(!label.is_empty(), "{anchor:?}");
        }
        assert_eq!(t("anchor.bottom_right"), "右下");
        assert_eq!(t("anchor.center"), "中心");
    }

    #[test]
    fn appearance_keys_are_present() {
        for key in [
            "settings.appearance",
            "settings.appearance.anchor",
            "settings.appearance.anchor_hint",
            "settings.appearance.follow_cursor_monitor",
            "settings.appearance.follow_cursor_hint",
            "settings.appearance.opacity",
            "settings.appearance.opacity_hint",
            "settings.appearance.bubble_capacity",
            "settings.appearance.bubble_capacity_hint",
            "settings.appearance.font_family",
            "settings.appearance.font_family_hint",
            "settings.appearance.font_size",
            "settings.appearance.font_size_hint",
            "settings.appearance.bubble_style",
            "settings.appearance.bubble_style_hint",
            "bubble_style.native",
            "bubble_style.frosted",
            "bubble_style.ink",
            "bubble_style.sakura",
            "bubble_style.aurora",
            "bubble_style.obsidian",
            "bubble_style.cream",
            "bubble_style.neon",
            "bubble_style.pixel",
            "settings.appearance.preview",
            "settings.appearance.preview.hint",
            "settings.appearance.preview.sample_title",
            "settings.appearance.preview.sample_body",
            "settings.appearance.preview.duration_label",
            "settings.appearance.preview.duration_urgent",
            "unit.percent",
            "unit.seconds",
            "unit.bars",
        ] {
            assert!(!t(key).is_empty(), "{key}");
        }
    }

    #[test]
    fn test_bubble_copy_mentions_actions_and_severities() {
        for key in [
            "bubble.test.action.repo",
            "bubble.test.action.issue",
            "bubble.test.warning.title",
            "bubble.test.warning.body",
            "bubble.test.urgent.title",
            "bubble.test.urgent.body",
        ] {
            assert!(!t(key).is_empty(), "{key}");
        }
    }

    #[test]
    fn removed_general_copy_keys_are_absent() {
        for key in [
            "settings.notification.system_test",
            "settings.notification.system_sent",
            "settings.notification.merge_demo",
            "settings.notification.cooldown_demo",
            "settings.notification.queue_demo",
            "settings.notification.demo_hint",
            "settings.notification.demo_sent",
            "settings.notification.demo_failed",
            "bubble.demo.merge.title",
            "bubble.demo.merge.body",
            "bubble.demo.cooldown.title",
            "bubble.demo.cooldown.body",
            "bubble.demo.queue.title",
            "bubble.demo.queue.body",
            "settings.group.paths",
            "settings.general.data_dir",
            "settings.general.logs_dir",
            "settings.open",
            "settings.open_failed",
        ] {
            assert!(
                ZH_CN.iter().all(|(candidate, _)| *candidate != key),
                "通用页已移除的文案不应保留：{key}"
            );
        }
    }

    #[test]
    fn channel_preference_keys_are_present() {
        for key in [
            "settings.notification.channel",
            "settings.notification.channel.auto",
            "settings.notification.channel.bubble",
            "settings.notification.channel.system",
            "settings.notification.channel_hint",
            "settings.notification.toast_silent",
            "settings.notification.toast_silent_hint",
            "bubble.system.test.title",
            "bubble.system.test.body",
        ] {
            assert!(!t(key).is_empty(), "{key}");
        }
        assert_eq!(t("settings.notification.channel.system"), "仅系统通知");
    }

    #[test]
    fn history_page_keys_are_present() {
        for key in [
            "settings.tab.general",
            "history.title",
            "history.count_prefix",
            "history.count_suffix",
            "history.limit_hint",
            "history.filter",
            "history.filter.all",
            "history.clear",
            "history.clear_confirm",
            "history.clear_yes",
            "history.clear_no",
            "history.cleared",
            "history.clear_failed",
            "history.column.time",
            "history.column.severity",
            "history.column.source",
            "history.column.title",
            "history.column.title_source",
            "history.column.status",
            "history.corrupt",
            "history.unreadable",
            "history.skipped_lines",
            "history.channel.bubble",
            "history.channel.system",
            "history.channel.suppressed",
            "history.reason.cooldown",
            "history.reason.overflow",
            "history.reason.manual_pause",
            "history.reason.schedule",
            "history.reason.lock_screen",
            "history.reason.fullscreen",
            "history.reason.system_failed",
            "history.empty",
            "severity.reminder",
            "severity.warning",
            "severity.urgent",
        ] {
            assert!(!t(key).is_empty(), "{key}");
        }
    }

    #[test]
    fn every_severity_has_label_copy() {
        use crate::core::notify::Severity;
        for severity in [Severity::Reminder, Severity::Warning, Severity::Urgent] {
            let label = t(severity.label_key());
            assert!(!label.is_empty(), "{severity:?}");
            assert_ne!(label, severity.label_key(), "文案应命中中文表");
        }
        assert_eq!(t(Severity::Warning.label_key()), "警告");
    }

    #[test]
    fn menu_keys_are_all_present() {
        for key in [
            "tray.menu.preview",
            "tray.menu.pause",
            "tray.menu.history",
            "tray.menu.settings",
            "tray.menu.check_updates",
            "tray.menu.exit",
            "tray.menu.pause.one_hour",
            "tray.menu.pause.today",
            "tray.menu.pause.resume",
            "tray.tooltip.paused_until",
            "tray.tooltip.schedule",
            "tray.pause.saved_until",
            "tray.pause.resumed",
        ] {
            assert!(!t(key).is_empty(), "{key}");
        }
    }

    #[test]
    fn dnd_keys_are_present() {
        for key in [
            "settings.tab.dnd",
            "settings.dnd",
            "settings.dnd.status",
            "settings.dnd.paused_until",
            "settings.dnd.not_paused",
            "settings.dnd.in_schedule",
            "settings.dnd.locked",
            "settings.dnd.fullscreen",
            "settings.dnd.resume",
            "settings.dnd.schedule_enabled",
            "settings.dnd.schedule_start",
            "settings.dnd.schedule_end",
            "settings.dnd.schedule_hint",
            "unit.hour",
            "unit.minute",
        ] {
            assert!(!t(key).is_empty(), "{key}");
        }
    }

    #[test]
    fn fill_replaces_named_placeholders() {
        let text = fill(
            "notification.performance.cpu.body",
            &[("current", "96"), ("minutes", "5"), ("threshold", "90")],
        );
        assert_eq!(text, "CPU 使用率 96%，已持续 5 分钟不低于 90%。");
        assert!(!text.contains('{'), "{text}");
    }

    #[test]
    fn performance_settings_keys_are_present() {
        for key in [
            "settings.tab.performance",
            "settings.performance",
            "settings.performance.hint",
            "settings.performance.cpu_threshold",
            "settings.performance.memory_threshold",
            "settings.performance.sustain",
            "settings.performance.disk_free",
            "settings.performance.battery_warn",
            "settings.performance.battery_urgent",
            "settings.performance.temperature_monitoring",
            "settings.performance.temperature_monitoring_hint",
            "settings.performance.process_ranking",
            "settings.performance.process_ranking_hint",
            "settings.performance.console",
            "settings.performance.console_hint",
            "unit.minutes",
        ] {
            assert!(!t(key).is_empty(), "{key}");
        }
    }

    #[test]
    fn performance_console_keys_are_present() {
        for key in [
            "performance_console.title",
            "performance_console.local_device",
            "performance_console.open_settings_hint",
            "performance_console.close_hint",
            "performance_console.tab.overview",
            "performance_console.tab.cpu",
            "performance_console.tab.gpu",
            "performance_console.tab.memory",
            "performance_console.tab.disk",
            "performance_console.tab.network",
            "performance_console.unavailable",
            "performance_console.detail",
            "performance_console.cpu",
            "performance_console.gpu",
            "performance_console.memory",
            "performance_console.frequency",
            "performance_console.temperature",
            "performance_console.cores",
            "performance_console.vram",
            "performance_console.used",
            "performance_console.total",
            "performance_console.available",
            "performance_console.disk",
            "performance_console.network",
            "performance_console.download",
            "performance_console.upload",
            "performance_console.link_speed",
            "performance_console.processes",
            "performance_console.process_disabled",
            "performance_console.process_empty",
            "performance_console.no_gpu",
            "performance_console.back",
            "performance_console.cpu_usage",
            "performance_console.gpu_usage",
            "performance_console.memory_usage",
            "performance_console.per_core",
            "unit.celsius",
        ] {
            assert!(!t(key).is_empty(), "{key}");
        }
    }

    #[test]
    fn split_settings_page_keys_are_present() {
        for key in [
            "settings.tab.dnd",
            "settings.tab.performance",
            "settings.nav.group.notifications",
            "settings.nav.group.monitoring",
        ] {
            assert!(!t(key).is_empty(), "{key}");
        }
        assert_eq!(t("settings.tab.dnd"), "免打扰");
        assert_eq!(t("settings.tab.performance"), "性能与电量");
    }

    #[test]
    fn performance_notification_keys_are_present() {
        for key in [
            "notification.performance.cpu.title",
            "notification.performance.cpu.body",
            "notification.performance.memory.title",
            "notification.performance.memory.body",
            "notification.performance.disk.title",
            "notification.performance.disk.body",
            "notification.battery.low.title",
            "notification.battery.low.body",
            "notification.battery.critical.title",
            "notification.battery.critical.body",
        ] {
            assert!(!t(key).is_empty(), "{key}");
        }
    }

    #[test]
    fn status_card_keys_are_present() {
        for key in [
            "status.card.performance.title",
            "status.card.battery.title",
            "status.card.cpu",
            "status.card.memory",
            "status.card.disk",
            "status.card.network",
            "status.card.battery.level",
            "status.card.battery.state",
            "status.card.battery.charging",
            "status.card.battery.discharging",
            "status.card.battery.none",
            "status.card.value.unavailable",
            "status.card.memory.value",
            "status.card.disk.value",
            "status.card.network.value",
        ] {
            assert!(!t(key).is_empty(), "{key}");
        }
    }

    #[test]
    fn preview_keys_are_present() {
        for key in [
            "preview.title",
            "preview.refresh",
            "preview.close",
            "preview.manage_cards",
            "preview.cards_hidden",
            "preview.cards_hidden_hint",
            "preview.empty",
            "preview.empty_hint",
            "preview.last_refresh",
            "preview.paused",
            "preview.card_hint",
            "preview.alias_hint",
            "preview.alias_placeholder",
            "preview.alias_save",
            "preview.alias_cancel",
            "preview.nacos.expand_hint",
            "preview.nacos.collapse_hint",
            "preview.card.expand_hint",
            "preview.card.collapse_hint",
            "preview.recent_notifications",
            "preview.no_notifications",
            "preview.recent.just_now",
            "preview.recent.minutes_ago",
            "preview.recent.hours_ago",
            "preview.recent.days_ago",
            "preview.instance_online_action",
            "preview.instance_offline_action",
            "preview.instance_confirm_online",
            "preview.instance_confirm_offline",
            "preview.operation_pending",
            "preview.operation_success",
            "preview.operation_failed_title",
            "preview.operation_failed",
            "preview.operation_write_disabled",
            "preview.tone.neutral",
            "preview.tone.good",
            "preview.tone.warning",
            "preview.tone.critical",
            "preview.no_plugins",
            "preview.no_plugins_hint",
            "settings.performance",
        ] {
            assert!(!t(key).is_empty(), "{key}");
        }
        assert_eq!(t("preview.title"), "监控预览");
        assert_eq!(t("preview.empty"), "尚未采集");
    }

    #[test]
    fn minibar_keys_are_present() {
        for key in [
            "settings.tab.minibar",
            "settings.minibar",
            "settings.minibar.enabled",
            "settings.minibar.hint",
            "settings.minibar.embed",
            "settings.minibar.embed_hint",
            "settings.minibar.embed_unsupported",
            "settings.minibar.embed.fallback.unsupported",
            "settings.minibar.embed.fallback.taskbar",
            "settings.minibar.embed.fallback.layout",
            "settings.minibar.embed.fallback.vertical",
            "settings.minibar.embed.fallback.narrow",
            "settings.minibar.embed.fallback.attach",
            "settings.minibar.items",
            "settings.minibar.move_up",
            "settings.minibar.move_down",
            "settings.minibar.items_hint",
            "settings.minibar.auto_color",
            "settings.minibar.auto_color_hint",
            "settings.minibar.text_colors",
            "settings.minibar.text_colors_hint",
            "settings.minibar.text_colors_empty",
            "settings.minibar.color_custom",
            "minibar.item.weather",
            "minibar.item.ai_balance",
            "minibar.item.todos",
            "minibar.item.nacos",
            "minibar.item.jenkins",
            "minibar.tooltip",
            "minibar.no_items",
        ] {
            assert!(!t(key).is_empty(), "{key}");
        }
        assert_eq!(t("settings.tab.minibar"), "迷你条");
        assert_eq!(t("minibar.item.ai_balance"), "AI 余额");
        assert_eq!(t("minibar.item.nacos"), "Nacos");
    }

    #[test]
    fn todo_keys_are_present() {
        for key in [
            "settings.tab.todos",
            "settings.todos",
            "settings.todos.hint",
            "settings.todos.add",
            "settings.todos.title",
            "settings.todos.title_hint",
            "settings.todos.due",
            "settings.todos.invalid_due",
            "settings.todos.column.done",
            "settings.todos.column.title",
            "settings.todos.column.due",
            "settings.todos.delete",
            "settings.todos.empty",
            "settings.todos.added",
            "settings.todos.add_failed",
            "settings.todos.deleted",
            "settings.todos.delete_failed",
            "settings.todos.update_failed",
            "settings.todos.corrupt",
            "settings.todos.unreadable",
            "bubble.todo.body",
            "bubble.todo.action.later_5",
            "bubble.todo.action.later_30",
            "bubble.todo.action.done",
            "unit.year",
            "unit.month",
            "unit.day",
        ] {
            assert!(!t(key).is_empty(), "{key}");
        }
        assert_eq!(t("settings.tab.todos"), "待办");
    }

    #[test]
    fn sound_keys_are_present() {
        for key in [
            "settings.tab.sound",
            "settings.sound",
            "settings.sound.hint",
            "settings.sound.reminder",
            "settings.sound.warning",
            "settings.sound.urgent",
            "settings.sound.choice.builtin",
            "settings.sound.choice.system",
            "settings.sound.choice.custom",
            "settings.sound.choice.silent",
            "settings.sound.custom_path",
            "settings.sound.custom_path_hint",
            "settings.sound.custom_missing",
            "settings.sound.volume",
            "settings.sound.volume_hint",
            "settings.sound.preview",
            "settings.sound.custom_fallback",
            "settings.sound.play_failed",
            "settings.sound.preview_hint",
        ] {
            assert!(!t(key).is_empty(), "{key}");
        }
        assert_eq!(t("settings.sound.choice.system"), "系统事件音");
    }

    #[test]
    fn plugin_keys_are_present() {
        for key in [
            "settings.tab.plugins",
            "settings.plugins.title",
            "settings.plugins.hint",
            "settings.plugins.reload",
            "settings.plugins.empty",
            "settings.plugins.enabled",
            "settings.plugins.version",
            "settings.plugins.interval",
            "settings.plugins.load_failed",
            "settings.plugins.last_error",
            "settings.plugins.last_poll",
            "settings.plugins.never_polled",
            "settings.plugins.config",
            "settings.plugins.card_expanded",
            "settings.plugins.save",
            "settings.plugins.verify_save",
            "settings.plugins.probing",
            "settings.plugins.probe.success",
            "settings.plugins.probe.unreachable",
            "settings.plugins.probe.unauthorized",
            "settings.plugins.probe.not_found",
            "settings.plugins.probe.other",
            "settings.plugins.secret_saved",
            "settings.plugins.clear_secret",
            "settings.plugins.show_password",
            "settings.plugins.select_placeholder",
            "settings.plugins.kind.declarative",
            "settings.plugins.kind.quickjs",
            "settings.plugins.config_hint",
            "settings.plugins.config_none",
            "settings.plugins.saved",
            "settings.plugins.save_failed",
            "settings.plugins.enable_failed",
            "settings.plugins.reloaded",
            "settings.plugins.reload_failed",
            "settings.plugins.weather_switched",
            "plugins.category.ai_balance",
            "plugins.category.middleware",
            "plugins.category.desc.weather",
            "plugins.category.desc.ai_balance",
            "plugins.category.desc.middleware",
            "plugins.category.weather",
            "plugins.category.other",
            "settings.cancel",
            "settings.plugins.instance_chip",
            "settings.plugins.add_instance",
            "settings.plugins.rename_instance",
            "settings.plugins.delete_instance",
            "settings.plugins.instance_name",
            "settings.plugins.instance_added",
            "settings.plugins.instance_add_failed",
            "settings.plugins.instance_deleted",
            "settings.plugins.instance_delete_failed",
        ] {
            assert!(!t(key).is_empty(), "{key}");
        }
    }

    #[test]
    fn marketplace_keys_are_present() {
        for key in [
            "settings.tab.marketplace",
            "settings.marketplace.title",
            "settings.marketplace.hint",
            "settings.marketplace.filter.all",
            "settings.marketplace.refresh",
            "settings.marketplace.loading",
            "settings.marketplace.empty",
            "settings.marketplace.auto_update",
            "settings.marketplace.auto_update_hint",
            "settings.marketplace.auto_update_saved",
            "settings.marketplace.auto_update_failed",
            "settings.marketplace.state.not_installed",
            "settings.marketplace.state.installed",
            "settings.marketplace.state.update",
            "settings.marketplace.install",
            "settings.marketplace.update",
            "settings.marketplace.uninstall",
            "settings.marketplace.permissions",
            "settings.marketplace.hosts",
            "settings.marketplace.dynamic_hosts",
            "settings.marketplace.methods",
            "settings.marketplace.no_hosts",
            "settings.marketplace.password_fields",
            "settings.marketplace.no_password_fields",
            "settings.marketplace.prepared_hint",
            "settings.marketplace.confirm_title",
            "settings.marketplace.confirm_install",
            "settings.marketplace.cancel",
            "settings.marketplace.uninstall_confirm",
            "settings.marketplace.uninstall_yes",
            "settings.marketplace.installed",
            "settings.marketplace.updated",
            "settings.marketplace.uninstalled",
            "settings.marketplace.auto_update_skipped",
            "settings.marketplace.install_failed",
            "settings.marketplace.failed",
            "settings.marketplace.error.fetch",
            "settings.marketplace.error.public_key",
            "settings.marketplace.error.signature",
            "settings.marketplace.error.index",
            "settings.marketplace.error.too_large",
            "settings.marketplace.error.download",
            "settings.marketplace.error.size",
            "settings.marketplace.error.checksum",
            "settings.marketplace.error.package",
            "settings.marketplace.error.install",
            "settings.marketplace.error.uninstall",
            "settings.marketplace.error.not_installed",
            "settings.marketplace.error.registry",
            "settings.marketplace.error.unknown",
        ] {
            assert!(!t(key).is_empty(), "{key}");
        }
        assert_eq!(t("settings.tab.marketplace"), "集市");
    }

    #[test]
    fn keyhint_keys_are_present() {
        for key in [
            "settings.tab.keyhint",
            "settings.keyhint",
            "settings.keyhint.hint",
            "settings.keyhint.enabled",
            "settings.keyhint.global_hint",
            "settings.keyhint.presets",
            "settings.keyhint.preset.copy",
            "settings.keyhint.preset.save",
            "settings.keyhint.preset.caps_lock",
            "settings.keyhint.preset.insert",
            "settings.keyhint.text_hint",
            "settings.keyhint.state_hint",
            "settings.keyhint.custom",
            "settings.keyhint.custom_hint",
            "settings.keyhint.custom_chord_hint",
            "settings.keyhint.custom_invalid",
            "settings.keyhint.custom_add",
            "settings.keyhint.custom_remove",
            "settings.keyhint.custom_full",
            "settings.keyhint.custom_default_text",
            "settings.keyhint.throttle_hint",
            "settings.keyhint.admin_hint",
            "keyhint.state.on",
            "keyhint.state.off",
            "keyhint.state.insert",
            "keyhint.state.overwrite",
        ] {
            assert!(!t(key).is_empty(), "{key}");
        }
        assert_eq!(t("settings.keyhint.preset.copy"), "Ctrl+C（复制）");
        assert_eq!(t("keyhint.state.on"), "开");
        assert_eq!(t("keyhint.state.overwrite"), "改写");
        for preset in crate::core::config::KeyHintPreset::ALL {
            assert!(!t(preset.label_key()).is_empty(), "{preset:?}");
        }
    }

    #[test]
    fn update_keys_are_present() {
        for key in [
            "settings.tab.about",
            "settings.about",
            "settings.about.author",
            "settings.about.email",
            "settings.update",
            "settings.update.current_version",
            "settings.update.channel",
            "settings.update.channel.badge",
            "settings.update.channel_hint",
            "settings.update.auto_check",
            "settings.update.auto_check_hint",
            "settings.update.auto_download",
            "settings.update.auto_download_hint",
            "settings.update.status",
            "settings.update.phase.idle",
            "settings.update.phase.checking",
            "settings.update.phase.up_to_date",
            "settings.update.phase.available",
            "settings.update.phase.downloading",
            "settings.update.phase.verifying",
            "settings.update.download_progress",
            "settings.update.phase.ready",
            "settings.update.phase.skipped",
            "settings.update.phase.failed",
            "settings.update.latest_version",
            "settings.update.notes",
            "settings.update.no_notes",
            "settings.update.last_checked",
            "settings.update.never_checked",
            "settings.update.check_now",
            "settings.update.download_now",
            "settings.update.skip_version",
            "settings.update.clear_skipped",
            "settings.update.skipped_prefix",
            "settings.update.restart_install",
            "settings.update.restart_hint",
            "settings.update.debug_blocked",
            "settings.update.error",
            "settings.update.checked",
            "settings.update.download_started",
            "settings.update.not_ready",
            "settings.update.skipped_saved",
            "settings.update.skip_cleared",
            "settings.update.install_failed",
            "update.notify.ready.title",
            "update.notify.ready.body",
            "update.notify.action.restart",
            "update.notify.available.title",
            "update.notify.available.body",
        ] {
            assert!(!t(key).is_empty(), "{key}");
        }
        assert_eq!(t("settings.tab.about"), "关于与更新");
        assert!(t("update.notify.ready.body").contains("{version}"));
    }
}
