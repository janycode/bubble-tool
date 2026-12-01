//! 通知策略引擎：同源合并、冷却抑制与等待队列（plan.md §2.2、§5.3）。
//!
//! 纯逻辑、时钟由调用方以 [`Instant`] 注入；对气泡宿主的依赖收敛到
//! [`BubbleHost`]，策略本身不接触 egui 或窗口 API，便于单元测试。
//!
//! 处理顺序：
//! 1. 同源合并（60 秒，按上次到达时间）：命中则让可见气泡计数 +1；
//! 2. 冷却（按 dedupKey，30 分钟）：重复触发直接抑制，紧急级别豁免；
//! 3. 立即上屏或进入等待队列（上限 20）；溢出按 droppable → 最旧提醒 →
//!    最旧警告的顺序淘汰，紧急级永不淘汰。

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use tracing::{debug, warn};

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
    /// 进入等待队列；`evicted` 是为腾位置而淘汰的旧通知。
    Queued { evicted: Option<Notification> },
    /// 队列已满且没有可淘汰项，新通知被丢弃。
    DroppedOverflow,
    /// 通道偏好为「仅系统通知」，已交给系统通道（含 balloon 回退）。
    SystemDelivered(Delivery),
}

/// 一次 [`Policy::pump`] 放行的结果。
#[derive(Debug, Default, PartialEq, Eq)]
pub struct PumpResult {
    /// 真正上屏的通知（不含被合并的）。
    pub delivered: Vec<Notification>,
    /// 在队列里合并到已有气泡的条数。
    pub merged: usize,
}

impl PumpResult {
    /// 本次从队列取出的通知数（上屏或合并均计入），供日志使用。
    pub fn drained(&self) -> usize {
        self.delivered.len() + self.merged
    }

    /// 本次没有从队列取出任何通知。
    pub fn is_empty(&self) -> bool {
        self.delivered.is_empty() && self.merged == 0
    }
}

/// 通知策略引擎。
pub struct Policy<S: SystemChannel = NoopSystemChannel> {
    config: PolicyConfig,
    /// dedupKey → 最近一次被接受（上屏或入队）的时间。
    cooldowns: HashMap<String, Instant>,
    /// 来源 → 最近一次到达时间，合并窗口以它为基准。
    last_arrival: HashMap<String, Instant>,
    /// 等待队列，FIFO。
    queue: VecDeque<Notification>,
    /// 仅系统通知的送达通道。
    system: S,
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
            cooldowns: HashMap::new(),
            last_arrival: HashMap::new(),
            queue: VecDeque::new(),
            system,
        }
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
        // 过期冷却项与合并时间戳先清掉，避免键空间随来源/标题无限增长。
        self.cooldowns
            .retain(|_, last| now.saturating_duration_since(*last) < self.config.cooldown);
        self.last_arrival
            .retain(|_, last| now.saturating_duration_since(*last) < self.config.merge_window);

        let source = notification.source.clone();
        let previous_arrival = self.last_arrival.insert(source.clone(), now);

        // 合并优先于冷却：同源气泡还在屏上且距上次到达不足 60 秒时，
        // 连发应显示为 ×N，而不是被默认 dedupKey（source + title）的冷却吞掉。
        // 仅系统通知不参与气泡合并，避免把「仅系统」的通知画进气泡。
        if notification.channel != ChannelPreference::System {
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
        if notification.severity != Severity::Urgent {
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
        // 仅系统通知：经过合并（跳过）与冷却判定后交给系统通道，
        // 不占用气泡槽位与等待队列。送达成功才刷新冷却；全部失败时
        // 不留下冷却，允许下一次重试。
        if notification.channel == ChannelPreference::System {
            let delivery = self.system.deliver(&notification);
            debug!(
                source = %notification.source,
                title = %notification.title,
                ?delivery,
                "仅系统通知已交给系统通道"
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
        // 重复触发不延长冷却，被溢出丢弃的通知也不应留下冷却。
        if !matches!(outcome, Outcome::DroppedOverflow) {
            self.cooldowns.insert(dedup_key, now);
        }
        outcome
    }

    /// 把等待队列喂给宿主：容量空出后按 FIFO 放行，同源且在窗口内的直接合并。
    ///
    /// 同源合并不受可见容量限制，因此先处理队首的合并，再看是否有空位。
    /// 返回本次真正上屏的通知与合并条数，供调用方写入通知历史（#6）；
    /// 合并到已有气泡的通知不算一次新的送达。`now` 用于判断排队期间合并
    /// 窗口是否仍然有效。
    pub fn pump(&mut self, now: Instant, host: &mut impl BubbleHost) -> PumpResult {
        let mut result = PumpResult::default();
        while let Some(source) = self
            .queue
            .front()
            .map(|notification| notification.source.clone())
        {
            let mergeable = self.last_arrival.get(&source).is_some_and(|last| {
                now.saturating_duration_since(*last) < self.config.merge_window
            }) && host.has_source(&source);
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
                    "等待队列已满，低优先级通知直接丢弃"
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
    }

    impl FakeBubbles {
        fn new(capacity: usize) -> Self {
            Self {
                capacity,
                visible: Vec::new(),
                bumps: HashMap::new(),
            }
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
    }

    fn reminder(source: &str, title: &str) -> Notification {
        Notification::reminder(title, "正文").with_source(source)
    }

    /// 记录送达请求的系统通道，结果由 `result` 决定。
    struct FakeSystem {
        deliveries: Vec<Notification>,
        result: Delivery,
    }

    impl FakeSystem {
        fn with(result: Delivery) -> Self {
            Self {
                deliveries: Vec::new(),
                result,
            }
        }
    }

    impl SystemChannel for FakeSystem {
        fn deliver(&mut self, notification: &Notification) -> Delivery {
            self.deliveries.push(notification.clone());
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
