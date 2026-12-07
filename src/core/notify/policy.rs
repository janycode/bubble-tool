//! 通知策略引擎：同源合并、冷却抑制与等待队列（plan.md §2.2、§5.3）。
//!
//! 纯逻辑、时钟由调用方以 [`Instant`] 注入；对气泡宿主的依赖收敛到
//! [`BubbleHost`]，策略本身不接触 egui 或窗口 API，便于单元测试。
//!
//! 处理顺序：
//! 1. 免打扰（手动暂停 / 计划时段 / 锁屏 / 全屏）：静默并按原因产出结果，
//!    不进入后续链路；全屏下的紧急不静默，而是跳过合并直接走系统通道；
//! 2. 同源合并（60 秒，按上次到达时间）：命中则让可见气泡计数 +1；
//!    可丢弃通知（按键提示）不参与合并，每条提示独立呈现；
//! 3. 冷却（按 dedupKey，30 分钟）：重复触发直接抑制，紧急级别豁免；
//!    可丢弃通知自带 2 秒规则节流，不叠加 30 分钟冷却；
//! 4. 立即上屏或进入等待队列（上限 20）；溢出按 droppable → 最旧提醒 →
//!    最旧警告的顺序淘汰，紧急级永不淘汰。

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use tracing::{debug, warn};

use crate::core::dnd::{DndReason, DndState};
use crate::core::notify::channel::{ChannelPreference, Delivery, NoopSystemChannel, SystemChannel};
use crate::core::notify::{Notification, Severity};

/// 策略引擎需要的气泡宿主能力。
pub trait BubbleHost {
    /// 当前可见（含正在退场但尚未回收）的气泡数。
    fn active_count(&self) -> usize;

    /// 同屏气泡容量。
    fn capacity(&self) -> usize;

    /// 是否已有该来源的气泡在屏上。
    fn has_source(&self, source: &str) -> bool;

    /// 让同源气泡合并计数 +1、重置计时并做轻微动画反馈；没有该来源时返回 false。
    fn bump(&mut self, source: &str) -> bool;

    /// 尝试显示一条气泡；宿主已满时把通知装箱退回。
    fn try_show(&mut self, notification: Notification) -> Result<(), Box<Notification>>;

    /// 该通知是否应展开为爆发（鬼畜模式）气泡。
    fn wants_burst(&self, notification: &Notification) -> bool;

    /// 该通知是否被单独静音（提醒免打扰）。
    fn is_muted(&self, notification: &Notification) -> bool;

    /// 把一条通知送入爆发队列；由宿主决定何时展开。
    fn burst(&mut self, notification: Notification);
}

/// 策略参数；默认值对应 plan.md §2.2。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PolicyConfig {
    /// 同源合并窗口。
    pub merge_window: Duration,
    /// 同一去重键的最短提醒间隔。
    pub cooldown: Duration,
    /// 等待队列上限（不含同屏可见的 3 条）。
    pub queue_capacity: usize,
}

impl Default for PolicyConfig {
    fn default() -> Self {
        Self {
            merge_window: Duration::from_secs(60),
            cooldown: Duration::from_secs(30 * 60),
            queue_capacity: 20,
        }
    }
}

/// 一次提交的处理结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// 立即占用可见槽位。
    Shown,
    /// 合并到同源可见气泡。
    Merged,
    /// 冷却期内抑制，不弹气泡（#6 接入历史）。
    CooldownSuppressed,
    /// 该提醒项被单独静音（提醒免打扰）：不弹气泡、不走系统通知，仍记历史。
    MutedReminder,
    /// 免打扰期间抑制，不弹气泡、不入队（#6 按 `reason` 记录历史）。
    SuppressedDnd { reason: DndReason },
    /// 进入等待队列；`evicted` 是为腾位置而淘汰的旧通知。
    Queued { evicted: Option<Notification> },
    /// 队列已满且没有可淘汰项，新通知被丢弃。
    DroppedOverflow,
    /// 通道偏好为「仅系统通知」或全屏下的紧急通知，已交给系统通道
    /// （含 balloon 回退）。
    SystemDelivered(Delivery),
}

/// 一次 [`Policy::pump`] 放行的结果。
#[derive(Debug, Default, PartialEq, Eq)]
pub struct PumpResult {
    /// 真正上屏的通知（不含被合并的）。
    pub delivered: Vec<Notification>,
    /// 全屏期间改走系统通道送达的排队通知（#10）。
    pub system: Vec<Notification>,
    /// 在队列里合并到已有气泡的条数。
    pub merged: usize,
}

impl PumpResult {
    /// 本次从队列取出的通知数（上屏、系统送达或合并均计入），供日志使用。
    pub fn drained(&self) -> usize {
        self.delivered.len() + self.system.len() + self.merged
    }

    /// 本次没有从队列取出任何通知。
    pub fn is_empty(&self) -> bool {
        self.delivered.is_empty() && self.system.is_empty() && self.merged == 0
    }
}

/// 通知策略引擎。
pub struct Policy<S: SystemChannel = NoopSystemChannel> {
    config: PolicyConfig,
    /// 当前免打扰状态，由 UI 线程每帧注入。
    dnd: DndState,
    /// dedupKey → 最近一次被接受（上屏或入队）的时间。
    cooldowns: HashMap<String, Instant>,
    /// 来源 → 最近一次到达时间，合并窗口以它为基准。
    last_arrival: HashMap<String, Instant>,
    /// 等待队列，FIFO。
    queue: VecDeque<Notification>,
    /// 仅系统通知的送达通道。
    system: S,
    /// 系统通知是否静音（Toast 不播放系统提示音）。
    toast_silent: bool,
}

impl Policy<NoopSystemChannel> {
    pub fn new(config: PolicyConfig) -> Self {
        Self::with_system(config, NoopSystemChannel)
    }
}

impl<S: SystemChannel> Policy<S> {
    pub fn with_system(config: PolicyConfig, system: S) -> Self {
        Self {
            config,
            dnd: DndState::OFF,
            cooldowns: HashMap::new(),
            last_arrival: HashMap::new(),
            queue: VecDeque::new(),
            system,
            toast_silent: false,
        }
    }

    /// 更新免打扰状态；变化在下一帧生效。
    pub fn set_dnd(&mut self, dnd: DndState) {
        self.dnd = dnd;
    }

    /// 更新系统通知静音偏好；由 UI 每帧同步。
    pub fn set_toast_silent(&mut self, silent: bool) {
        self.toast_silent = silent;
    }

    /// 通过系统通道送达（Toast/balloon），带上当前静音偏好。
    pub fn deliver_system(&mut self, notification: &Notification) -> Delivery {
        self.system.deliver(notification, self.toast_silent)
    }

    /// 系统通道（测试用于断言送达记录）。
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn system(&self) -> &S {
        &self.system
    }

    /// 提交一条通知，返回策略动作。
    pub fn submit(
        &mut self,
        notification: Notification,
        now: Instant,
        host: &mut impl BubbleHost,
    ) -> Outcome {
        // 免打扰排在链路最前：被静默的通知不参与合并、不留下冷却、也不入队，
        // 恢复后同一事件可以立即正常送达。
        if let Some(reason) = self.dnd.suppression_reason(notification.severity) {
            debug!(
                source = %notification.source,
                title = %notification.title,
                ?reason,
                "免打扰期间抑制通知"
            );
            return Outcome::SuppressedDnd { reason };
        }

        // 提醒免打扰：按提醒项静音，不弹气泡也不走系统通知，但仍记历史。
        // 与全局免打扰独立叠加；可丢弃通知（按键提示）本就入历史，这里保持不记。
        if host.is_muted(&notification) {
            debug!(
                source = %notification.source,
                kind = notification.reminder_key(),
                "提醒项已静音，抑制通知"
            );
            return Outcome::MutedReminder;
        }

        // 全屏下的紧急通知改走系统通知通道（无论通道偏好），
        // 不参与气泡合并，也不占用气泡槽位与等待队列。
        let fullscreen_system = self.dnd.forces_system_channel(notification.severity);

        // 过期冷却项与合并时间戳先清掉，避免键空间随来源/标题无限增长。
        self.cooldowns
            .retain(|_, last| now.saturating_duration_since(*last) < self.config.cooldown);
        self.last_arrival
            .retain(|_, last| now.saturating_duration_since(*last) < self.config.merge_window);

        let source = notification.source.clone();
        let droppable = notification.droppable;
        let previous_arrival = self.last_arrival.insert(source.clone(), now);

        // 鬼畜模式：命中后展开为多条爆发气泡，绕过合并、冷却与队列。
        // 仍受免打扰与全屏系统通道约束（上面已判定），可丢弃与 immediate 通知不参与。
        if !fullscreen_system
            && !droppable
            && !notification.immediate
            && notification.channel != ChannelPreference::System
            && host.wants_burst(&notification)
        {
            debug!(
                source = %notification.source,
                kind = notification.reminder_key(),
                "命中鬼畜模式，展开为爆发气泡"
            );
            host.burst(notification);
            return Outcome::Shown;
        }

        // 合并优先于冷却：同源气泡还在屏上且距上次到达不足 60 秒时，
        // 连发应显示为 ×N，而不是被默认 dedupKey（source + title）的冷却吞掉。
        // 仅系统通知不参与气泡合并，避免把「仅系统」的通知画进气泡；
        // 全屏下改走系统通道的紧急通知同理；可丢弃的按键提示每条独立呈现，
        // 不同规则的提示合成 ×N 会丢失语义。
        if !fullscreen_system
            && !notification.droppable
            && !notification.immediate
            && notification.channel != ChannelPreference::System
        {
            if let Some(previous) = previous_arrival {
                let elapsed = now.saturating_duration_since(previous);
                if elapsed < self.config.merge_window
                    && host.has_source(&source)
                    && host.bump(&source)
                {
                    debug!(%source, "同源通知在合并窗口内，气泡计数 +1");
                    return Outcome::Merged;
                }
            }
        }

        let dedup_key = notification.resolved_dedup_key().into_owned();
        // 可丢弃通知（按键提示）的上游已有 2 秒同规则节流，这里不再叠加
        // 30 分钟冷却，否则同一按键的连续反馈会被长时间吞掉。
        if notification.severity != Severity::Urgent
            && !notification.droppable
            && !notification.immediate
        {
            if let Some(last) = self.cooldowns.get(&dedup_key) {
                if now.saturating_duration_since(*last) < self.config.cooldown {
                    debug!(
                        source = %notification.source,
                        dedup_key = %dedup_key,
                        title = %notification.title,
                        "冷却期内重复触发，已抑制气泡"
                    );
                    return Outcome::CooldownSuppressed;
                }
            }
        }
        // 仅系统通知与全屏紧急：经过合并（跳过）与冷却判定后交给系统通道，
        // 不占用气泡槽位与等待队列。送达成功才刷新冷却；全部失败时
        // 不留下冷却，允许下一次重试。
        if fullscreen_system || notification.channel == ChannelPreference::System {
            let delivery = self.deliver_system(&notification);
            debug!(
                source = %notification.source,
                title = %notification.title,
                ?delivery,
                fullscreen_forced = fullscreen_system,
                "系统通知已交给系统通道"
            );
            if delivery != Delivery::Failed {
                self.cooldowns.insert(dedup_key, now);
            }
            return Outcome::SystemDelivered(delivery);
        }

        // FIFO：队列非空时新通知不能插队；有可见空位时直接上屏。
        let outcome = if self.queue.is_empty() && host.active_count() < host.capacity() {
            match host.try_show(notification) {
                Ok(()) => Outcome::Shown,
                Err(notification) => self.enqueue(*notification),
            }
        } else {
            self.enqueue(notification)
        };
        // 只有真正被接受（上屏或入队）的通知才刷新冷却起点；冷却期内的
        // 重复触发不延长冷却，被溢出丢弃的通知也不应留下冷却；可丢弃通知
        // 的节流由上游规则引擎负责，不写入策略冷却表。
        if !droppable && !matches!(outcome, Outcome::DroppedOverflow) {
            self.cooldowns.insert(dedup_key, now);
        }
        outcome
    }

    /// 把等待队列喂给宿主：容量空出后按 FIFO 放行，同源且在窗口内的直接合并。
    ///
    /// 同源合并不受可见容量限制，因此先处理队首的合并，再看是否有空位。
    /// 全屏下的紧急通知不等待气泡容量，直接交给系统通道。返回本次真正上屏
    /// 的通知、系统送达的通知与合并条数，供调用方写入通知历史（#6）；
    /// 合并到已有气泡的通知不算一次新的送达。`now` 用于判断排队期间合并
    /// 窗口是否仍然有效。
    pub fn pump(&mut self, now: Instant, host: &mut impl BubbleHost) -> PumpResult {
        let mut result = PumpResult::default();
        while let Some(front) = self.queue.front() {
            let front_severity = front.severity;
            let front_droppable = front.droppable;
            let source = front.source.clone();
            // 全屏下的紧急通知不再等待气泡槽位，直接交给系统通道。
            if self.dnd.forces_system_channel(front_severity) {
                let notification = self.queue.pop_front().expect("队首刚检查过");
                let delivery = self.deliver_system(&notification);
                debug!(
                    source = %notification.source,
                    title = %notification.title,
                    ?delivery,
                    "全屏期间排队的紧急通知改走系统通道"
                );
                result.system.push(notification);
                continue;
            }
            // 队首被免打扰静默时不放行提醒/警告，但要给紧急级让路：
            // 队列里更靠后的紧急仍然送达（例如计划时段开始前积压的提醒）。
            // 这里不写日志，避免每帧重复；具体静默原因由 submit 记录。
            if self.dnd.suppression_reason(front_severity).is_some() {
                let Some(index) = self
                    .queue
                    .iter()
                    .position(|notification| self.dnd.allows(notification.severity))
                else {
                    break;
                };
                let notification = self.queue.remove(index).expect("刚定位到的可放行项");
                // 越过被静默的提醒/警告后捞到的紧急，也可能需要走系统通道。
                if self.dnd.forces_system_channel(notification.severity) {
                    let delivery = self.deliver_system(&notification);
                    debug!(
                        source = %notification.source,
                        title = %notification.title,
                        ?delivery,
                        "全屏期间排队的紧急通知改走系统通道"
                    );
                    result.system.push(notification);
                    continue;
                }
                if host.active_count() >= host.capacity() {
                    self.queue.insert(index, notification);
                    break;
                }
                let delivered = notification.clone();
                match host.try_show(notification) {
                    Ok(()) => {
                        result.delivered.push(delivered);
                        continue;
                    }
                    Err(notification) => {
                        self.queue.insert(index, *notification);
                        break;
                    }
                }
            }
            let mergeable = !front_droppable
                && self.last_arrival.get(&source).is_some_and(|last| {
                    now.saturating_duration_since(*last) < self.config.merge_window
                })
                && host.has_source(&source);
            if mergeable && host.bump(&source) {
                self.queue.pop_front();
                debug!(%source, "等待队列中的同源通知合并到现有气泡");
                result.merged += 1;
                continue;
            }

            if host.active_count() >= host.capacity() {
                break;
            }
            let notification = self.queue.pop_front().expect("队首刚检查过");
            let delivered = notification.clone();
            match host.try_show(notification) {
                Ok(()) => result.delivered.push(delivered),
                Err(notification) => {
                    // 容量判断与宿主实际状态不一致时保序退回，下一帧再试。
                    self.queue.push_front(*notification);
                    break;
                }
            }
        }
        result
    }

    /// 入队；队列已满时按 droppable → 最旧提醒 → 最旧警告的顺序腾位置。
    ///
    /// 紧急级不会被淘汰；队列里全是紧急时容量仍是硬上限，只能丢弃新通知。
    fn enqueue(&mut self, notification: Notification) -> Outcome {
        if self.queue.len() >= self.config.queue_capacity {
            if notification.droppable {
                warn!(
                    source = %notification.source,
                    title = %notification.title,
                    "等待队列已满，可丢弃通知直接丢弃"
                );
                return Outcome::DroppedOverflow;
            }
            return match self.evict_oldest_low_priority() {
                Some(evicted) => {
                    warn!(
                        evicted_source = %evicted.source,
                        evicted_severity = ?evicted.severity,
                        evicted_title = %evicted.title,
                        incoming_source = %notification.source,
                        "等待队列已满，淘汰旧通知为新通知腾位"
                    );
                    self.queue.push_back(notification);
                    Outcome::Queued {
                        evicted: Some(evicted),
                    }
                }
                None => {
                    warn!(
                        source = %notification.source,
                        title = %notification.title,
                        "等待队列已满且没有可淘汰的低级别通知，丢弃新通知"
                    );
                    Outcome::DroppedOverflow
                }
            };
        }
        self.queue.push_back(notification);
        Outcome::Queued { evicted: None }
    }

    /// 淘汰顺序：任何 droppable → 最旧提醒 → 最旧警告；紧急永不淘汰。
    fn evict_oldest_low_priority(&mut self) -> Option<Notification> {
        let index = self
            .queue
            .iter()
            .position(|notification| notification.droppable)
            .or_else(|| {
                self.queue
                    .iter()
                    .position(|notification| notification.severity == Severity::Reminder)
            })
            .or_else(|| {
                self.queue
                    .iter()
                    .position(|notification| notification.severity == Severity::Warning)
            })?;
        self.queue.remove(index)
    }

    /// 当前等待队列长度。
    pub fn queue_len(&self) -> usize {
        self.queue.len()
    }
}

impl Default for Policy<NoopSystemChannel> {
    fn default() -> Self {
        Self::new(PolicyConfig::default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 内存版气泡宿主：容量可调，记录可见通知与合并次数。
    struct FakeBubbles {
        capacity: usize,
        visible: Vec<Notification>,
        bumps: HashMap<String, u32>,
        burst_enabled: bool,
        burst_kinds: std::collections::BTreeSet<String>,
        bursts: Vec<Notification>,
        muted_kinds: std::collections::BTreeSet<String>,
    }

    impl FakeBubbles {
        fn new(capacity: usize) -> Self {
            Self {
                capacity,
                visible: Vec::new(),
                bumps: HashMap::new(),
                burst_enabled: false,
                burst_kinds: std::collections::BTreeSet::new(),
                bursts: Vec::new(),
                muted_kinds: std::collections::BTreeSet::new(),
            }
        }

        /// 开启鬼畜模式并勾选指定提醒项。
        fn enable_burst(&mut self, kinds: &[&str]) {
            self.burst_enabled = true;
            self.burst_kinds = kinds.iter().map(|kind| (*kind).to_owned()).collect();
        }

        /// 静音指定提醒项。
        fn mute(&mut self, kinds: &[&str]) {
            self.muted_kinds = kinds.iter().map(|kind| (*kind).to_owned()).collect();
        }

        fn bursted_titles(&self) -> Vec<&str> {
            self.bursts
                .iter()
                .map(|notification| notification.title.as_str())
                .collect()
        }

        fn fill(&mut self, source: &str) {
            self.try_show(reminder(source, "占位"))
                .expect("新宿主应有空位");
        }

        /// 模拟气泡自动消失或关闭：从可见列表移除。
        fn finish(&mut self, source: &str) {
            self.visible
                .retain(|notification| notification.source != source);
        }

        fn titles(&self) -> Vec<&str> {
            self.visible
                .iter()
                .map(|notification| notification.title.as_str())
                .collect()
        }

        fn bump_count(&self, source: &str) -> u32 {
            self.bumps.get(source).copied().unwrap_or(0)
        }
    }

    impl BubbleHost for FakeBubbles {
        fn active_count(&self) -> usize {
            self.visible.len()
        }

        fn capacity(&self) -> usize {
            self.capacity
        }

        fn has_source(&self, source: &str) -> bool {
            self.visible
                .iter()
                .any(|notification| notification.source == source)
        }

        fn bump(&mut self, source: &str) -> bool {
            if !self.has_source(source) {
                return false;
            }
            *self.bumps.entry(source.to_owned()).or_insert(0) += 1;
            true
        }

        fn try_show(&mut self, notification: Notification) -> Result<(), Box<Notification>> {
            if self.visible.len() >= self.capacity {
                return Err(Box::new(notification));
            }
            self.visible.push(notification);
            Ok(())
        }

        fn wants_burst(&self, notification: &Notification) -> bool {
            self.burst_enabled && self.burst_kinds.contains(notification.reminder_key())
        }

        fn is_muted(&self, notification: &Notification) -> bool {
            self.muted_kinds.contains(notification.reminder_key())
        }

        fn burst(&mut self, notification: Notification) {
            self.bursts.push(notification);
        }
    }

    fn reminder(source: &str, title: &str) -> Notification {
        Notification::reminder(title, "正文").with_source(source)
    }

    /// 记录送达请求的系统通道，结果由 `result` 决定。
    struct FakeSystem {
        deliveries: Vec<Notification>,
        silent_flags: Vec<bool>,
        result: Delivery,
    }

    impl FakeSystem {
        fn with(result: Delivery) -> Self {
            Self {
                deliveries: Vec::new(),
                silent_flags: Vec::new(),
                result,
            }
        }
    }

    impl SystemChannel for FakeSystem {
        fn deliver(&mut self, notification: &Notification, silent: bool) -> Delivery {
            self.deliveries.push(notification.clone());
            self.silent_flags.push(silent);
            self.result
        }
    }

    fn at(base: Instant, seconds: u64) -> Instant {
        base + Duration::from_secs(seconds)
    }

    #[test]
    fn default_policy_matches_the_plan() {
        let config = PolicyConfig::default();
        assert_eq!(config.merge_window, Duration::from_secs(60));
        assert_eq!(config.cooldown, Duration::from_secs(30 * 60));
        assert_eq!(config.queue_capacity, 20);
    }

    #[test]
    fn same_source_repeat_within_a_minute_merges_into_the_visible_bubble() {
        let t0 = Instant::now();
        let mut policy = Policy::default();
        let mut host = FakeBubbles::new(3);

        assert_eq!(
            policy.submit(reminder("perf", "CPU 过高"), t0, &mut host),
            Outcome::Shown
        );
        assert_eq!(host.titles(), ["CPU 过高"]);

        assert_eq!(
            policy.submit(reminder("perf", "CPU 过高"), at(t0, 59), &mut host),
            Outcome::Merged
        );
        assert_eq!(host.titles(), ["CPU 过高"], "合并不应新建气泡");
        assert_eq!(host.bump_count("perf"), 1);
        assert_eq!(policy.queue_len(), 0);
    }

    #[test]
    fn merge_window_is_anchored_to_the_last_arrival() {
        let t0 = Instant::now();
        let mut policy = Policy::default();
        let mut host = FakeBubbles::new(3);

        assert_eq!(
            policy.submit(reminder("perf", "一"), t0, &mut host),
            Outcome::Shown
        );
        assert_eq!(
            policy.submit(reminder("perf", "二"), at(t0, 50), &mut host),
            Outcome::Merged
        );
        assert_eq!(
            policy.submit(reminder("perf", "三"), at(t0, 100), &mut host),
            Outcome::Merged,
            "距上次到达 50 秒，仍在 60 秒窗口内"
        );
        assert_eq!(host.bump_count("perf"), 2);
        assert_eq!(host.visible.len(), 1);
    }

    #[test]
    fn merge_window_boundary_is_exclusive() {
        let t0 = Instant::now();

        let mut policy = Policy::default();
        let mut host = FakeBubbles::new(3);
        policy.submit(reminder("perf", "一"), t0, &mut host);
        assert_eq!(
            policy.submit(
                reminder("perf", "二"),
                t0 + Duration::from_millis(59_999),
                &mut host
            ),
            Outcome::Merged,
            "窗口内（含亚秒）应合并"
        );

        let mut policy = Policy::default();
        let mut host = FakeBubbles::new(3);
        policy.submit(reminder("perf", "一"), t0, &mut host);
        assert_eq!(
            policy.submit(reminder("perf", "二"), at(t0, 60), &mut host),
            Outcome::Shown,
            "正好 60 秒视为窗口外"
        );
    }

    #[test]
    fn merge_falls_back_when_the_source_bubble_left_the_screen() {
        let t0 = Instant::now();
        let mut policy = Policy::new(PolicyConfig {
            cooldown: Duration::ZERO,
            ..PolicyConfig::default()
        });
        let mut host = FakeBubbles::new(3);

        assert_eq!(
            policy.submit(reminder("perf", "CPU 过高"), t0, &mut host),
            Outcome::Shown
        );
        host.finish("perf");
        assert_eq!(
            policy.submit(reminder("perf", "CPU 过高"), at(t0, 5), &mut host),
            Outcome::Shown,
            "同源气泡已不在屏上时按正常流程处理"
        );
        assert_eq!(host.titles(), ["CPU 过高"]);
        assert_eq!(host.bump_count("perf"), 0);
    }

    #[test]
    fn immediate_notification_bypasses_merge_and_cooldown() {
        let t0 = Instant::now();
        let mut policy = Policy::default();
        let mut host = FakeBubbles::new(3);

        assert_eq!(
            policy.submit(reminder("nacos", "svc 上线"), t0, &mut host),
            Outcome::Shown
        );
        assert_eq!(
            policy.submit(reminder("nacos", "svc 下线"), t0, &mut host),
            Outcome::Merged,
            "普通通知在合并窗口内应合并"
        );

        // 写成功标记 immediate：同源气泡在屏上、冷却未过也要单独上屏。
        let write = Notification::reminder("svc 上线", "10.0.0.1:8080")
            .with_source("nacos")
            .with_immediate(true);
        assert_eq!(policy.submit(write, t0, &mut host), Outcome::Shown);
        assert_eq!(host.bump_count("nacos"), 1, "immediate 不应合并");
        assert_eq!(host.titles(), ["svc 上线", "svc 上线"]);
    }

    #[test]
    fn burst_notification_bypasses_merge_cooldown_and_queue() {
        let t0 = Instant::now();
        let mut policy = Policy::default();
        let mut host = FakeBubbles::new(3);
        host.enable_burst(&["perf.cpu"]);

        let first = Notification::reminder("CPU 过高", "正文")
            .with_source("perf")
            .with_kind("perf.cpu");
        assert_eq!(policy.submit(first, t0, &mut host), Outcome::Shown);
        assert_eq!(host.bursted_titles(), ["CPU 过高"]);
        assert!(host.titles().is_empty(), "爆发不占用普通气泡槽位");

        // 冷却表未写入：窗口内再来一条仍会爆发，而不是被合并/冷却吞掉。
        let second = Notification::reminder("CPU 过高", "正文")
            .with_source("perf")
            .with_kind("perf.cpu");
        assert_eq!(policy.submit(second, t0, &mut host), Outcome::Shown);
        assert_eq!(host.bursted_titles(), ["CPU 过高", "CPU 过高"]);
    }

    #[test]
    fn burst_requires_selected_kind_and_skips_droppable_immediate_and_system() {
        let t0 = Instant::now();
        let mut policy = Policy::default();
        let mut host = FakeBubbles::new(3);
        host.enable_burst(&["perf.cpu"]);

        // 未勾选 → 普通上屏。
        let other = Notification::reminder("内存过高", "正文")
            .with_source("perf")
            .with_kind("perf.memory");
        assert_eq!(policy.submit(other, t0, &mut host), Outcome::Shown);
        assert!(host.bursts.is_empty());

        // 可丢弃 → 不爆发。
        let droppable = Notification::reminder("复制成功", "正文")
            .with_source("keyhint")
            .with_kind("perf.cpu")
            .with_droppable(true);
        assert_eq!(policy.submit(droppable, t0, &mut host), Outcome::Shown);
        assert!(host.bursts.is_empty());

        // immediate → 不爆发。
        let immediate = Notification::reminder("写成功", "正文")
            .with_source("nacos")
            .with_kind("perf.cpu")
            .with_immediate(true);
        assert_eq!(policy.submit(immediate, t0, &mut host), Outcome::Shown);
        assert!(host.bursts.is_empty());

        // 仅系统通道 → 交给系统通道，不爆发。
        let system = Notification::reminder("仅系统", "正文")
            .with_source("perf")
            .with_kind("perf.cpu")
            .with_channel(ChannelPreference::System);
        assert!(matches!(
            policy.submit(system, t0, &mut host),
            Outcome::SystemDelivered(_)
        ));
        assert!(host.bursts.is_empty());
    }

    #[test]
    fn muted_reminder_is_suppressed_without_bubble_or_cooldown() {
        let t0 = Instant::now();
        let mut policy = Policy::default();
        let mut host = FakeBubbles::new(3);
        host.mute(&["perf.cpu"]);

        let first = Notification::reminder("CPU 过高", "正文")
            .with_source("perf")
            .with_kind("perf.cpu");
        assert_eq!(policy.submit(first, t0, &mut host), Outcome::MutedReminder);
        assert!(host.titles().is_empty(), "静音提醒不弹气泡");
        assert!(host.bursts.is_empty());

        // 静音不写冷却：解除静音后同一事件可立即送达。
        host.mute(&[]);
        let second = Notification::reminder("CPU 过高", "正文")
            .with_source("perf")
            .with_kind("perf.cpu");
        assert_eq!(policy.submit(second, t0, &mut host), Outcome::Shown);
    }

    #[test]
    fn muted_droppable_reminder_stays_out_of_history_path() {
        let t0 = Instant::now();
        let mut policy = Policy::default();
        let mut host = FakeBubbles::new(3);
        host.mute(&["keyhint.copy"]);
        let hint = Notification::reminder("复制成功", "正文")
            .with_source("keyhint")
            .with_kind("keyhint.copy")
            .with_droppable(true);
        assert_eq!(policy.submit(hint, t0, &mut host), Outcome::MutedReminder);
        assert!(host.titles().is_empty());
    }

    #[test]
    fn same_key_repeat_within_cooldown_is_suppressed() {
        let t0 = Instant::now();
        let mut policy = Policy::default();
        let mut host = FakeBubbles::new(3);

        let first = Notification::reminder("CPU 过高", "正文")
            .with_source("perf")
            .with_dedup_key("perf.cpu");
        assert_eq!(policy.submit(first, t0, &mut host), Outcome::Shown);
        host.finish("perf");

        let repeat = Notification::reminder("来自另一来源的同一事件", "正文")
            .with_source("plugin")
            .with_dedup_key("perf.cpu");
        assert_eq!(
            policy.submit(repeat.clone(), at(t0, 29 * 60 + 59), &mut host),
            Outcome::CooldownSuppressed
        );
        assert_eq!(
            policy.submit(repeat, at(t0, 30 * 60), &mut host),
            Outcome::Shown,
            "冷却 30 分钟到点后应重新弹气泡"
        );
    }

    #[test]
    fn urgent_notifications_bypass_cooldown() {
        let t0 = Instant::now();
        let mut policy = Policy::default();
        let mut host = FakeBubbles::new(3);

        let first = Notification::urgent("紧急", "正文")
            .with_source("perf")
            .with_dedup_key("perf.cpu");
        assert_eq!(policy.submit(first, t0, &mut host), Outcome::Shown);
        host.finish("perf");

        let repeat = Notification::urgent("紧急重现", "正文")
            .with_source("plugin")
            .with_dedup_key("perf.cpu");
        assert_eq!(
            policy.submit(repeat, at(t0, 1), &mut host),
            Outcome::Shown,
            "紧急级别不受冷却限制"
        );
    }

    #[test]
    fn queue_overflow_evicts_the_oldest_reminder() {
        let t0 = Instant::now();
        let mut policy = Policy::default();
        let mut host = FakeBubbles::new(1);
        host.fill("visible");

        for index in 0..20 {
            let outcome = policy.submit(
                reminder(&format!("q{index}"), &format!("q{index}")),
                at(t0, index),
                &mut host,
            );
            assert_eq!(outcome, Outcome::Queued { evicted: None });
        }
        assert_eq!(policy.queue_len(), 20);

        let outcome = policy.submit(reminder("q20", "q20"), at(t0, 30), &mut host);
        match outcome {
            Outcome::Queued {
                evicted: Some(evicted),
            } => assert_eq!(evicted.title, "q0", "应淘汰最旧的提醒级"),
            other => panic!("预期入队并淘汰 q0，实际 {other:?}"),
        }
        assert_eq!(policy.queue_len(), 20);
        let queued: Vec<&str> = policy
            .queue
            .iter()
            .map(|notification| notification.title.as_str())
            .collect();
        assert_eq!(queued.first(), Some(&"q1"));
        assert_eq!(queued.last(), Some(&"q20"));
    }

    #[test]
    fn queue_overflow_prefers_the_oldest_warning_after_reminders() {
        let t0 = Instant::now();
        let mut policy = Policy::new(PolicyConfig {
            queue_capacity: 3,
            ..PolicyConfig::default()
        });
        let mut host = FakeBubbles::new(1);
        host.fill("visible");

        let submit = |policy: &mut Policy,
                      host: &mut FakeBubbles,
                      severity: Severity,
                      source: &str,
                      seconds: u64| {
            let notification = Notification::new(severity, source, "正文").with_source(source);
            policy.submit(notification, at(t0, seconds), host)
        };

        submit(&mut policy, &mut host, Severity::Warning, "w0", 1);
        submit(&mut policy, &mut host, Severity::Reminder, "r0", 2);
        submit(&mut policy, &mut host, Severity::Urgent, "u0", 3);

        // 新提醒先淘汰旧提醒。
        match submit(&mut policy, &mut host, Severity::Reminder, "r1", 4) {
            Outcome::Queued {
                evicted: Some(evicted),
            } => assert_eq!(evicted.source, "r0"),
            other => panic!("预期淘汰 r0，实际 {other:?}"),
        }
        // 提醒没了，新警告仍先淘汰旧提醒（r1）。
        match submit(&mut policy, &mut host, Severity::Warning, "w1", 5) {
            Outcome::Queued {
                evicted: Some(evicted),
            } => assert_eq!(evicted.source, "r1"),
            other => panic!("预期淘汰 r1，实际 {other:?}"),
        }
        // 没有提醒后，警告之间淘汰最旧的。
        match submit(&mut policy, &mut host, Severity::Warning, "w2", 6) {
            Outcome::Queued {
                evicted: Some(evicted),
            } => assert_eq!(evicted.source, "w0"),
            other => panic!("预期淘汰 w0，实际 {other:?}"),
        }
        let queued: Vec<&str> = policy
            .queue
            .iter()
            .map(|notification| notification.source.as_str())
            .collect();
        assert_eq!(queued, ["u0", "w1", "w2"], "紧急应保留");
    }

    #[test]
    fn droppable_queued_notifications_are_evicted_before_reminders() {
        let t0 = Instant::now();
        let mut policy = Policy::new(PolicyConfig {
            queue_capacity: 3,
            ..PolicyConfig::default()
        });
        let mut host = FakeBubbles::new(1);
        host.fill("visible");

        let oldest_reminder = Notification::reminder("旧提醒", "正文").with_source("old-reminder");
        policy.submit(oldest_reminder, at(t0, 1), &mut host);
        let droppable = Notification::warning("按键提示", "正文")
            .with_source("key-hint")
            .with_droppable(true);
        policy.submit(droppable, at(t0, 2), &mut host);
        policy.submit(
            Notification::urgent("紧急", "正文").with_source("urgent"),
            at(t0, 3),
            &mut host,
        );

        match policy.submit(reminder("new", "新提醒"), at(t0, 4), &mut host) {
            Outcome::Queued {
                evicted: Some(evicted),
            } => assert_eq!(evicted.source, "key-hint", "droppable 优先于更旧的提醒"),
            other => panic!("预期淘汰按键提示，实际 {other:?}"),
        }
        let queued: Vec<&str> = policy
            .queue
            .iter()
            .map(|notification| notification.source.as_str())
            .collect();
        assert_eq!(queued, ["old-reminder", "urgent", "new"]);
    }

    #[test]
    fn incoming_droppable_is_dropped_when_the_queue_is_full() {
        let t0 = Instant::now();
        let mut policy = Policy::new(PolicyConfig {
            queue_capacity: 2,
            ..PolicyConfig::default()
        });
        let mut host = FakeBubbles::new(1);
        host.fill("visible");
        policy.submit(reminder("a", "a"), at(t0, 1), &mut host);
        policy.submit(reminder("b", "b"), at(t0, 2), &mut host);

        let droppable = Notification::reminder("按键提示", "正文")
            .with_source("key-hint")
            .with_droppable(true);
        assert_eq!(
            policy.submit(droppable, at(t0, 3), &mut host),
            Outcome::DroppedOverflow
        );
        let queued: Vec<&str> = policy
            .queue
            .iter()
            .map(|notification| notification.source.as_str())
            .collect();
        assert_eq!(queued, ["a", "b"], "队列应保持不变");
    }

    #[test]
    fn dropped_overflow_notification_does_not_start_cooldown() {
        let t0 = Instant::now();
        let mut policy = Policy::new(PolicyConfig {
            queue_capacity: 1,
            ..PolicyConfig::default()
        });
        let mut host = FakeBubbles::new(1);
        host.fill("visible");
        policy.submit(reminder("queued", "排队"), at(t0, 1), &mut host);

        let dropped = Notification::reminder("被丢弃", "正文")
            .with_source("dropped")
            .with_droppable(true);
        assert_eq!(
            policy.submit(dropped, at(t0, 2), &mut host),
            Outcome::DroppedOverflow
        );

        // 腾空队列与屏幕后，同一 dedupKey 重试应能正常上屏：
        // 从未展示过的通知不应留下 30 分钟冷却。
        host.finish("visible");
        policy.pump(at(t0, 3), &mut host);
        host.finish("queued");
        let retry = Notification::reminder("被丢弃", "正文").with_source("dropped");
        assert_eq!(policy.submit(retry, at(t0, 4), &mut host), Outcome::Shown);
    }

    fn key_hint(title: &str) -> Notification {
        Notification::reminder(title, "")
            .with_source("keyhint")
            .with_dedup_key(format!("keyhint:{title}"))
            .with_droppable(true)
    }

    #[test]
    fn droppable_notifications_bypass_the_long_cooldown() {
        let t0 = Instant::now();
        let mut policy = Policy::default();
        let mut host = FakeBubbles::new(3);

        assert_eq!(
            policy.submit(key_hint("复制成功"), t0, &mut host),
            Outcome::Shown
        );
        host.finish("keyhint");
        assert_eq!(
            policy.submit(key_hint("复制成功"), at(t0, 1), &mut host),
            Outcome::Shown,
            "按键提示的 2 秒节流由规则引擎负责，策略不应再叠加 30 分钟冷却"
        );
    }

    #[test]
    fn droppable_notifications_do_not_merge_into_a_visible_hint() {
        let t0 = Instant::now();
        let mut policy = Policy::default();
        let mut host = FakeBubbles::new(3);

        assert_eq!(
            policy.submit(key_hint("复制成功"), t0, &mut host),
            Outcome::Shown
        );
        assert_eq!(
            policy.submit(key_hint("保存成功"), at(t0, 1), &mut host),
            Outcome::Shown,
            "不同规则的按键提示不应合并成 ×2"
        );
        assert_eq!(host.titles(), ["复制成功", "保存成功"]);
        assert_eq!(host.bump_count("keyhint"), 0);
    }

    #[test]
    fn queued_droppable_hints_are_not_merged_into_the_visible_hint() {
        let t0 = Instant::now();
        let mut policy = Policy::default();
        let mut host = FakeBubbles::new(1);

        assert_eq!(
            policy.submit(key_hint("复制成功"), t0, &mut host),
            Outcome::Shown
        );
        assert_eq!(
            policy.submit(key_hint("保存成功"), at(t0, 1), &mut host),
            Outcome::Queued { evicted: None }
        );
        assert!(
            policy.pump(at(t0, 2), &mut host).is_empty(),
            "同源 droppable 在队列里也不能合并"
        );
        assert_eq!(policy.queue_len(), 1);

        host.finish("keyhint");
        let pumped = policy.pump(at(t0, 3), &mut host);
        assert_eq!(pumped.delivered.len(), 1);
        assert_eq!(host.titles(), ["保存成功"]);
    }

    #[test]
    fn urgent_queue_entries_are_never_evicted() {
        let t0 = Instant::now();
        let mut policy = Policy::new(PolicyConfig {
            queue_capacity: 2,
            ..PolicyConfig::default()
        });
        let mut host = FakeBubbles::new(1);
        host.fill("visible");
        for (index, source) in ["u0", "u1"].iter().enumerate() {
            let urgent = Notification::urgent("紧急", "正文").with_source(*source);
            policy.submit(urgent, at(t0, index as u64), &mut host);
        }

        assert_eq!(
            policy.submit(reminder("r", "提醒"), at(t0, 3), &mut host),
            Outcome::DroppedOverflow,
            "全是紧急且队列已满时只能丢弃新通知"
        );
        let queued: Vec<&str> = policy
            .queue
            .iter()
            .map(|notification| notification.source.as_str())
            .collect();
        assert_eq!(queued, ["u0", "u1"]);
    }

    #[test]
    fn new_notifications_do_not_jump_a_non_empty_queue() {
        let t0 = Instant::now();
        let mut policy = Policy::default();
        let mut host = FakeBubbles::new(1);
        host.fill("visible");
        policy.submit(reminder("b", "b"), at(t0, 1), &mut host);
        policy.submit(reminder("c", "c"), at(t0, 2), &mut host);
        host.finish("visible");

        assert_eq!(
            policy.submit(reminder("d", "d"), at(t0, 3), &mut host),
            Outcome::Queued { evicted: None },
            "队列非空时新通知不能插队"
        );
        assert!(host.visible.is_empty());
        assert_eq!(policy.queue_len(), 3);
    }

    #[test]
    fn pump_releases_queued_notifications_in_fifo_order() {
        let t0 = Instant::now();
        let mut policy = Policy::default();
        let mut host = FakeBubbles::new(1);

        assert_eq!(
            policy.submit(reminder("a", "a"), t0, &mut host),
            Outcome::Shown
        );
        assert_eq!(
            policy.submit(reminder("b", "b"), at(t0, 1), &mut host),
            Outcome::Queued { evicted: None }
        );
        assert_eq!(
            policy.submit(reminder("c", "c"), at(t0, 2), &mut host),
            Outcome::Queued { evicted: None }
        );
        assert!(policy.pump(at(t0, 3), &mut host).is_empty());

        host.finish("a");
        let released = policy.pump(at(t0, 4), &mut host);
        assert_eq!(released.drained(), 1);
        assert_eq!(
            released
                .delivered
                .first()
                .map(|notification| notification.title.as_str()),
            Some("b"),
            "放行结果要带上真正上屏的通知，供历史记录"
        );
        assert_eq!(released.merged, 0);
        assert_eq!(host.titles(), ["b"]);
        assert_eq!(policy.queue_len(), 1);

        host.finish("b");
        assert_eq!(policy.pump(at(t0, 5), &mut host).drained(), 1);
        assert_eq!(host.titles(), ["c"]);
        assert_eq!(policy.queue_len(), 0);
    }

    #[test]
    fn pump_merges_same_source_items_into_the_bubble_it_just_showed() {
        let t0 = Instant::now();
        let mut policy = Policy::default();
        let mut host = FakeBubbles::new(1);
        host.fill("other");

        assert_eq!(
            policy.submit(reminder("perf", "一"), t0, &mut host),
            Outcome::Queued { evicted: None }
        );
        assert_eq!(
            policy.submit(reminder("perf", "二"), at(t0, 1), &mut host),
            Outcome::Queued { evicted: None }
        );

        host.finish("other");
        let released = policy.pump(at(t0, 2), &mut host);
        assert_eq!(released.drained(), 2);
        assert_eq!(released.delivered.len(), 1, "合并的那条不算新的送达");
        assert_eq!(released.merged, 1);
        assert_eq!(host.titles(), ["一"], "第二条应合并而不是占第二个槽位");
        assert_eq!(host.bump_count("perf"), 1);
        assert_eq!(policy.queue_len(), 0);
    }

    #[test]
    fn pump_does_not_merge_after_the_window_expires() {
        let t0 = Instant::now();
        let mut policy = Policy::default();
        let mut host = FakeBubbles::new(1);
        host.fill("other");

        assert_eq!(
            policy.submit(reminder("perf", "一"), t0, &mut host),
            Outcome::Queued { evicted: None }
        );
        assert_eq!(
            policy.submit(reminder("perf", "二"), at(t0, 61), &mut host),
            Outcome::Queued { evicted: None }
        );

        host.finish("other");
        assert_eq!(policy.pump(at(t0, 122), &mut host).drained(), 1);
        assert_eq!(host.titles(), ["一"]);
        assert_eq!(host.bump_count("perf"), 0, "超过合并窗口不应合并");
        assert_eq!(policy.queue_len(), 1, "容量不足，第二条继续等待");
    }

    fn manual_pause() -> DndState {
        DndState {
            paused_manual: true,
            ..DndState::OFF
        }
    }

    fn scheduled() -> DndState {
        DndState {
            in_schedule: true,
            ..DndState::OFF
        }
    }

    fn locked() -> DndState {
        DndState {
            locked: true,
            ..DndState::OFF
        }
    }

    fn fullscreen() -> DndState {
        DndState {
            fullscreen: true,
            ..DndState::OFF
        }
    }

    #[test]
    fn manual_pause_suppresses_every_severity() {
        let t0 = Instant::now();
        let mut policy = Policy::default();
        let mut host = FakeBubbles::new(3);
        policy.set_dnd(manual_pause());

        for (severity, source) in [
            (Severity::Reminder, "r"),
            (Severity::Warning, "w"),
            (Severity::Urgent, "u"),
        ] {
            let notification = Notification::new(severity, source, "正文").with_source(source);
            assert_eq!(
                policy.submit(notification, t0, &mut host),
                Outcome::SuppressedDnd {
                    reason: DndReason::ManualPause
                },
                "{severity:?}"
            );
        }
        assert!(host.visible.is_empty(), "手动暂停期间不应弹气泡");
        assert_eq!(policy.queue_len(), 0, "被静默的通知不进等待队列");
    }

    #[test]
    fn schedule_silences_reminder_and_warning_but_lets_urgent_through() {
        let t0 = Instant::now();
        let mut policy = Policy::default();
        let mut host = FakeBubbles::new(3);
        policy.set_dnd(scheduled());

        assert_eq!(
            policy.submit(reminder("r", "提醒"), t0, &mut host),
            Outcome::SuppressedDnd {
                reason: DndReason::Schedule
            }
        );
        assert_eq!(
            policy.submit(
                Notification::warning("警告", "正文").with_source("w"),
                at(t0, 1),
                &mut host
            ),
            Outcome::SuppressedDnd {
                reason: DndReason::Schedule
            }
        );
        assert_eq!(
            policy.submit(
                Notification::urgent("紧急", "正文").with_source("u"),
                at(t0, 2),
                &mut host
            ),
            Outcome::Shown,
            "计划时段内紧急仍上屏"
        );
        assert_eq!(host.titles(), ["紧急"]);
    }

    #[test]
    fn suppressed_notifications_leave_no_cooldown_and_resume_takes_effect_at_once() {
        let t0 = Instant::now();
        let mut policy = Policy::default();
        let mut host = FakeBubbles::new(3);
        let notification = Notification::reminder("CPU 过高", "正文")
            .with_source("perf")
            .with_dedup_key("perf.cpu");

        policy.set_dnd(manual_pause());
        assert_eq!(
            policy.submit(notification.clone(), t0, &mut host),
            Outcome::SuppressedDnd {
                reason: DndReason::ManualPause
            }
        );

        policy.set_dnd(DndState::OFF);
        assert_eq!(
            policy.submit(notification, at(t0, 1), &mut host),
            Outcome::Shown,
            "恢复后立即生效，被静默的通知不应留下冷却"
        );
    }

    #[test]
    fn auto_and_bubble_preferences_never_touch_the_system_channel() {
        let t0 = Instant::now();
        let mut policy =
            Policy::with_system(PolicyConfig::default(), FakeSystem::with(Delivery::Toast));
        let mut host = FakeBubbles::new(3);

        let auto = Notification::reminder("自动", "正文")
            .with_source("auto")
            .with_channel(ChannelPreference::Auto);
        let bubble = Notification::reminder("仅气泡", "正文")
            .with_source("bubble")
            .with_channel(ChannelPreference::Bubble);
        assert_eq!(policy.submit(auto, t0, &mut host), Outcome::Shown);
        assert_eq!(policy.submit(bubble, at(t0, 1), &mut host), Outcome::Shown);
        assert!(
            policy.system().deliveries.is_empty(),
            "气泡通道不应调用系统通道"
        );
        assert_eq!(host.visible.len(), 2);
    }

    #[test]
    fn toast_silent_preference_is_forwarded_to_the_system_channel() {
        let t0 = Instant::now();
        let mut policy =
            Policy::with_system(PolicyConfig::default(), FakeSystem::with(Delivery::Toast));
        policy.set_toast_silent(true);
        let mut host = FakeBubbles::new(3);
        let notification = Notification::reminder("系统", "正文")
            .with_source("system")
            .with_channel(ChannelPreference::System);
        assert_eq!(
            policy.submit(notification, t0, &mut host),
            Outcome::SystemDelivered(Delivery::Toast)
        );
        assert_eq!(policy.system().silent_flags, vec![true]);
    }

    #[test]
    fn system_preference_delivers_a_toast_without_touching_bubbles() {
        let t0 = Instant::now();
        let mut policy =
            Policy::with_system(PolicyConfig::default(), FakeSystem::with(Delivery::Toast));
        let mut host = FakeBubbles::new(3);

        let notification = Notification::reminder("系统", "正文")
            .with_source("system")
            .with_channel(ChannelPreference::System);
        assert_eq!(
            policy.submit(notification, t0, &mut host),
            Outcome::SystemDelivered(Delivery::Toast)
        );
        assert!(host.visible.is_empty(), "仅系统通知不应占用气泡槽位");
        assert_eq!(policy.queue_len(), 0, "仅系统通知不应进入等待队列");
        assert_eq!(policy.system().deliveries.len(), 1);
        assert_eq!(
            policy.system().deliveries[0].channel,
            ChannelPreference::System
        );
    }

    #[test]
    fn system_preference_falls_back_to_balloon_when_toast_is_unavailable() {
        let t0 = Instant::now();
        let mut policy =
            Policy::with_system(PolicyConfig::default(), FakeSystem::with(Delivery::Balloon));
        let mut host = FakeBubbles::new(3);

        let notification = Notification::reminder("系统", "正文")
            .with_source("system")
            .with_channel(ChannelPreference::System);
        assert_eq!(
            policy.submit(notification, t0, &mut host),
            Outcome::SystemDelivered(Delivery::Balloon)
        );
        assert!(host.visible.is_empty(), "回退 balloon 也不应改走气泡");
        assert_eq!(policy.system().deliveries.len(), 1);
    }

    #[test]
    fn failed_system_delivery_does_not_show_a_bubble_and_allows_retry() {
        let t0 = Instant::now();
        let mut policy =
            Policy::with_system(PolicyConfig::default(), FakeSystem::with(Delivery::Failed));
        let mut host = FakeBubbles::new(3);

        let notification = Notification::reminder("系统", "正文")
            .with_source("system")
            .with_channel(ChannelPreference::System);
        assert_eq!(
            policy.submit(notification.clone(), t0, &mut host),
            Outcome::SystemDelivered(Delivery::Failed)
        );
        assert!(host.visible.is_empty(), "系统通知失败不应阻塞气泡通道");
        assert_eq!(policy.queue_len(), 0);

        assert_eq!(
            policy.submit(notification, at(t0, 1), &mut host),
            Outcome::SystemDelivered(Delivery::Failed),
            "全部失败不留下冷却，允许立即重试"
        );
        assert_eq!(policy.system().deliveries.len(), 2);
    }

    #[test]
    fn system_preference_still_honours_cooldown() {
        let t0 = Instant::now();
        let mut policy =
            Policy::with_system(PolicyConfig::default(), FakeSystem::with(Delivery::Toast));
        let mut host = FakeBubbles::new(3);

        let notification = Notification::reminder("系统", "正文")
            .with_source("system")
            .with_channel(ChannelPreference::System);
        assert_eq!(
            policy.submit(notification.clone(), t0, &mut host),
            Outcome::SystemDelivered(Delivery::Toast)
        );
        assert_eq!(
            policy.submit(notification, at(t0, 59), &mut host),
            Outcome::CooldownSuppressed
        );
        assert_eq!(
            policy.system().deliveries.len(),
            1,
            "冷却期内不应重复发送 Toast"
        );
    }

    #[test]
    fn suppressed_repeat_does_not_merge_into_the_visible_bubble() {
        let t0 = Instant::now();
        let mut policy = Policy::default();
        let mut host = FakeBubbles::new(3);

        assert_eq!(
            policy.submit(reminder("perf", "CPU 过高"), t0, &mut host),
            Outcome::Shown
        );
        policy.set_dnd(manual_pause());
        assert_eq!(
            policy.submit(reminder("perf", "CPU 过高"), at(t0, 5), &mut host),
            Outcome::SuppressedDnd {
                reason: DndReason::ManualPause
            },
            "静默优先于同源合并"
        );
        assert_eq!(host.bump_count("perf"), 0, "静默通知不应把气泡计数 +1");
        assert_eq!(host.titles(), ["CPU 过高"]);
    }

    #[test]
    fn pump_holds_the_queue_during_manual_pause_and_resumes_after() {
        let t0 = Instant::now();
        let mut policy = Policy::default();
        let mut host = FakeBubbles::new(1);
        host.fill("visible");
        assert_eq!(
            policy.submit(reminder("a", "a"), t0, &mut host),
            Outcome::Queued { evicted: None }
        );
        host.finish("visible");

        policy.set_dnd(manual_pause());
        assert_eq!(
            policy.pump(at(t0, 1), &mut host).drained(),
            0,
            "暂停期间不放行"
        );
        assert!(host.visible.is_empty());
        assert_eq!(policy.queue_len(), 1);

        policy.set_dnd(DndState::OFF);
        assert_eq!(
            policy.pump(at(t0, 2), &mut host).drained(),
            1,
            "恢复后立即放行"
        );
        assert_eq!(host.titles(), ["a"]);
    }

    #[test]
    fn pump_skips_suppressed_reminders_but_still_delivers_queued_urgent_in_schedule() {
        let t0 = Instant::now();
        let mut policy = Policy::default();
        let mut host = FakeBubbles::new(1);
        host.fill("visible");
        policy.submit(reminder("r", "排队提醒"), t0, &mut host);
        policy.submit(
            Notification::urgent("排队紧急", "正文").with_source("u"),
            at(t0, 1),
            &mut host,
        );
        host.finish("visible");

        policy.set_dnd(scheduled());
        assert_eq!(
            policy.pump(at(t0, 2), &mut host).drained(),
            1,
            "计划时段内排队的紧急仍要送达"
        );
        assert_eq!(host.titles(), ["排队紧急"]);
        assert_eq!(policy.queue_len(), 1, "被静默的提醒继续等待");

        policy.set_dnd(DndState::OFF);
        assert_eq!(
            policy.pump(at(t0, 3), &mut host).drained(),
            0,
            "可见位已被紧急占用"
        );
        host.finish("u");
        assert_eq!(
            policy.pump(at(t0, 4), &mut host).drained(),
            1,
            "恢复后提醒按序放行"
        );
        assert_eq!(host.titles(), ["排队提醒"]);
        assert_eq!(policy.queue_len(), 0);
    }

    #[test]
    fn lock_screen_suppresses_every_severity_with_lock_screen_reason() {
        let t0 = Instant::now();
        let mut policy = Policy::default();
        let mut host = FakeBubbles::new(3);
        policy.set_dnd(locked());

        for (severity, source) in [
            (Severity::Reminder, "r"),
            (Severity::Warning, "w"),
            (Severity::Urgent, "u"),
        ] {
            let notification = Notification::new(severity, "正文", "正文").with_source(source);
            assert_eq!(
                policy.submit(notification, t0, &mut host),
                Outcome::SuppressedDnd {
                    reason: DndReason::LockScreen
                },
                "{severity:?}"
            );
        }
        assert!(host.visible.is_empty(), "锁屏期间不应弹气泡");
        assert_eq!(policy.queue_len(), 0, "被静默的通知不进等待队列");
    }

    #[test]
    fn fullscreen_silences_reminder_and_warning_but_sends_urgent_to_system() {
        let t0 = Instant::now();
        let mut policy =
            Policy::with_system(PolicyConfig::default(), FakeSystem::with(Delivery::Toast));
        let mut host = FakeBubbles::new(3);
        policy.set_dnd(fullscreen());

        assert_eq!(
            policy.submit(reminder("r", "提醒"), t0, &mut host),
            Outcome::SuppressedDnd {
                reason: DndReason::Fullscreen
            }
        );
        assert_eq!(
            policy.submit(
                Notification::warning("警告", "正文").with_source("w"),
                at(t0, 1),
                &mut host
            ),
            Outcome::SuppressedDnd {
                reason: DndReason::Fullscreen
            }
        );
        assert_eq!(
            policy.submit(
                Notification::urgent("紧急", "正文").with_source("u"),
                at(t0, 2),
                &mut host
            ),
            Outcome::SystemDelivered(Delivery::Toast),
            "全屏下紧急改走系统通知通道"
        );
        assert!(host.visible.is_empty(), "全屏期间不弹气泡");
        assert_eq!(policy.queue_len(), 0);
        assert_eq!(policy.system().deliveries.len(), 1);
        assert_eq!(policy.system().deliveries[0].severity, Severity::Urgent);
    }

    #[test]
    fn fullscreen_urgent_ignores_the_channel_preference() {
        let t0 = Instant::now();
        for channel in [
            ChannelPreference::Auto,
            ChannelPreference::Bubble,
            ChannelPreference::System,
        ] {
            let mut policy =
                Policy::with_system(PolicyConfig::default(), FakeSystem::with(Delivery::Toast));
            let mut host = FakeBubbles::new(3);
            policy.set_dnd(fullscreen());

            let notification = Notification::urgent("紧急", "正文")
                .with_source("source")
                .with_channel(channel);
            assert_eq!(
                policy.submit(notification, t0, &mut host),
                Outcome::SystemDelivered(Delivery::Toast),
                "{channel:?}"
            );
            assert!(host.visible.is_empty(), "{channel:?} 不应弹气泡");
            assert_eq!(policy.system().deliveries.len(), 1, "{channel:?}");
        }
    }

    #[test]
    fn fullscreen_urgent_falls_back_to_balloon_when_toast_is_unavailable() {
        let t0 = Instant::now();
        let mut policy =
            Policy::with_system(PolicyConfig::default(), FakeSystem::with(Delivery::Balloon));
        let mut host = FakeBubbles::new(3);
        policy.set_dnd(fullscreen());

        assert_eq!(
            policy.submit(
                Notification::urgent("紧急", "正文").with_source("u"),
                t0,
                &mut host
            ),
            Outcome::SystemDelivered(Delivery::Balloon),
            "Toast 不可用时按既有 balloon 回退"
        );
        assert!(host.visible.is_empty(), "回退 balloon 也不应改走气泡");
    }

    #[test]
    fn fullscreen_urgent_system_failure_does_not_show_a_bubble() {
        let t0 = Instant::now();
        let mut policy =
            Policy::with_system(PolicyConfig::default(), FakeSystem::with(Delivery::Failed));
        let mut host = FakeBubbles::new(3);
        policy.set_dnd(fullscreen());

        assert_eq!(
            policy.submit(
                Notification::urgent("紧急", "正文").with_source("u"),
                t0,
                &mut host
            ),
            Outcome::SystemDelivered(Delivery::Failed)
        );
        assert!(host.visible.is_empty(), "系统通道失败不应回退到气泡");
        assert_eq!(policy.queue_len(), 0);
    }

    #[test]
    fn fullscreen_and_schedule_still_send_urgent_to_system() {
        let t0 = Instant::now();
        let mut policy =
            Policy::with_system(PolicyConfig::default(), FakeSystem::with(Delivery::Toast));
        let mut host = FakeBubbles::new(3);
        policy.set_dnd(DndState {
            in_schedule: true,
            fullscreen: true,
            ..DndState::OFF
        });

        assert_eq!(
            policy.submit(reminder("r", "提醒"), t0, &mut host),
            Outcome::SuppressedDnd {
                reason: DndReason::Schedule
            }
        );
        assert_eq!(
            policy.submit(
                Notification::urgent("紧急", "正文").with_source("u"),
                at(t0, 1),
                &mut host
            ),
            Outcome::SystemDelivered(Delivery::Toast),
            "计划时段与全屏叠加时，紧急仍按全屏规则走系统通道"
        );
    }

    #[test]
    fn manual_pause_beats_lock_and_fullscreen() {
        let t0 = Instant::now();
        let mut policy =
            Policy::with_system(PolicyConfig::default(), FakeSystem::with(Delivery::Toast));
        let mut host = FakeBubbles::new(3);
        policy.set_dnd(DndState {
            paused_manual: true,
            locked: true,
            fullscreen: true,
            ..DndState::OFF
        });

        assert_eq!(
            policy.submit(
                Notification::urgent("紧急", "正文").with_source("u"),
                t0,
                &mut host
            ),
            Outcome::SuppressedDnd {
                reason: DndReason::ManualPause
            },
            "手动暂停优先静默全部级别"
        );
        assert!(policy.system().deliveries.is_empty(), "不应走系统通道");
    }

    #[test]
    fn dnd_rule_matrix_covers_all_four_states_and_three_severities() {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        enum Expected {
            Shown,
            System,
            Suppressed(DndReason),
        }
        use Expected::{Shown, Suppressed, System};

        let t0 = Instant::now();
        let cases: [(DndState, [Expected; 3]); 5] = [
            (DndState::OFF, [Shown, Shown, Shown]),
            (
                manual_pause(),
                [
                    Suppressed(DndReason::ManualPause),
                    Suppressed(DndReason::ManualPause),
                    Suppressed(DndReason::ManualPause),
                ],
            ),
            (
                scheduled(),
                [
                    Suppressed(DndReason::Schedule),
                    Suppressed(DndReason::Schedule),
                    Shown,
                ],
            ),
            (
                locked(),
                [
                    Suppressed(DndReason::LockScreen),
                    Suppressed(DndReason::LockScreen),
                    Suppressed(DndReason::LockScreen),
                ],
            ),
            (
                fullscreen(),
                [
                    Suppressed(DndReason::Fullscreen),
                    Suppressed(DndReason::Fullscreen),
                    System,
                ],
            ),
        ];

        for (state, expectations) in cases {
            for (index, severity) in [Severity::Reminder, Severity::Warning, Severity::Urgent]
                .into_iter()
                .enumerate()
            {
                let mut policy =
                    Policy::with_system(PolicyConfig::default(), FakeSystem::with(Delivery::Toast));
                let mut host = FakeBubbles::new(3);
                policy.set_dnd(state);
                let notification =
                    Notification::new(severity, format!("{severity:?}-{index}"), "正文")
                        .with_source(format!("matrix-{index}"));
                let outcome = policy.submit(notification, t0, &mut host);
                let actual = match outcome {
                    Outcome::Shown => Shown,
                    Outcome::SystemDelivered(_) => System,
                    Outcome::SuppressedDnd { reason } => Suppressed(reason),
                    other => panic!("{state:?} / {severity:?} 出现意外结果：{other:?}"),
                };
                assert_eq!(actual, expectations[index], "{state:?} / {severity:?}");
                assert_eq!(
                    host.visible.len(),
                    if actual == Shown { 1 } else { 0 },
                    "{state:?} / {severity:?} 的可见气泡数"
                );
            }
        }
    }

    #[test]
    fn unlock_and_exit_fullscreen_restore_automatic_delivery() {
        let t0 = Instant::now();
        let mut policy = Policy::default();
        let mut host = FakeBubbles::new(3);

        policy.set_dnd(locked());
        assert_eq!(
            policy.submit(reminder("locked", "锁屏期间的提醒"), t0, &mut host),
            Outcome::SuppressedDnd {
                reason: DndReason::LockScreen
            }
        );
        policy.set_dnd(DndState::OFF);
        assert_eq!(
            policy.submit(reminder("unlocked", "解锁后的提醒"), at(t0, 1), &mut host),
            Outcome::Shown,
            "解锁后恢复自动判定，不残留静默"
        );

        policy.set_dnd(fullscreen());
        assert_eq!(
            policy.submit(
                reminder("fullscreen", "全屏期间的提醒"),
                at(t0, 2),
                &mut host
            ),
            Outcome::SuppressedDnd {
                reason: DndReason::Fullscreen
            }
        );
        policy.set_dnd(DndState::OFF);
        assert_eq!(
            policy.submit(
                reminder("restored", "退出全屏后的提醒"),
                at(t0, 3),
                &mut host
            ),
            Outcome::Shown,
            "退出全屏后恢复自动判定"
        );
    }

    #[test]
    fn pump_delivers_queued_urgent_via_system_during_fullscreen() {
        let t0 = Instant::now();
        let mut policy =
            Policy::with_system(PolicyConfig::default(), FakeSystem::with(Delivery::Toast));
        let mut host = FakeBubbles::new(1);
        host.fill("visible");
        assert_eq!(
            policy.submit(
                Notification::urgent("排队紧急", "正文").with_source("u"),
                t0,
                &mut host
            ),
            Outcome::Queued { evicted: None }
        );

        policy.set_dnd(fullscreen());
        let pumped = policy.pump(at(t0, 1), &mut host);
        assert_eq!(pumped.system.len(), 1, "排队紧急改走系统通道");
        assert_eq!(pumped.delivered.len(), 0);
        assert_eq!(pumped.drained(), 1);
        assert_eq!(host.titles(), ["占位"], "不应占用气泡槽位");
        assert_eq!(policy.queue_len(), 0);
        assert_eq!(policy.system().deliveries.len(), 1);
    }

    #[test]
    fn pump_holds_queued_reminders_during_fullscreen_and_resumes_after() {
        let t0 = Instant::now();
        let mut policy = Policy::default();
        let mut host = FakeBubbles::new(1);
        host.fill("visible");
        assert_eq!(
            policy.submit(reminder("r", "排队提醒"), t0, &mut host),
            Outcome::Queued { evicted: None }
        );

        policy.set_dnd(fullscreen());
        assert!(
            policy.pump(at(t0, 1), &mut host).is_empty(),
            "全屏期间不放行提醒"
        );
        assert_eq!(policy.queue_len(), 1);

        host.finish("visible");
        policy.set_dnd(DndState::OFF);
        let pumped = policy.pump(at(t0, 2), &mut host);
        assert_eq!(pumped.delivered.len(), 1, "退出全屏后立即放行");
        assert_eq!(pumped.drained(), 1);
        assert_eq!(host.titles(), ["排队提醒"]);
    }

    #[test]
    fn pump_skips_queued_reminder_to_send_urgent_via_system_in_fullscreen() {
        let t0 = Instant::now();
        let mut policy =
            Policy::with_system(PolicyConfig::default(), FakeSystem::with(Delivery::Toast));
        let mut host = FakeBubbles::new(1);
        host.fill("visible");
        policy.submit(reminder("r", "排队提醒"), t0, &mut host);
        policy.submit(
            Notification::urgent("排队紧急", "正文").with_source("u"),
            at(t0, 1),
            &mut host,
        );

        policy.set_dnd(fullscreen());
        let pumped = policy.pump(at(t0, 2), &mut host);
        assert_eq!(pumped.system.len(), 1, "越过静默提醒，紧急走系统通道");
        assert_eq!(pumped.delivered.len(), 0);
        assert_eq!(policy.queue_len(), 1, "提醒继续等待全屏结束");
        assert_eq!(policy.system().deliveries[0].title, "排队紧急");
    }

    #[test]
    fn urgent_system_notifications_bypass_cooldown() {
        let t0 = Instant::now();
        let mut policy =
            Policy::with_system(PolicyConfig::default(), FakeSystem::with(Delivery::Toast));
        let mut host = FakeBubbles::new(3);

        let urgent = Notification::urgent("紧急", "正文")
            .with_source("system")
            .with_dedup_key("system.urgent")
            .with_channel(ChannelPreference::System);
        policy.submit(urgent.clone(), t0, &mut host);
        assert_eq!(
            policy.submit(urgent, at(t0, 1), &mut host),
            Outcome::SystemDelivered(Delivery::Toast)
        );
        assert_eq!(policy.system().deliveries.len(), 2);
    }

    #[test]
    fn system_preference_does_not_merge_into_a_visible_bubble() {
        let t0 = Instant::now();
        let mut policy = Policy::with_system(
            PolicyConfig {
                cooldown: Duration::ZERO,
                ..PolicyConfig::default()
            },
            FakeSystem::with(Delivery::Toast),
        );
        let mut host = FakeBubbles::new(3);

        assert_eq!(
            policy.submit(reminder("shared", "同源"), t0, &mut host),
            Outcome::Shown
        );
        let system = Notification::reminder("系统版", "正文")
            .with_source("shared")
            .with_channel(ChannelPreference::System);
        assert_eq!(
            policy.submit(system, at(t0, 1), &mut host),
            Outcome::SystemDelivered(Delivery::Toast),
            "仅系统通知不能被气泡合并吞掉"
        );
        assert_eq!(host.bump_count("shared"), 0);
        assert_eq!(host.visible.len(), 1);
        assert_eq!(policy.system().deliveries.len(), 1);
    }
}
