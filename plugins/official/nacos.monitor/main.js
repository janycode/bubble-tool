// Nacos 监控 QuickJS 插件（官方）。
// 语义对齐 nacos-tray：v3 Open API 登录/TTL 重登、服务→实例扇出、
// 实例出现/翻转/消失边沿告警、首轮基线静默；上下线写操作仅在
// config.allowWrite=true 时可用，并由宿主二次确认后触发 onAction。

const CARD_TITLE = "Nacos 监控";
const ADMIN_PREFIX = "/admin/ns";
const CONSOLE_PREFIX = "/console/ns";
const BATCH_SIZE = 8;
const AUTH_RETRIES = 2;
const SERVICE_PAGE_SIZE = 500;
const INSTANCE_PAGE_SIZE = 100;
const DEFAULT_TOKEN_TTL_SECONDS = 1200;
const TOKEN_ADVANCE_MS = 60000;

let token = "";
let tokenExpiresAt = 0;
let baseUrl = "";
let apiPrefix = ADMIN_PREFIX;
let baselinePending = true;
let prev = null;
let serviceGroups = {};
let skipChangeDetectionOnce = false;

function normalizeServer(server) {
  let text = String(server == null ? "" : server).trim();
  if (!text) throw new Error("未配置 Nacos 服务器地址");
  if (!/^https?:\/\//i.test(text)) text = "http://" + text;
  return text.replace(/\/+$/, "");
}

function baseCandidates(server) {
  const base = normalizeServer(server);
  const candidates = [base + "/v3"];
  const match = /^https?:\/\/[^/]+(\/.*)?$/i.exec(base);
  const path = match && match[1] ? match[1].replace(/\/+$/, "") : "";
  if (!path) candidates.push(base + "/nacos/v3");
  return candidates;
}

function encodeQuery(params) {
  return Object.keys(params)
    .filter(
      (key) =>
        params[key] !== undefined &&
        params[key] !== null &&
        String(params[key]) !== ""
    )
    .map((key) => encodeURIComponent(key) + "=" + encodeURIComponent(String(params[key])))
    .join("&");
}

function authHeaders() {
  if (!token) return {};
  return { accessToken: token, Authorization: "Bearer " + token };
}

function login(ctx, config) {
  let lastStatus = "无响应";
  for (const candidate of baseCandidates(config.server)) {
    const res = ctx.http.request({
      method: "POST",
      url: candidate + "/auth/user/login",
      form: {
        username: String(config.username == null ? "" : config.username),
        password: String(config.password == null ? "" : config.password)
      },
      timeout: 10
    });
    if (res.ok && res.json && res.json.accessToken) {
      token = String(res.json.accessToken);
      const ttl =
        Number(res.json.tokenTtl) > 0
          ? Number(res.json.tokenTtl)
          : DEFAULT_TOKEN_TTL_SECONDS;
      tokenExpiresAt = Date.now() + ttl * 1000 - TOKEN_ADVANCE_MS;
      baseUrl = candidate;
      ctx.log("info", "Nacos 登录成功（token TTL " + ttl + "s）");
      return;
    }
    lastStatus = "HTTP " + (res ? res.status : 0);
    if (!res || res.status !== 404) break;
  }
  token = "";
  tokenExpiresAt = 0;
  throw new Error("Nacos 登录失败：" + lastStatus);
}

function ensureLogin(ctx, config) {
  if (!token || Date.now() >= tokenExpiresAt) login(ctx, config);
}

function isUnauthorized(response) {
  return response && (response.status === 401 || response.status === 403);
}

function resetToken() {
  token = "";
  tokenExpiresAt = 0;
}

function sendAuthed(ctx, config, buildRequest) {
  let retries = 0;
  for (;;) {
    ensureLogin(ctx, config);
    const response = ctx.http.request(buildRequest());
    if (isUnauthorized(response) && retries < AUTH_RETRIES) {
      retries += 1;
      resetToken();
      continue;
    }
    return response;
  }
}

function batchAuthed(ctx, config, buildRequests) {
  let retries = 0;
  for (;;) {
    ensureLogin(ctx, config);
    const responses = ctx.http.batch(buildRequests());
    const unauthorized = responses.some(isUnauthorized);
    if (unauthorized && retries < AUTH_RETRIES) {
      retries += 1;
      resetToken();
      continue;
    }
    return responses;
  }
}

function fetchServices(ctx, config) {
  const query = encodeQuery({
    pageNo: 1,
    pageSize: SERVICE_PAGE_SIZE,
    ignoreEmptyService: true,
    withInstances: false,
    namespaceId: config.namespace
  });
  const attempt = () =>
    sendAuthed(ctx, config, () => ({
      method: "GET",
      url: baseUrl + apiPrefix + "/service/list?" + query,
      headers: authHeaders(),
      timeout: 15
    }));

  let res = attempt();
  if ((res.status === 404 || res.status === 500) && apiPrefix === ADMIN_PREFIX) {
    ctx.log("warn", "Nacos admin 服务列表不可用（HTTP " + res.status + "），改用 console 前缀");
    apiPrefix = CONSOLE_PREFIX;
    res = attempt();
  }
  if (!res.ok) throw new Error("获取 Nacos 服务列表失败：HTTP " + res.status);
  const data = res.json && res.json.data;
  return data && Array.isArray(data.pageItems) ? data.pageItems : [];
}

function instanceHosts(payload) {
  const data = payload && payload.data;
  if (Array.isArray(data)) return data;
  if (data && Array.isArray(data.hosts)) return data.hosts;
  if (data && Array.isArray(data.pageItems)) return data.pageItems;
  return [];
}

function compileServiceFilter(text) {
  const patterns = String(text == null ? "" : text)
    .split(/[\s,，;]+/)
    .map((pattern) => pattern.trim())
    .filter(Boolean);
  if (patterns.length === 0) return null;
  return patterns.map((pattern) => {
    const source = pattern
      .split("*")
      .map((part) => part.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"))
      .join(".*");
    return new RegExp("^" + source + "$", "i");
  });
}

function applyServiceFilter(services, filter) {
  const patterns = compileServiceFilter(filter);
  if (!patterns) return services;
  return services.filter((service) => {
    const name = String(service.name == null ? "" : service.name);
    return patterns.some((pattern) => pattern.test(name));
  });
}

function fetchInstances(ctx, config, services) {
  const results = [];
  for (let start = 0; start < services.length; start += BATCH_SIZE) {
    const chunk = services.slice(start, start + BATCH_SIZE);
    const buildRequests = () =>
      chunk.map((service) => {
        const query = encodeQuery({
          serviceName: service.name,
          groupName: service.groupName || "DEFAULT_GROUP",
          clusterName: config.cluster,
          pageNo: 1,
          pageSize: INSTANCE_PAGE_SIZE,
          namespaceId: config.namespace
        });
        return {
          method: "GET",
          url: baseUrl + apiPrefix + "/instance/list?" + query,
          headers: authHeaders(),
          timeout: 15
        };
      });
    const responses = batchAuthed(ctx, config, buildRequests);
    for (let index = 0; index < chunk.length; index += 1) {
      results.push({ service: chunk[index], response: responses[index] });
    }
  }
  return results;
}

// 实例键与写请求去重键同构，供写后刷新按服务名 + IP + 端口定位目标实例。
function writeInstanceKey(service, ip, port) {
  return service + ":" + ip + ":" + port;
}

// 写操作只改 enabled，healthy 要等下一次心跳才恢复；写后立即刷新必然采到中间态。
// 1. 依操作意图改写实例状态，使基线与真实目标一致，避免 healthy 延迟触发补弹。
// 2. 目标实例不存在（例如该服务查询失败）时返回 null，由调用方保留原基线。
function applyWriteIntent(instance, request) {
  if (!instance) return null;
  const next = Object.assign({}, instance);
  next.online = request.enable;
  next.healthy = request.enable;
  return next;
}

function buildState(results) {
  const next = {};
  const failed = [];
  for (const entry of results) {
    const response = entry.response;
    if (!response || !response.ok) {
      failed.push(String(entry.service.name || ""));
      continue;
    }
    const serviceName = String(entry.service.name || "");
    for (const host of instanceHosts(response.json)) {
      const ip = String(host.ip == null ? "" : host.ip);
      const port = Number(host.port);
      if (!ip || !port) continue;
      const key = serviceName + ":" + ip + ":" + port;
      next[key] = {
        service: serviceName,
        ip: ip,
        port: port,
        online: host.enabled !== false && host.healthy !== false,
        healthy: host.healthy !== false,
        weight: host.weight,
        cluster: host.clusterName
      };
    }
  }

  // 部分服务查询失败时保留其上一轮实例，避免误报「消失」。
  if (failed.length > 0) {
    const failedServices = {};
    for (const serviceName of failed) failedServices[serviceName] = true;
    const previous = prev || {};
    for (const key of Object.keys(previous)) {
      if (failedServices[previous[key].service]) next[key] = previous[key];
    }
  }
  return { next, failed };
}

// 备注名按「IP=备注名」逐行配置，空行与 # 注释忽略，重复项以最后一行为准。
function parseInstanceAliases(text) {
  const aliases = {};
  const lines = String(text == null ? "" : text).split(/\r?\n/);
  for (const line of lines) {
    const trimmed = line.trim();
    if (!trimmed || trimmed.charAt(0) === "#") continue;
    const separator = trimmed.indexOf("=");
    if (separator < 0) continue;
    const ip = trimmed.slice(0, separator).trim();
    const alias = trimmed.slice(separator + 1).trim();
    if (!ip) continue;
    if (alias) aliases[ip] = alias;
    else delete aliases[ip];
  }
  return aliases;
}

function instanceEndpoint(instance) {
  return instance.ip + ":" + instance.port;
}

// 提醒文案里的实例标识：有备注名时用备注名，否则用 IP:端口。
function instanceTarget(aliases, service, ip, endpoint) {
  const alias = aliases[ip];
  if (alias) {
    return service + " " + alias;
  }
  return service + " " + endpoint;
}

function instanceTitle(aliases, instance, online) {
  const target = instanceTarget(
    aliases,
    instance.service,
    instance.ip,
    instanceEndpoint(instance)
  );
  return target + (online ? " 上线" : " 下线");
}

function notifyChange(ctx, config, severity, title, body, dedupKey) {
  ctx.notify({
    severity: severity,
    title: title,
    body: body,
    dedupKey: dedupKey,
    actions: [{ label: "打开控制台", openUrl: normalizeServer(config.server) }]
  });
}

function detectChanges(ctx, config, next) {
  const previous = prev || {};
  const aliases = parseInstanceAliases(config.instanceAliases);
  for (const key of Object.keys(next)) {
    const current = next[key];
    const before = previous[key];
    if (!before) {
      notifyChange(
        ctx,
        config,
        "info",
        instanceTitle(aliases, current, current.online),
        instanceEndpoint(current),
        key
      );
    } else if (before.online !== current.online) {
      notifyChange(
        ctx,
        config,
        current.online ? "info" : "warn",
        instanceTitle(aliases, current, current.online),
        instanceEndpoint(current),
        key
      );
    }
  }
  for (const key of Object.keys(previous)) {
    if (!next[key]) {
      notifyChange(
        ctx,
        config,
        "warn",
        instanceTitle(aliases, previous[key], false),
        instanceEndpoint(previous[key]),
        key
      );
    }
  }
}

function formatClock(nowMs) {
  const d = new Date(nowMs);
  const pad = (n) => String(n).padStart(2, "0");
  return pad(d.getHours()) + ":" + pad(d.getMinutes()) + ":" + pad(d.getSeconds());
}

// 服务明细卡：每个服务一段，实例逐行（预览面板参考 nacos-tray 展示）。
function buildServiceCards(services, next, lastOnline) {
  const byService = {};
  for (const key of Object.keys(next)) {
    const inst = next[key];
    const list = byService[inst.service];
    if (list) list.push(inst);
    else byService[inst.service] = [inst];
  }
  const cards = [];
  for (const service of services) {
    const name = String(service.name == null ? "" : service.name);
    const list = byService[name] || [];
    let online = 0;
    const instances = list.map((inst) => {
      if (inst.online) online += 1;
      const key = name + ":" + inst.ip + ":" + inst.port;
      return {
        name: inst.ip + ":" + inst.port,
        online: inst.online,
        healthy: inst.healthy,
        weight: String(inst.weight == null ? "" : inst.weight),
        cluster: String(inst.cluster == null ? "" : inst.cluster),
        lastOnline: String((lastOnline && lastOnline[key]) || "")
      };
    });
    cards.push({
      name: name,
      port: list.length > 0 ? String(list[0].port) : "",
      online: online,
      total: list.length,
      instances: instances
    });
  }
  return cards;
}

function publishCard(ctx, services, next, failedCount, lastOnline, config) {
  const keys = Object.keys(next);
  let online = 0;
  for (const key of keys) if (next[key].online) online += 1;
  const total = keys.length;
  const degraded = failedCount > 0;
  const items = [
    {
      label: "在线实例",
      value: online + "/" + total,
      tone: online < total ? "warn" : "ok"
    },
    { label: "服务", value: String(services.length), tone: "neutral" }
  ];
  if (degraded) {
    items.push({
      label: "采集异常",
      value: failedCount + " 个服务",
      tone: "warn"
    });
  }
  ctx.setCard({
    title: CARD_TITLE,
    status: online < total || degraded ? "warn" : "ok",
    items: items,
    services: buildServiceCards(services, next, lastOnline),
    link: normalizeServer(config.server)
  });
}

// writeIntent 为写操作意图（含 service/ip/port/enable），由 refreshAfterWrite 传入；
// 缺省表示普通轮询，基线完全取当次采集值。
function pollOnce(ctx, config, writeIntent) {
  const now = Date.now();
  // 采集间隔由宿主调度负责；onPoll 表示一次明确的采集请求（定时或 F5/写后立即刷新），
  // 这里不能再按配置间隔跳过，否则控制台刷新与写后状态纠正都会失效。
  const savedPrev = ctx.storage.get("prev");
  const initialized = ctx.storage.get("initialized");
  const savedLastOnline = ctx.storage.get("lastOnline") || {};
  // 重启后先恢复上一轮基线，否则本轮所有在线实例都会被误记为「刚刚上线」。
  if (!prev && savedPrev && typeof savedPrev === "object") prev = savedPrev;
  ctx.log(
    "debug",
    "Nacos 启动：" +
      (initialized ? "有" : "无") +
      "历史基线（" +
      (savedPrev && typeof savedPrev === "object" ? Object.keys(savedPrev).length : 0) +
      " 个实例），本轮静默重建"
  );

  const services = applyServiceFilter(
    fetchServices(ctx, config),
    config.servicesFilter
  );
  // 记录服务所属分组，供上下线写接口使用；分组名不在卡片模型里。
  serviceGroups = {};
  for (const service of services) {
    const name = String(service.name == null ? "" : service.name);
    if (name) {
      serviceGroups[name] = String(service.groupName || "DEFAULT_GROUP");
    }
  }
  const results = fetchInstances(ctx, config, services);
  const collected = buildState(results);

  if (services.length > 0 && collected.failed.length === services.length) {
    throw new Error("Nacos 实例查询全部失败：" + collected.failed.join("、"));
  }

  // 写后刷新：把目标实例对齐为操作意图，避免 healthy 恢复延迟污染基线造成补弹。
  // 1. 对齐先于边沿检测与基线写入，使卡片与基线都反映操作目标而非中间态。
  // 2. 目标实例本轮缺失时以旧基线的同键实例兜底，防止刷新失败后留下未对齐基线。
  let next = collected.next;
  if (writeIntent) {
    const key = writeInstanceKey(
      String(writeIntent.service),
      String(writeIntent.ip),
      Number(writeIntent.port)
    );
    const source = collected.next[key] || (prev ? prev[key] : null);
    const aligned = applyWriteIntent(source, writeIntent);
    if (aligned) {
      next = Object.assign({}, collected.next, { [key]: aligned });
    }
  }

  // 手动上下线后的刷新跳过边沿比较，改由操作留痕通知记录本次变更。
  if (!baselinePending && !skipChangeDetectionOnce) {
    detectChanges(ctx, config, next);
  }
  skipChangeDetectionOnce = false;

  // 最近上线时间：实例由离线转在线时记录，用于卡片展示。
  const lastOnline = Object.assign({}, savedLastOnline);
  for (const key of Object.keys(next)) {
    const inst = next[key];
    if (!inst.online) continue;
    const before = prev && prev[key];
    if (!before || !before.online) lastOnline[key] = formatClock(now);
  }
  for (const key of Object.keys(lastOnline)) {
    if (!next[key]) delete lastOnline[key];
  }
  ctx.storage.set("lastOnline", lastOnline);

  publishCard(ctx, services, next, collected.failed.length, lastOnline, config);

  baselinePending = false;
  prev = next;
  ctx.storage.set("prev", prev);
  ctx.storage.set("initialized", true);
}

// --- 上下线写操作（仅 config.allowWrite=true，且由宿主二次确认触发） ---

function parseWriteRequest(actionId) {
  let payload;
  try {
    payload = JSON.parse(String(actionId == null ? "" : actionId));
  } catch (error) {
    throw new Error("无效的实例操作请求");
  }
  const service = String(payload.service == null ? "" : payload.service).trim();
  const ip = String(payload.ip == null ? "" : payload.ip).trim();
  const port = Number(payload.port);
  if (!service || !ip || !Number.isInteger(port) || port <= 0) {
    throw new Error("无效的实例操作参数");
  }
  if (typeof payload.enable !== "boolean") {
    throw new Error("无效的实例操作状态");
  }
  return {
    service: service,
    ip: ip,
    port: port,
    enable: payload.enable,
    cluster: String(payload.cluster == null ? "" : payload.cluster).trim()
  };
}

function operationLabel(enable) {
  return enable ? "上线" : "下线";
}

function writeInstance(ctx, config, request) {
  ensureLogin(ctx, config);
  const query = encodeQuery({
    serviceName: request.service,
    ip: request.ip,
    port: request.port,
    enabled: request.enable ? "true" : "false",
    namespaceId: config.namespace,
    groupName: serviceGroups[request.service] || "DEFAULT_GROUP",
    clusterName: request.cluster || config.cluster
  });
  // 写操作固定走 console 前缀：403 不降级到 admin（Q19）。
  return ctx.http.request({
    method: "PUT",
    url: baseUrl + CONSOLE_PREFIX + "/instance?" + query,
    headers: authHeaders(),
    timeout: 15
  });
}

function writeFailureMessage(status) {
  if (status === 403) {
    return "权限不足（HTTP 403）：请检查 Nacos 账号是否具备控制台写权限";
  }
  if (status === 401) {
    return "登录已失效（HTTP 401）：请检查 Nacos 账号与密码";
  }
  return "HTTP " + status;
}

function operationDedupKey(request) {
  return request.service + ":" + request.ip + ":" + request.port;
}

function reportWriteFailure(ctx, config, request, message) {
  const endpoint = request.ip + ":" + request.port;
  const aliases = parseInstanceAliases(config.instanceAliases);
  const target = instanceTarget(aliases, request.service, request.ip, endpoint);
  ctx.log(
    "warn",
    "Nacos 实例" +
      operationLabel(request.enable) +
      "失败：" +
      target +
      " - " +
      message
  );
  ctx.notify({
    severity: "warn",
    title: "Nacos 操作失败",
    body: target + "：" + message,
    dedupKey: "nacos-write-error:" + operationDedupKey(request),
    actions: [{ label: "打开控制台", openUrl: normalizeServer(config.server) }]
  });
  ctx.actionResult({ ok: false, message: message });
}

function reportWriteSuccess(ctx, config, request) {
  const endpoint = request.ip + ":" + request.port;
  const aliases = parseInstanceAliases(config.instanceAliases);
  const target = instanceTarget(aliases, request.service, request.ip, endpoint);
  const label = operationLabel(request.enable);
  ctx.notify({
    severity: "info",
    title: target + " " + label,
    body: endpoint,
    // 操作留痕不复用边沿告警的 dedupKey，允许连续操作各自入历史。
    dedupKey: "nacos-write:" + operationDedupKey(request) + ":" + Date.now(),
    // 写成功是关键反馈，立即弹出，不被同源合并或冷却吞掉。
    immediate: true,
    actions: [{ label: "打开控制台", openUrl: normalizeServer(config.server) }]
  });
  ctx.actionResult({ ok: true, message: "实例已" + label });
}

// 写成功后在请求作用域内暂存本次意图，供本轮写后刷新对齐基线。
let pendingWriteIntent = null;

function refreshAfterWrite(ctx, config) {
  skipChangeDetectionOnce = true;
  try {
    pollOnce(ctx, config, pendingWriteIntent);
    pendingWriteIntent = null;
  } catch (error) {
    skipChangeDetectionOnce = false;
    // 刷新失败时同样把意图落到存储与内存基线，避免旧基线在下一轮触发补弹。
    if (pendingWriteIntent) {
      const key = writeInstanceKey(
        String(pendingWriteIntent.service),
        String(pendingWriteIntent.ip),
        Number(pendingWriteIntent.port)
      );
      const saved = ctx.storage.get("prev");
      const source = saved && typeof saved === "object" ? saved[key] : null;
      const aligned = applyWriteIntent(source, pendingWriteIntent);
      if (aligned && saved && typeof saved === "object") {
        saved[key] = aligned;
        ctx.storage.set("prev", saved);
      }
      if (aligned) prev = Object.assign(prev || {}, { [key]: aligned });
      pendingWriteIntent = null;
    }
    ctx.log(
      "warn",
      "Nacos 写操作后刷新状态失败：" + String((error && error.message) || error)
    );
  }
}

export function onAction(ctx, actionId, config) {
  let request;
  try {
    request = parseWriteRequest(actionId);
  } catch (error) {
    ctx.actionResult({
      ok: false,
      message: String((error && error.message) || error)
    });
    return;
  }
  if (config.allowWrite !== true) {
    ctx.actionResult({
      ok: false,
      message: "未开启上下线操作，请在插件配置中启用"
    });
    return;
  }
  let response;
  try {
    response = writeInstance(ctx, config, request);
  } catch (error) {
    const detail = String((error && error.message) || error);
    // 登录或写接口返回 403 时统一提示权限，不切换 admin 路径。
    reportWriteFailure(
      ctx,
      config,
      request,
      detail.indexOf("403") >= 0 ? writeFailureMessage(403) : detail
    );
    return;
  }
  if (!response || !response.ok) {
    reportWriteFailure(
      ctx,
      config,
      request,
      writeFailureMessage(response ? response.status : 0)
    );
    return;
  }
  // 先回传成功结果：通知与 ActionResult 立即上屏，不必等写后全量刷新。
  reportWriteSuccess(ctx, config, request);
  pendingWriteIntent = {
    service: request.service,
    ip: request.ip,
    port: request.port,
    enable: request.enable
  };
  refreshAfterWrite(ctx, config);
}

const FAILURE_FLAG = "failure-notified";

export function onPoll(ctx, config) {
  try {
    pollOnce(ctx, config);
    if (ctx.storage.get(FAILURE_FLAG)) {
      ctx.storage.remove(FAILURE_FLAG);
      ctx.notify({
        severity: "info",
        title: "Nacos 恢复",
        body: "Nacos 采集已恢复正常",
        dedupKey: "nacos-connection-recovered"
      });
    }
  } catch (error) {
    if (!ctx.storage.get(FAILURE_FLAG)) {
      ctx.storage.set(FAILURE_FLAG, true);
      ctx.notify({
        severity: "warn",
        title: "Nacos 采集失败",
        body: String((error && error.message) || error),
        dedupKey: "nacos-connection-error"
      });
    }
    throw error;
  }
}
