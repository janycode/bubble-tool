//! 插件运行时线程：创建 Runtime/Context、加载 ES Module、执行生命周期命令。
//!
//! 线程模型：一个插件实例 = 一个 OS 线程 + 一个 `Runtime` + 一个 `Context`。
//! 命令经 crossbeam channel 进入，宿主事件经另一个 channel 返回；两侧均为同步调用，
//! 每个实例互不共享 JS 状态。

use std::any::Any;
use std::cell::Cell;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::rc::Rc;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender};
use rquickjs::{CaughtError, Context, Ctx, Exception, Function, Module, Object, Runtime};

use super::host::{self, HostBridge};
use super::memory::MemoryBudget;
use super::{PluginError, PluginErrorKind, PluginEvent, PluginSpec};

/// 运行时栈上限；QuickJS 默认 256KB，这里留出插件递归的余量。
const MAX_STACK_BYTES: usize = 512 * 1024;

pub(crate) enum Command {
    Start,
    Poll,
    Action(String),
    Stop,
}

struct ReadyInfo {
    has_on_start: bool,
    has_on_action: bool,
}

pub(crate) fn run(spec: PluginSpec, commands: Receiver<Command>, events: Sender<PluginEvent>) {
    let plugin_id = spec.id.clone();
    let fallback_events = events.clone();
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        run_inner(spec, commands, events);
    }));
    if let Err(payload) = outcome {
        send_error(
            &fallback_events,
            &plugin_id,
            PluginError::new(
                PluginErrorKind::Panic,
                format!(
                    "QuickJS 运行时线程 panic：{}",
                    panic_message(payload.as_ref())
                ),
            ),
        );
        let _ = fallback_events.send(PluginEvent::Stopped);
    }
}

/// 上报错误事件并写入 tracing，保证脚本异常/超时/超限在宿主日志可观测。
fn send_error(events: &Sender<PluginEvent>, plugin_id: &str, error: PluginError) {
    tracing::warn!(
        plugin = plugin_id,
        kind = ?error.kind,
        message = %error.message,
        "插件运行时错误"
    );
    let _ = events.send(PluginEvent::Error(error));
}

fn run_inner(spec: PluginSpec, commands: Receiver<Command>, events: Sender<PluginEvent>) {
    let budget = MemoryBudget::new(spec.memory_limit_bytes);
    let runtime = match Runtime::new_with_alloc(budget.allocator()) {
        Ok(runtime) => runtime,
        Err(error) => {
            send_error(
                &events,
                &spec.id,
                PluginError::new(
                    PluginErrorKind::Startup,
                    format!("创建 QuickJS Runtime 失败：{error}"),
                ),
            );
            let _ = events.send(PluginEvent::Stopped);
            return;
        }
    };

    // 内存上限由自定义 allocator 在创建 Context 与加载模块之前生效。
    runtime.set_max_stack_size(MAX_STACK_BYTES);

    let deadline = Rc::new(Cell::new(Instant::now() + spec.poll_timeout));
    let interrupted = Rc::new(Cell::new(false));
    {
        let deadline = deadline.clone();
        let interrupted = interrupted.clone();
        runtime.set_interrupt_handler(Some(Box::new(move || {
            if Instant::now() >= deadline.get() {
                interrupted.set(true);
                true
            } else {
                false
            }
        })));
    }

    let context = match Context::full(&runtime) {
        Ok(context) => context,
        Err(error) => {
            send_error(
                &events,
                &spec.id,
                PluginError::new(
                    PluginErrorKind::Startup,
                    format!("创建 QuickJS Context 失败：{error}"),
                ),
            );
            let _ = events.send(PluginEvent::Stopped);
            return;
        }
    };

    let host = Rc::new(HostBridge::new(
        spec.id.clone(),
        events.clone(),
        spec.http.clone(),
        spec.storage_limit_bytes,
        spec.storage.clone(),
    ));

    let ready = prepare(&context, &spec, host, &deadline, &interrupted, &budget);
    let ready = match ready {
        Ok(ready) => ready,
        Err(error) => {
            send_error(&events, &spec.id, error);
            let _ = events.send(PluginEvent::Stopped);
            return;
        }
    };

    let _ = events.send(PluginEvent::Ready {
        has_on_start: ready.has_on_start,
        has_on_poll: true,
        has_on_action: ready.has_on_action,
    });

    while let Ok(command) = commands.recv() {
        match command {
            Command::Start => {
                match invoke(
                    &context,
                    "__bubble_on_start",
                    None,
                    &spec,
                    &deadline,
                    &interrupted,
                    &budget,
                ) {
                    Ok(()) => {
                        let _ = events.send(PluginEvent::Started);
                    }
                    Err(error) => {
                        send_error(&events, &spec.id, error);
                    }
                }
            }
            Command::Poll => {
                let started = Instant::now();
                match invoke(
                    &context,
                    "__bubble_on_poll",
                    None,
                    &spec,
                    &deadline,
                    &interrupted,
                    &budget,
                ) {
                    Ok(()) => {
                        let _ = events.send(PluginEvent::PollFinished {
                            duration: started.elapsed(),
                        });
                    }
                    Err(error) => {
                        send_error(&events, &spec.id, error);
                    }
                }
            }
            Command::Action(action_id) => {
                if !ready.has_on_action {
                    send_error(
                        &events,
                        &spec.id,
                        PluginError::new(
                            PluginErrorKind::Script,
                            format!("main.js 未导出 onAction，无法处理动作 {action_id}"),
                        ),
                    );
                    continue;
                }
                match invoke(
                    &context,
                    "__bubble_on_action",
                    Some(&action_id),
                    &spec,
                    &deadline,
                    &interrupted,
                    &budget,
                ) {
                    Ok(()) => {
                        let _ = events.send(PluginEvent::ActionFinished { action_id });
                    }
                    Err(error) => {
                        send_error(&events, &spec.id, error);
                    }
                }
            }
            Command::Stop => break,
        }
    }

    let _ = events.send(PluginEvent::Stopped);
}

fn prepare(
    context: &Context,
    spec: &PluginSpec,
    host: Rc<HostBridge>,
    deadline: &Rc<Cell<Instant>>,
    interrupted: &Rc<Cell<bool>>,
    budget: &MemoryBudget,
) -> Result<ReadyInfo, PluginError> {
    interrupted.set(false);
    budget.reset_exceeded();
    deadline.set(Instant::now() + spec.poll_timeout);

    let attempt = context.with(|ctx| -> Result<ReadyInfo, String> {
        let result = (|| -> rquickjs::Result<ReadyInfo> {
            host::install(&ctx, host)?;

            // 先声明再求值，才能拿到 module namespace 上的导出函数。
            let module = Module::declare(ctx.clone(), "main.js", spec.main_js.clone())?;
            let (module, promise) = module.eval()?;
            promise.finish::<()>()?;

            let on_start: Option<Function> = module.get("onStart")?;
            let on_poll: Option<Function> = module.get("onPoll")?;
            let on_action: Option<Function> = module.get("onAction")?;
            let has_on_start = on_start.is_some();
            let has_on_action = on_action.is_some();
            if on_poll.is_none() {
                return Err(Exception::throw_type(
                    &ctx,
                    "main.js 未导出必需的生命周期函数 onPoll",
                ));
            }

            let globals = ctx.globals();
            globals.set("__bubble_on_start", on_start)?;
            globals.set("__bubble_on_poll", on_poll)?;
            globals.set("__bubble_on_action", on_action)?;
            globals.set("__bubble_module", module.namespace()?)?;

            Ok(ReadyInfo {
                has_on_start,
                has_on_action,
            })
        })();
        result.map_err(|error| format_caught(&ctx, error))
    });

    attempt.map_err(|message| {
        let mut error = classify(
            message,
            interrupted.get(),
            budget.exceeded(),
            spec.poll_timeout,
        );
        if error.kind == PluginErrorKind::Script {
            error.kind = PluginErrorKind::Startup;
        }
        error
    })
}

/// 执行一个生命周期函数；函数未导出时直接成功。
///
/// 每次调用都会重置中断 deadline；异常的格式化必须在 `with` 闭包内完成，
/// 因为 JS 异常值只在当前 context 作用域内有效。
fn invoke(
    context: &Context,
    global_name: &str,
    action_id: Option<&str>,
    spec: &PluginSpec,
    deadline: &Rc<Cell<Instant>>,
    interrupted: &Rc<Cell<bool>>,
    budget: &MemoryBudget,
) -> Result<(), PluginError> {
    interrupted.set(false);
    budget.reset_exceeded();
    deadline.set(Instant::now() + spec.poll_timeout);

    let config_json = spec.config.to_string();
    let attempt = context.with(|ctx| -> Result<(), String> {
        let result = (|| -> rquickjs::Result<()> {
            let function: Option<Function> = ctx.globals().get(global_name)?;
            let Some(function) = function else {
                return Ok(());
            };
            let ctx_object: Object = ctx.globals().get("__bubble_ctx")?;
            let config_value = ctx.json_parse(config_json)?;
            let config_object = config_value
                .into_object()
                .ok_or_else(|| Exception::throw_type(&ctx, "插件配置必须是 JSON 对象"))?;
            match action_id {
                Some(action_id) => {
                    function.call::<_, ()>((ctx_object, action_id.to_string(), config_object))
                }
                None => function.call::<_, ()>((ctx_object, config_object)),
            }
        })();
        result.map_err(|error| format_caught(&ctx, error))
    });

    attempt.map_err(|message| {
        classify(
            message,
            interrupted.get(),
            budget.exceeded(),
            spec.poll_timeout,
        )
    })
}

fn format_caught(ctx: &Ctx<'_>, error: rquickjs::Error) -> String {
    // Exception 的 Display 包含 message 与 stack，便于宿主日志定位。
    format!("{}", CaughtError::from_error(ctx, error))
}

fn classify(
    message: String,
    interrupted: bool,
    memory_exceeded: bool,
    timeout: Duration,
) -> PluginError {
    if interrupted {
        return PluginError::new(
            PluginErrorKind::Timeout,
            format!("生命周期调用超过 {} ms，已被中断", timeout.as_millis()),
        );
    }
    let lowered = message.to_ascii_lowercase();
    if memory_exceeded || lowered.contains("out of memory") || lowered.contains("memory limit") {
        return PluginError::new(PluginErrorKind::MemoryLimit, message);
    }
    PluginError::new(PluginErrorKind::Script, message)
}

fn panic_message(payload: &(dyn Any + Send)) -> String {
    if let Some(message) = payload.downcast_ref::<&str>() {
        (*message).to_string()
    } else if let Some(message) = payload.downcast_ref::<String>() {
        message.clone()
    } else {
        "未知 panic".to_string()
    }
}
