// 官方 Jenkins 构建监控插件（#24）。
//
// 职责：Basic Auth 只读访问 Jenkins，递归展开 Folder/MultiBranch 发现叶子 Job，
// 轮询 lastBuild 并在「构建开始 / 构建结束」时发通知；首轮只建立基线。
// 401/网络失败会抛出错误交给宿主管理器退避（并各提醒一次失败/恢复），
// 不在脚本内做重试或任何写操作。

const DISCOVERY_TREE = "jobs[name,url,_class]";
const BUILD_TREE =
  "number,building,result,timestamp,duration,url," +
  "actions[parameters[name,value]]," +
  "changeSet[items[id,commitId,msg,author[fullName],timestamp]]";
const MAX_DEPTH = 6;
const MAX_JOBS = 2000;
const DISCOVERY_TTL_MS = 300 * 1000;
// 协议 §11：Jenkins 轮询 6 并发（宿主 batch 上限 8）。
const BATCH_SIZE = 6;
const MAX_COMMITS = 3;
const COMMIT_MESSAGE_MAX = 80;
const SHOWN_COMMITS_LIMIT = 30;
// 构建明细最多携带条数，超出按时间倒序截断。
const MAX_CARD_BUILDS = 100;
// 快捷构建固定的 Jenkins Job 与目标宿主。
const BUILDER_JOB_PATH = "job/server-builder-image";
const BUILDER_SERVER_HOST = "10.10.0.215";
// 前端快捷构建：测试走同名独立 Job，生产走共享 Job。
const FRONTEND_TEST_SERVER_HOST = "http://10.10.0.215";
const FRONTEND_PROD_JOB_PATH = "view/prod/job/client-prod";
// 生产共享 Job 回查参数时最多扫描的构建条数。
const PROD_BUILD_SCAN_LIMIT = 20;

const STORAGE_DISCOVERY = "discovery";
const STORAGE_JOBS = "jobs";
const STORAGE_SERVER = "server";
const STORAGE_FAILING = "failing";
const STORAGE_PENDING = "pending";

const BASE64_ALPHABET =
  "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

// ---------------------------------------------------------------------------
// 基础工具
// ---------------------------------------------------------------------------

function utf8Bytes(text) {
  const bytes = [];
  for (let index = 0; index < text.length; index += 1) {
    let code = text.charCodeAt(index);
    if (code < 0x80) {
      bytes.push(code);
    } else if (code < 0x800) {
      bytes.push(0xc0 | (code >> 6), 0x80 | (code & 0x3f));
    } else if (code >= 0xd800 && code <= 0xdbff) {
      const next = index + 1 < text.length ? text.charCodeAt(index + 1) : 0;
      if (next >= 0xdc00 && next <= 0xdfff) {
        index += 1;
        code = 0x10000 + ((code - 0xd800) << 10) + (next - 0xdc00);
        bytes.push(
          0xf0 | (code >> 18),
          0x80 | ((code >> 12) & 0x3f),
          0x80 | ((code >> 6) & 0x3f),
          0x80 | (code & 0x3f)
        );
      } else {
        bytes.push(0xef, 0xbf, 0xbd);
      }
    } else if (code >= 0xdc00 && code <= 0xdfff) {
      bytes.push(0xef, 0xbf, 0xbd);
    } else {
      bytes.push(0xe0 | (code >> 12), 0x80 | ((code >> 6) & 0x3f), 0x80 | (code & 0x3f));
    }
  }
  return bytes;
}

// QuickJS 没有 btoa 时也能工作：UTF-8 字节 → base64。
function base64Encode(text) {
  const bytes = utf8Bytes(String(text));
  let output = "";
  for (let index = 0; index < bytes.length; index += 3) {
    const first = bytes[index];
    const second = index + 1 < bytes.length ? bytes[index + 1] : 0;
    const third = index + 2 < bytes.length ? bytes[index + 2] : 0;
    output += BASE64_ALPHABET.charAt(first >> 2);
    output += BASE64_ALPHABET.charAt(((first & 0x03) << 4) | (second >> 4));
    output +=
      index + 1 < bytes.length
        ? BASE64_ALPHABET.charAt(((second & 0x0f) << 2) | (third >> 6))
        : "=";
    output += index + 2 < bytes.length ? BASE64_ALPHABET.charAt(third & 0x3f) : "=";
  }
  return output;
}

function basicAuthHeader(username, apiToken) {
  return "Basic " + base64Encode(username + ":" + apiToken);
}

function encodeQuery(text) {
  const bytes = utf8Bytes(String(text));
  let output = "";
  for (let index = 0; index < bytes.length; index += 1) {
    const byte = bytes[index];
    const unreserved =
      (byte >= 0x30 && byte <= 0x39) ||
      (byte >= 0x41 && byte <= 0x5a) ||
      (byte >= 0x61 && byte <= 0x7a) ||
      byte === 0x2d ||
      byte === 0x2e ||
      byte === 0x5f ||
      byte === 0x7e;
    if (unreserved) {
      output += String.fromCharCode(byte);
    } else {
      output += "%" + (byte < 16 ? "0" : "") + byte.toString(16).toUpperCase();
    }
  }
  return output;
}

function trimTrailingSlashes(url) {
  let text = String(url || "").trim();
  while (text.length > 1 && text.charAt(text.length - 1) === "/") {
    text = text.slice(0, -1);
  }
  return text;
}

function normalizeServer(value) {
  let text = String(value || "").trim();
  if (!text) return "";
  if (text.indexOf("://") < 0) text = "http://" + text;
  const login = text.indexOf("/login");
  if (login > 0) text = text.slice(0, login);
  return trimTrailingSlashes(text);
}

function shortName(name) {
  const text = String(name || "");
  const index = text.lastIndexOf("/");
  const short = index >= 0 ? text.slice(index + 1) : text;
  return short.length > 28 ? short.slice(0, 27) + "…" : short;
}

function formatDuration(millis) {
  const value = Number(millis) || 0;
  if (value <= 0) return "-";
  const seconds = Math.floor(value / 1000);
  if (seconds < 60) return seconds + " 秒";
  if (seconds < 3600) return Math.floor(seconds / 60) + " 分 " + (seconds % 60) + " 秒";
  return (
    Math.floor(seconds / 3600) +
    " 时 " +
    Math.floor((seconds % 3600) / 60) +
    " 分"
  );
}

// ---------------------------------------------------------------------------
// 配置与 HTTP
// ---------------------------------------------------------------------------

function parseFilter(value) {
  const include = [];
  const exclude = [];
  const tokens = String(value || "").split(",");
  for (let index = 0; index < tokens.length; index += 1) {
    const token = tokens[index].trim().toLowerCase();
    if (!token) continue;
    const first = token.charAt(0);
    if (first === "!" || first === "-") {
      const rest = token.slice(1).trim();
      if (rest) exclude.push(rest);
    } else {
      include.push(token);
    }
  }
  return { include: include, exclude: exclude };
}

function matchesFilter(name, filter) {
  const lower = String(name || "").toLowerCase();
  for (let index = 0; index < filter.exclude.length; index += 1) {
    if (lower.indexOf(filter.exclude[index]) >= 0) return false;
  }
  if (filter.include.length === 0) return true;
  for (let index = 0; index < filter.include.length; index += 1) {
    if (lower.indexOf(filter.include[index]) >= 0) return true;
  }
  return false;
}

function readSettings(config) {
  const values = config || {};
  const server = normalizeServer(values.server);
  const username = String(values.username || "").trim();
  const apiToken = String(values.apiToken || "");
  if (!server) throw new Error("请先在设置中填写 Jenkins 地址");
  if (!username || !apiToken) {
    throw new Error("请先在设置中填写 Jenkins 用户名与 API Token");
  }
  return {
    server: server,
    auth: basicAuthHeader(username, apiToken),
    filter: parseFilter(values.jobsFilter),
    allowTrigger: values.allowTrigger !== false,
    quickServices: parseQuickServices(values.quickServices),
    quickWebServices: parseQuickServices(values.quickWebServices)
  };
}

// 快捷服务名：逐行 trim、去空、保序去重。
function parseQuickServices(value) {
  const seen = new Set();
  const services = [];
  const lines = String(value == null ? "" : value).split(/\r?\n/);
  for (let index = 0; index < lines.length; index += 1) {
    const name = lines[index].trim();
    if (!name || seen.has(name)) continue;
    seen.add(name);
    services.push(name);
  }
  return services;
}

function describeHttpFailure(label, response) {
  const status = Number(response && response.status) || 0;
  const text = String((response && response.text) || "").trim();
  if (status === 403 && text.indexOf("No valid crumb") >= 0) {
    return "Jenkins 拒绝请求（HTTP 403）：CSRF crumb 无效，多为会话不匹配，请重试";
  }
  if (status === 401 || status === 403) {
    return (
      "Jenkins 认证失败（HTTP " +
      status +
      "），请检查用户名与 API Token 是否正确"
    );
  }
  if (status === 404) {
    return "Jenkins 路径不存在（HTTP 404），请检查地址或 Job 名称";
  }
  if (status === 0) {
    return "无法连接 Jenkins：" + (text || "网络错误");
  }
  return label + "失败（HTTP " + status + (text ? "：" + text : "") + "）";
}

function getJson(ctx, auth, url, label) {
  const response = ctx.http.request({
    method: "GET",
    url: url,
    headers: { Authorization: auth, Accept: "application/json" }
  });
  if (!response || !response.ok) {
    throw new Error(describeHttpFailure(label, response));
  }
  const data = response.json;
  if (!data || typeof data !== "object") {
    throw new Error(label + "返回的不是 JSON，请检查地址是否指向 Jenkins");
  }
  return data;
}

// 读操作响应；失败只记日志并返回 null，用于 crumb 这类「拿不到就降级」的场景。
function tryGet(ctx, auth, url, label) {
  let response;
  try {
    response = ctx.http.request({
      method: "GET",
      url: url,
      headers: { Authorization: auth, Accept: "application/json" }
    });
  } catch (error) {
    ctx.log("warn", label + "异常：" + (error && error.message ? error.message : String(error)));
    return null;
  }
  if (!response || !response.ok) {
    ctx.log(
      "warn",
      label + "失败（HTTP " + (Number(response && response.status) || 0) + "），将不带 crumb 继续"
    );
    return null;
  }
  return response;
}

// 从 Set-Cookie 中取会话键值对，丢掉 Path/HttpOnly 这类属性段。
function sessionCookie(response) {
  const headers = (response && response.headers) || {};
  const raw = String(headers["set-cookie"] || "");
  if (!raw) return "";
  const attributes = ["path", "domain", "expires", "max-age", "samesite", "secure", "httponly"];
  const pairs = [];
  const parts = raw.split(";");
  for (let index = 0; index < parts.length; index += 1) {
    const part = parts[index].trim();
    const split = part.indexOf("=");
    if (split <= 0) continue;
    if (attributes.indexOf(part.slice(0, split).trim().toLowerCase()) >= 0) continue;
    pairs.push(part);
  }
  return pairs.join("; ");
}

// Jenkins 的 crumb 绑定会话：crumbIssuer 下发的 JSESSIONID 必须随写操作回传，
// 否则服务端判定 crumb 无效并 403；取不到时返回空对象按原样发送。
function fetchCrumb(ctx, auth, server) {
  const response = tryGet(
    ctx,
    auth,
    trimTrailingSlashes(server) + "/crumbIssuer/api/json",
    "获取 CSRF crumb"
  );
  if (!response) return {};
  const text = String((response && response.text) || "").trim();
  if (!text) return {};
  let data;
  try {
    data = JSON.parse(text);
  } catch (error) {
    ctx.log("warn", "CSRF crumb 响应不是 JSON，将不带 crumb 继续");
    return {};
  }
  const crumb = String(data && data.crumb ? data.crumb : "").trim();
  // 默认字段名 Jenkins-Crumb；服务端自定义时以其返回值为准。
  let field = String(data && data.crumbRequestField ? data.crumbRequestField : "").trim();
  if (!field) field = "Jenkins-Crumb";
  if (!crumb) return {};
  const cookie = sessionCookie(response);
  if (!cookie) ctx.log("warn", "CSRF crumb 未带回会话 cookie，写操作可能被 403 拒绝");
  return { name: field, value: crumb, cookie: cookie };
}

// 触发成功后回填队列中的下一个构建号，中止才有号可停。
function readNextBuildNumber(ctx, auth, server, jobPath) {
  const data = getJson(
    ctx,
    auth,
    trimTrailingSlashes(server) +
      "/" +
      jobPath +
      "/api/json?tree=" +
      encodeQuery("nextBuildNumber"),
    "下一构建号"
  );
  const next = Number(data && data.nextBuildNumber) || 0;
  return next > 0 ? next : 0;
}

// 触发响应 Location 指向队列项，队列期间中止要靠它；取不到返回 0。
function queueItemId(response) {
  const headers = (response && response.headers) || {};
  const location = String(headers.location || headers.Location || "");
  const marker = "/queue/item/";
  const start = location.indexOf(marker);
  if (start < 0) return 0;
  const rest = location.slice(start + marker.length);
  const end = rest.indexOf("/");
  const text = end >= 0 ? rest.slice(0, end) : rest;
  if (!/^\d+$/.test(text)) return 0;
  return Number(text);
}

// 排队中的构建还没有构建号，按号中止必然 404；先取消队列项。
// 已开始执行或读不到队列项时返回 false，交给按号中止。
function cancelQueuedItem(ctx, auth, server, queueId) {
  const base = trimTrailingSlashes(server);
  const info = tryGet(
    ctx,
    auth,
    base + "/queue/item/" + queueId + "/api/json?tree=" + encodeQuery("id,executable[number]"),
    "读取队列项"
  );
  if (!info) return false;
  let data;
  try {
    data = JSON.parse(String((info && info.text) || ""));
  } catch (error) {
    return false;
  }
  if (data && data.executable) return false;
  const crumb = fetchCrumb(ctx, auth, server);
  const headers = { Authorization: auth, Accept: "application/json" };
  if (crumb.name) headers[crumb.name] = crumb.value;
  if (crumb.cookie) headers.Cookie = crumb.cookie;
  const response = ctx.http.request({
    method: "POST",
    url: base + "/queue/cancelItem?id=" + queueId,
    headers: headers
  });
  return Boolean(response && response.ok);
}

// 通用队列匹配：按 Job 路径后缀与若干参数片段找等待中的队列项 id。
function queuedItemIdByParams(ctx, auth, server, jobPath, paramTexts) {
  const info = tryGet(
    ctx,
    auth,
    trimTrailingSlashes(server) + "/queue/api/json?tree=" + encodeQuery("items[id,task[url],params]"),
    "读取构建队列"
  );
  if (!info) return 0;
  let data;
  try {
    data = JSON.parse(String((info && info.text) || ""));
  } catch (error) {
    return 0;
  }
  const items = (data && data.items) || [];
  const suffix = "/" + jobPath;
  for (let index = 0; index < items.length; index += 1) {
    const item = items[index] || {};
    const url = String((item.task && item.task.url) || "");
    if (url.indexOf(suffix) < 0) continue;
    const params = String(item.params || "");
    let matched = true;
    for (let i = 0; i < paramTexts.length; i += 1) {
      if (params.indexOf(paramTexts[i]) < 0) {
        matched = false;
        break;
      }
    }
    if (!matched) continue;
    const id = Number(item.id) || 0;
    if (id > 0) return id;
  }
  return 0;
}

// 回查共享 Job 最近若干构建的参数，匹配目标值后返回最新构建号。
function buildNumberByParam(ctx, auth, server, jobPath, paramName, paramValue) {
  const tree = "builds[number,building,actions[parameters[name,value]]]";
  const info = tryGet(
    ctx,
    auth,
    trimTrailingSlashes(server) + "/" + jobPath + "/api/json?tree=" + encodeQuery(tree),
    "读取构建参数"
  );
  if (!info) return 0;
  let data;
  try {
    data = JSON.parse(String((info && info.text) || ""));
  } catch (error) {
    return 0;
  }
  const builds = (data && data.builds) || [];
  let best = 0;
  const limit = Math.min(builds.length, PROD_BUILD_SCAN_LIMIT);
  for (let index = 0; index < limit; index += 1) {
    const node = builds[index] || {};
    const number = Number(node.number) || 0;
    if (number <= best) continue;
    const actions = Array.isArray(node.actions) ? node.actions : [];
    for (let a = 0; a < actions.length; a += 1) {
      const params = actions[a] && actions[a].parameters;
      if (!Array.isArray(params)) continue;
      for (let p = 0; p < params.length; p += 1) {
        const item = params[p] || {};
        if (String(item.name || "") !== paramName) continue;
        if (String(item.value || "") !== paramValue) continue;
        best = number;
      }
    }
  }
  return best;
}

// 按构建号中止指定 Job 的构建。
function stopBuildByNumber(ctx, auth, server, jobPath, number) {
  const crumb = fetchCrumb(ctx, auth, server);
  const headers = { Authorization: auth, Accept: "application/json" };
  if (crumb.name) headers[crumb.name] = crumb.value;
  if (crumb.cookie) headers.Cookie = crumb.cookie;
  const response = ctx.http.request({
    method: "POST",
    url: trimTrailingSlashes(server) + "/" + jobPath + "/" + number + "/stop",
    headers: headers
  });
  return Boolean(response && response.ok);
}

// 中止兜底定位：先按 Job 与参数找排队项，再按参数回查构建号（前端生产共享 Job 用）。
function locatePendingBuild(ctx, settings, request, jobPath) {
  const queue = queuedItemIdByParams(
    ctx,
    settings.auth,
    settings.server,
    jobPath,
    queueParamTexts(request)
  );
  if (queue > 0) return { queue: queue, number: 0 };
  if (request.kind === "frontend" && request.branch === "main") {
    const number = buildNumberByParam(
      ctx,
      settings.auth,
      settings.server,
      jobPath,
      "PROJECT_NAME",
      request.project
    );
    return { queue: 0, number: number };
  }
  return { queue: 0, number: 0 };
}

// 队列匹配用的参数片段，随类型与环境变化。
function queueParamTexts(request) {
  if (request.kind === "frontend") {
    return request.branch === "main"
      ? ["PROJECT_NAME=" + request.project]
      : ["BRANCH_NAME=test"];
  }
  return ["PROJECT=" + request.project, "BRANCH_NAME=" + request.branch];
}

// 触发用的表单参数，后端与前端两条路径完全不同。
function triggerForm(request) {
  if (request.kind === "frontend") {
    // 1. 生产走共享 Job，只传项目名；2. 测试传分支与宿主，MAIL 固定留空。
    return request.branch === "main"
      ? { PROJECT_NAME: request.project }
      : {
          BRANCH_NAME: "test",
          SERVER_HOST: FRONTEND_TEST_SERVER_HOST,
          MAIL: ""
        };
  }
  return {
    PROJECT: request.project,
    BRANCH_NAME: request.branch,
    TAG: request.branch === "main" ? "yes" : "no",
    DEPLOY_TEST: request.branch === "test" ? "yes" : "no",
    SERVER_HOST: BUILDER_SERVER_HOST
  };
}

// ---------------------------------------------------------------------------
// 递归发现（Folder / MultiBranch）
// ---------------------------------------------------------------------------

function isContainer(className) {
  if (!className) return false;
  if (className.indexOf("MatrixProject") >= 0) return false;
  return (
    className.indexOf("Folder") >= 0 || className.indexOf("MultiBranch") >= 0
  );
}

function discoverJobs(ctx, auth, server) {
  const jobs = [];
  const visited = new Set();

  function walk(container, prefix, depth) {
    if (depth > MAX_DEPTH || jobs.length >= MAX_JOBS) return;
    const containerUrl = trimTrailingSlashes(container);
    if (!containerUrl || visited.has(containerUrl)) return;
    visited.add(containerUrl);

    const data = getJson(
      ctx,
      auth,
      containerUrl + "/api/json?tree=" + encodeQuery(DISCOVERY_TREE),
      "Job 列表"
    );
    const list = Array.isArray(data.jobs) ? data.jobs : [];
    for (let index = 0; index < list.length; index += 1) {
      const node = list[index];
      if (!node || typeof node !== "object") continue;
      const name = String(node.name || "").trim();
      if (!name) continue;
      let jobUrl = String(node.url || "").trim();
      if (!jobUrl) continue;
      if (jobUrl.charAt(0) === "/") jobUrl = server + jobUrl;
      jobUrl = trimTrailingSlashes(jobUrl);
      const fullName = prefix ? prefix + "/" + name : name;
      const className = String(node._class || "");
      if (isContainer(className) && jobUrl) {
        walk(jobUrl, fullName, depth + 1);
        if (jobs.length >= MAX_JOBS) return;
        continue;
      }
      jobs.push({ name: fullName, url: jobUrl });
      if (jobs.length >= MAX_JOBS) return;
    }
  }

  walk(server, "", 0);
  return jobs;
}

function loadCachedJobs(ctx, server) {
  const cache = ctx.storage.get(STORAGE_DISCOVERY);
  if (!cache || typeof cache !== "object" || cache.server !== server) return null;
  if (!Array.isArray(cache.jobs)) return null;
  const cachedAt = Number(cache.at) || 0;
  if (!cachedAt || Date.now() - cachedAt > DISCOVERY_TTL_MS) return null;
  const jobs = [];
  for (let index = 0; index < cache.jobs.length; index += 1) {
    const entry = cache.jobs[index];
    if (!entry || typeof entry !== "object") continue;
    const name = String(entry.name || "").trim();
    const url = String(entry.url || "").trim();
    if (name && url) jobs.push({ name: name, url: url });
  }
  return jobs;
}

// ---------------------------------------------------------------------------
// lastBuild 解析
// ---------------------------------------------------------------------------

function resolveParam(node, names) {
  const wanted = [];
  for (let index = 0; index < names.length; index += 1) {
    wanted.push(String(names[index]).toUpperCase());
  }
  const actions = Array.isArray(node.actions) ? node.actions : [];
  const candidates = [];
  for (let actionIndex = 0; actionIndex < actions.length; actionIndex += 1) {
    const action = actions[actionIndex];
    if (!action || typeof action !== "object") continue;
    const parameters = Array.isArray(action.parameters) ? action.parameters : [];
    for (let parameterIndex = 0; parameterIndex < parameters.length; parameterIndex += 1) {
      const parameter = parameters[parameterIndex];
      if (!parameter || typeof parameter !== "object") continue;
      const name = String(parameter.name || "").toUpperCase();
      const value = parameter.value;
      if (typeof value === "string" && value.trim()) {
        candidates.push({ name: name, value: value.trim() });
      }
    }
  }
  for (let wantedIndex = 0; wantedIndex < wanted.length; wantedIndex += 1) {
    for (let candidateIndex = 0; candidateIndex < candidates.length; candidateIndex += 1) {
      if (candidates[candidateIndex].name === wanted[wantedIndex]) {
        return candidates[candidateIndex].value;
      }
    }
  }
  return "";
}

function resolveBranch(node) {
  const branch = resolveParam(node, ["BRANCH_NAME", "BRANCH"]);
  if (branch) return branch;
  const actions = Array.isArray(node.actions) ? node.actions : [];
  for (let actionIndex = 0; actionIndex < actions.length; actionIndex += 1) {
    const action = actions[actionIndex];
    if (!action || typeof action !== "object") continue;
    const parameters = Array.isArray(action.parameters) ? action.parameters : [];
    for (let parameterIndex = 0; parameterIndex < parameters.length; parameterIndex += 1) {
      const parameter = parameters[parameterIndex];
      if (!parameter || typeof parameter !== "object") continue;
      const name = String(parameter.name || "").toUpperCase();
      const value = parameter.value;
      if (name.indexOf("BRANCH") >= 0 && typeof value === "string" && value.trim()) {
        return value.trim();
      }
    }
  }
  return "";
}

function parseBuild(node) {
  if (!node || typeof node !== "object" || Array.isArray(node)) {
    throw new Error("lastBuild 响应不是 JSON 对象");
  }
  const changeSet =
    node.changeSet && typeof node.changeSet === "object" ? node.changeSet : {};
  const items = Array.isArray(changeSet.items) ? changeSet.items : [];
  const seen = new Set();
  const commits = [];
  for (let index = 0; index < items.length; index += 1) {
    const item = items[index];
    if (!item || typeof item !== "object") continue;
    const id = String(item.commitId || item.id || "").trim();
    if (!id || seen.has(id)) continue;
    seen.add(id);
    let author = "";
    if (item.author && typeof item.author === "object") {
      author = String(item.author.fullName || "").trim();
    }
    commits.push({ id: id, msg: String(item.msg || "").trim(), author: author });
  }
  return {
    number: Number(node.number) || 0,
    building: node.building === true,
    result: typeof node.result === "string" ? node.result : "",
    timestamp: Number(node.timestamp) || 0,
    duration: Number(node.duration) || 0,
    url: String(node.url || "").trim(),
    branch: resolveBranch(node),
    project: resolveParam(node, ["PROJECT", "PROJECT_NAME"]),
    commits: commits
  };
}

function fetchBuilds(ctx, auth, jobs) {
  const entries = [];
  for (let start = 0; start < jobs.length; start += BATCH_SIZE) {
    const chunk = jobs.slice(start, start + BATCH_SIZE);
    const requests = [];
    for (let index = 0; index < chunk.length; index += 1) {
      requests.push({
        method: "GET",
        url: chunk[index].url + "/lastBuild/api/json?tree=" + encodeQuery(BUILD_TREE),
        headers: { Authorization: auth, Accept: "application/json" }
      });
    }
    const responses = ctx.http.batch(requests);
    if (!Array.isArray(responses) || responses.length !== chunk.length) {
      throw new Error("HTTP batch 返回数量与请求不一致");
    }
    for (let index = 0; index < chunk.length; index += 1) {
      entries.push({ job: chunk[index], response: responses[index] });
    }
  }
  return entries;
}

// ---------------------------------------------------------------------------
// 构建事件与状态
// ---------------------------------------------------------------------------

function jobKey(name) {
  return "j:" + name;
}

function commitIds(commits) {
  const ids = [];
  const seen = new Set();
  for (let index = 0; index < commits.length; index += 1) {
    const id = commits[index].id;
    if (!id || seen.has(id)) continue;
    seen.add(id);
    ids.push(id);
  }
  return ids;
}

function freshCommits(commits, shown) {
  const seen = new Set(shown || []);
  const fresh = [];
  for (let index = 0; index < commits.length; index += 1) {
    const commit = commits[index];
    if (!commit.id || seen.has(commit.id)) continue;
    seen.add(commit.id);
    fresh.push(commit);
  }
  return fresh;
}

function mergeShown(previous, fresh) {
  // 新展示的 commit 放在前面，只保留最近 SHOWN_COMMITS_LIMIT 个 id 供后续去重。
  const seen = new Set();
  const merged = [];
  const newest = commitIds(fresh);
  for (let index = 0; index < newest.length; index += 1) {
    if (seen.has(newest[index])) continue;
    seen.add(newest[index]);
    merged.push(newest[index]);
  }
  const older = previous || [];
  for (let index = 0; index < older.length; index += 1) {
    if (seen.has(older[index])) continue;
    seen.add(older[index]);
    merged.push(older[index]);
  }
  return merged.slice(0, SHOWN_COMMITS_LIMIT);
}

function formatCommit(commit) {
  let message = String(commit.msg || "")
    .replace(/\s+/g, " ")
    .trim();
  if (message.length > COMMIT_MESSAGE_MAX) {
    message = message.slice(0, COMMIT_MESSAGE_MAX) + "…";
  }
  let line = "「" + String(commit.id || "").slice(0, 7) + "」 " + message;
  if (commit.author) line += " <" + commit.author + ">";
  return line;
}

function buildActions(job, info) {
  const url = info.url || job.url;
  if (
    url &&
    (url.indexOf("http://") === 0 || url.indexOf("https://") === 0)
  ) {
    return [{ label: "查看构建", openUrl: url }];
  }
  return [];
}

function eventTitle(jobName, info, action) {
  const project = info.project || shortName(jobName);
  const branch = info.branch ? " " + info.branch : "";
  return project + branch + " " + action;
}

function startNotification(job, info) {
  return {
    severity: "info",
    title: eventTitle(job.name, info, "开始构建"),
    body: "构建 #" + info.number + " 已开始",
    dedupKey: job.name + "#" + info.number + ":start",
    actions: buildActions(job, info)
  };
}

function endNotification(job, info, fresh) {
  const success = info.result === "SUCCESS";
  const lines = [
    "构建 #" +
      info.number +
      " " +
      (success ? "成功" : info.result || "失败") +
      "（用时 " +
      formatDuration(info.duration) +
      "）"
  ];
  const shown = fresh.slice(0, MAX_COMMITS);
  for (let index = 0; index < shown.length; index += 1) {
    lines.push(formatCommit(shown[index]));
  }
  if (fresh.length > MAX_COMMITS) {
    lines.push("等 " + fresh.length + " 条");
  }
  return {
    severity: success ? "info" : "warn",
    title: eventTitle(job.name, info, success ? "构建成功" : "构建失败"),
    body: lines.join("\n"),
    dedupKey: job.name + "#" + info.number + ":end",
    actions: buildActions(job, info)
  };
}

function baseState(info, notifiedBuild, shownCommits) {
  return {
    initialized: true,
    lastNumber: info.number || 0,
    notifiedBuild: notifiedBuild,
    lastResult: info.building ? "BUILDING" : info.result || "",
    lastTimestamp: info.timestamp || 0,
    lastDuration: info.duration || 0,
    lastUrl: info.url || "",
    lastBranch: info.branch || "",
    lastProject: info.project || "",
    shownCommits: shownCommits
  };
}

function blankState() {
  return {
    initialized: true,
    lastNumber: 0,
    notifiedBuild: 0,
    lastResult: "",
    lastTimestamp: 0,
    lastDuration: 0,
    lastUrl: "",
    lastBranch: "",
    lastProject: "",
    shownCommits: []
  };
}

function copyState(previous) {
  return {
    initialized: true,
    lastNumber: Number(previous.lastNumber) || 0,
    notifiedBuild: Number(previous.notifiedBuild) || 0,
    lastResult: String(previous.lastResult || ""),
    lastTimestamp: Number(previous.lastTimestamp) || 0,
    lastDuration: Number(previous.lastDuration) || 0,
    lastUrl: String(previous.lastUrl || ""),
    lastBranch: String(previous.lastBranch || ""),
    lastProject: String(previous.lastProject || ""),
    shownCommits: Array.isArray(previous.shownCommits)
      ? previous.shownCommits.slice()
      : []
  };
}

function advanceJobState(job, info, previous) {
  if (!previous || !previous.initialized) {
    // 首轮基线：已经在构建的构建不补发开始提醒，但结束后正常提醒。
    const state = info.building
      ? baseState(info, Math.max(info.number - 1, 0), [])
      : baseState(info, info.number, commitIds(info.commits));
    return { state: state, notification: null };
  }

  const state = copyState(previous);
  let notification = null;
  if (info.building) {
    if (info.number > state.lastNumber) {
      state.lastNumber = info.number;
      state.lastResult = "BUILDING";
      state.lastTimestamp = info.timestamp;
      state.lastDuration = info.duration;
      state.lastUrl = info.url;
      state.lastBranch = info.branch;
      state.lastProject = info.project;
      notification = startNotification(job, info);
    }
    return { state: state, notification: notification };
  }

  if (info.number > state.notifiedBuild) {
    const fresh = freshCommits(info.commits, state.shownCommits);
    notification = endNotification(job, info, fresh);
    state.notifiedBuild = info.number;
    state.shownCommits = mergeShown(state.shownCommits, fresh);
  }
  state.lastNumber = Math.max(info.number || 0, state.lastNumber);
  state.lastResult = info.result || "UNKNOWN";
  state.lastTimestamp = info.timestamp || state.lastTimestamp;
  state.lastDuration = info.duration || 0;
  state.lastUrl = info.url || state.lastUrl;
  state.lastBranch = info.branch || state.lastBranch;
  state.lastProject = info.project || state.lastProject;
  return { state: state, notification: notification };
}

function readJobStates(ctx) {
  const stored = ctx.storage.get(STORAGE_JOBS);
  if (!stored || typeof stored !== "object" || Array.isArray(stored)) return {};
  return stored;
}

function snapshotFromInfo(job, info) {
  return {
    name: job.name,
    number: info.number || 0,
    building: info.building,
    result: info.result || "",
    timestamp: info.timestamp || 0,
    duration: info.duration || 0,
    url: info.url || job.url,
    branch: info.branch || ""
  };
}

function pushPreviousSnapshot(snapshots, job, state) {
  if (!state || !state.initialized) return;
  const lastResult = String(state.lastResult || "");
  const wasBuilding = lastResult === "BUILDING";
  snapshots.push({
    name: job.name,
    number: Number(state.lastNumber) || 0,
    building: wasBuilding,
    result: wasBuilding ? "" : lastResult,
    timestamp: Number(state.lastTimestamp) || 0,
    duration: Number(state.lastDuration) || 0,
    url: String(state.lastUrl || job.url),
    branch: String(state.lastBranch || "")
  });
}

// Job 完整路径的父文件夹路径；顶层 Job 为空串。
function folderPath(name) {
  const text = String(name || "");
  const index = text.lastIndexOf("/");
  return index > 0 ? text.slice(0, index) : "";
}

// 一条构建明细：字段与宿主卡片模型一一对应。
function buildDetail(job, info) {
  return {
    job: job.name,
    name: shortName(job.name),
    folder: folderPath(job.name),
    number: info.number || 0,
    building: info.building === true,
    result: info.result || "",
    branch: info.branch || "",
    project: info.project || "",
    timestamp: info.timestamp || 0,
    duration: info.duration || 0,
    url: info.url || job.url
  };
}

// 从未构建的 Job 也输出一条，排在明细末尾。
function unbuiltDetail(job) {
  return {
    job: job.name,
    name: shortName(job.name),
    folder: folderPath(job.name),
    number: 0,
    building: false,
    result: "",
    branch: "",
    project: "",
    timestamp: 0,
    duration: 0,
    url: job.url
  };
}

// 按开始时间倒序，未构建最后，同时间按 Job 路径升序；截断至上限。
function orderBuildDetails(details) {
  const sorted = details.slice();
  sorted.sort(function compare(left, right) {
    const leftTime = left.timestamp || 0;
    const rightTime = right.timestamp || 0;
    if (leftTime === 0 || rightTime === 0) {
      if (leftTime !== rightTime) return leftTime === 0 ? 1 : -1;
    } else if (leftTime !== rightTime) {
      return rightTime - leftTime;
    }
    return left.job < right.job ? -1 : left.job > right.job ? 1 : 0;
  });
  return sorted.slice(0, MAX_CARD_BUILDS);
}

function buildCard(total, snapshots, details, server) {
  const sorted = snapshots.slice();
  sorted.sort(function compare(left, right) {
    const delta = (right.timestamp || 0) - (left.timestamp || 0);
    if (delta !== 0) return delta;
    return left.name < right.name ? -1 : left.name > right.name ? 1 : 0;
  });

  let building = 0;
  let failures = 0;
  for (let index = 0; index < sorted.length; index += 1) {
    if (sorted[index].building) {
      building += 1;
    } else if (sorted[index].result && sorted[index].result !== "SUCCESS") {
      failures += 1;
    }
  }

  let latest = "-";
  let latestTone = "neutral";
  if (sorted.length > 0 && sorted[0].number > 0) {
    const recent = sorted[0];
    if (recent.building) {
      latest = shortName(recent.name) + " #" + recent.number + " 构建中";
      latestTone = "ok";
    } else if (recent.result === "SUCCESS") {
      latest = shortName(recent.name) + " #" + recent.number + " 成功";
      latestTone = "ok";
    } else {
      latest =
        shortName(recent.name) + " #" + recent.number + " " + (recent.result || "失败");
      latestTone = "warn";
    }
  }

  return {
    title: "Jenkins",
    status: failures > 0 ? "warn" : total > 0 ? "ok" : "neutral",
    items: [
      { label: "Job", value: String(total), tone: "neutral" },
      { label: "构建中", value: String(building), tone: building > 0 ? "ok" : "neutral" },
      { label: "失败", value: String(failures), tone: failures > 0 ? "warn" : "neutral" },
      { label: "最近结果", value: latest, tone: latestTone }
    ],
    builds: orderBuildDetails(details || []),
    link: server || null
  };
}

// 本机快捷触发且仍在途的生产构建记录：按生产 Job 短名、项目与构建号匹配。
// 后端生产以 main 分支参数识别；前端生产走共享 Job，没有分支参数，按 Job 短名识别。
function localProdTriggerKey(pending, job, info) {
  const name = String(job.name || "");
  const jobShort = name.slice(name.lastIndexOf("/") + 1);
  const keys = Object.keys(pending);
  let fallback = "";
  for (let index = 0; index < keys.length; index += 1) {
    const key = keys[index];
    const record = pending[key];
    if (!record || typeof record !== "object") continue;
    // 1. 新记录直接带 branch；2. 旧记录缺字段时从键尾取分支。
    const parts = String(key).split(":");
    const branch = String(record.branch || parts[parts.length - 1] || "");
    if (branch !== "main") continue;
    const kind = record.kind === "frontend" ? "frontend" : "backend";
    const frontendProd = kind === "frontend" && jobShort === "client-prod";
    const backendProd =
      kind === "backend" &&
      jobShort === "server-builder-image" &&
      String(info.branch || "") === "main";
    if (!frontendProd && !backendProd) continue;
    const project = String(record.project || "");
    if (!project || project !== String(info.project || "")) continue;
    const number = Number(record.number) || 0;
    if (number > 0) {
      if (number === Number(info.number)) return key;
    } else if (!fallback) {
      fallback = key;
    }
  }
  return fallback;
}

// ---------------------------------------------------------------------------
// 生命周期
// ---------------------------------------------------------------------------

function pollOnce(ctx, settings) {
  const server = settings.server;
  const auth = settings.auth;

  if (ctx.storage.get(STORAGE_SERVER) !== server) {
    ctx.storage.remove(STORAGE_JOBS);
    ctx.storage.remove(STORAGE_DISCOVERY);
  }

  let jobs = loadCachedJobs(ctx, server);
  let discoveredNow = false;
  if (!jobs) {
    jobs = discoverJobs(ctx, auth, server);
    discoveredNow = true;
  }

  const filtered = [];
  for (let index = 0; index < jobs.length; index += 1) {
    if (matchesFilter(jobs[index].name, settings.filter)) filtered.push(jobs[index]);
  }
  filtered.sort(function compare(left, right) {
    return left.name < right.name ? -1 : left.name > right.name ? 1 : 0;
  });

  const previousStates = readJobStates(ctx);
  const nextStates = {};
  const discoveredKeys = new Set();
  for (let index = 0; index < jobs.length; index += 1) {
    discoveredKeys.add(jobKey(jobs[index].name));
  }
  const previousKeys = Object.keys(previousStates);
  for (let index = 0; index < previousKeys.length; index += 1) {
    if (discoveredKeys.has(previousKeys[index])) {
      nextStates[previousKeys[index]] = previousStates[previousKeys[index]];
    }
  }

  const entries = fetchBuilds(ctx, auth, filtered);
  const snapshots = [];
  const buildDetails = [];
  const pendingNotifications = [];
  const errors = [];
  const pending = readPending(ctx);
  let pendingChanged = false;

  for (let index = 0; index < entries.length; index += 1) {
    const job = entries[index].job;
    const response = entries[index].response;
    const key = jobKey(job.name);
    if (!response || typeof response !== "object") {
      errors.push(job.name + "：HTTP 响应无效");
      pushPreviousSnapshot(snapshots, job, nextStates[key]);
      continue;
    }
    if (!response.ok) {
      if (Number(response.status) === 404) {
        // 从未构建：建立空基线，之后首次构建可以正常提醒开始。
        if (!nextStates[key] || !nextStates[key].initialized) {
          nextStates[key] = blankState();
        }
        buildDetails.push(unbuiltDetail(job));
        pushPreviousSnapshot(snapshots, job, nextStates[key]);
        continue;
      }
      errors.push(describeHttpFailure(job.name, response));
      pushPreviousSnapshot(snapshots, job, nextStates[key]);
      continue;
    }
    let info;
    try {
      info = parseBuild(response.json);
    } catch (error) {
      errors.push(job.name + "：" + (error && error.message ? error.message : String(error)));
      pushPreviousSnapshot(snapshots, job, nextStates[key]);
      continue;
    }
    const outcome = advanceJobState(job, info, nextStates[key]);
    nextStates[key] = outcome.state;
    if (outcome.notification) {
      const notification = outcome.notification;
      const endKey = job.name + "#" + info.number + ":end";
      if (notification.dedupKey === endKey) {
        const triggerKey = localProdTriggerKey(pending, job, info);
        if (triggerKey) {
          // 1. 构建已结束，清掉本机触发记录避免后续误匹配；2. 成功才升级为紧急。
          delete pending[triggerKey];
          pendingChanged = true;
          if (info.result === "SUCCESS") notification.severity = "critical";
        }
      }
      pendingNotifications.push(notification);
    }
    snapshots.push(snapshotFromInfo(job, info));
    buildDetails.push(buildDetail(job, info));
  }

  // 全部 Job 都失败时把错误交给管理器退避（单个 Job 失败只记日志，不拖垮整体）。
  if (filtered.length > 0 && errors.length === filtered.length) {
    throw new Error(errors[0]);
  }
  if (errors.length > 0) {
    ctx.log("warn", "部分 Job 轮询失败：" + errors.slice(0, 3).join("；"));
  }

  ctx.storage.set(STORAGE_JOBS, nextStates);
  if (pendingChanged) writePending(ctx, pending);
  if (discoveredNow) {
    ctx.storage.set(STORAGE_DISCOVERY, {
      at: Date.now(),
      server: server,
      jobs: jobs
    });
  }
  ctx.storage.set(STORAGE_SERVER, server);

  if (ctx.storage.get(STORAGE_FAILING) === true) {
    ctx.storage.set(STORAGE_FAILING, false);
    ctx.notify({
      severity: "info",
      title: "Jenkins 连接已恢复",
      body: "Jenkins 轮询已恢复正常",
      dedupKey: "jenkins-connection-recovered"
    });
  }
  for (let index = 0; index < pendingNotifications.length; index += 1) {
    ctx.notify(pendingNotifications[index]);
  }
  ctx.setCard(buildCard(filtered.length, snapshots, buildDetails, server));
}

function reportFailure(ctx, error) {
  const message = error && error.message ? error.message : String(error);
  if (ctx.storage.get(STORAGE_FAILING) === true) return;
  ctx.storage.set(STORAGE_FAILING, true);
  ctx.notify({
    severity: "warn",
    title: "Jenkins 连接失败",
    body: message,
    dedupKey: "jenkins-connection-error"
  });
}

// ---------------------------------------------------------------------------
// 快捷触发与中止（仅 config.allowTrigger=true，由宿主二次确认后触发）
// ---------------------------------------------------------------------------

function parseActionRequest(actionId) {
  let payload;
  try {
    payload = JSON.parse(String(actionId == null ? "" : actionId));
  } catch (error) {
    throw new Error("无效的构建操作请求");
  }
  if (!payload || typeof payload !== "object" || Array.isArray(payload)) {
    throw new Error("无效的构建操作请求");
  }
  const op = String(payload.op || "");
  const kind = payload.kind === "frontend" ? "frontend" : "backend";
  const project = String(payload.project || "").trim();
  const branch = String(payload.branch || "");
  if (!project) throw new Error("缺少项目名");
  if (branch !== "test" && branch !== "main") throw new Error("分支只能是 test 或 main");
  return { op: op, kind: kind, project: project, branch: branch };
}

// 在途记录的存储键：类型前缀避免前后端同名项目互相覆盖。
function pendingKey(kind, project, branch) {
  return kind + ":" + project + ":" + branch;
}

// 快捷动作对应的 Job 路径：后端与前端生产固定，前端测试为同名独立 Job。
function jobPathFor(kind, project, branch) {
  if (kind === "frontend") {
    return branch === "main" ? FRONTEND_PROD_JOB_PATH : "job/" + project;
  }
  return BUILDER_JOB_PATH;
}

function readPending(ctx) {
  const raw = ctx.storage.get(STORAGE_PENDING);
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return {};
  return raw;
}

function writePending(ctx, pending) {
  ctx.storage.set(STORAGE_PENDING, pending);
}

function actionFailure(ctx, message) {
  ctx.actionResult({ ok: false, message: message });
}

function triggerBuild(ctx, config, request) {
  const settings = readSettings(config);
  const jobPath = jobPathFor(request.kind, request.project, request.branch);
  const crumb = fetchCrumb(ctx, settings.auth, settings.server);
  const headers = { Authorization: settings.auth, Accept: "application/json" };
  if (crumb.name) headers[crumb.name] = crumb.value;
  if (crumb.cookie) headers.Cookie = crumb.cookie;
  const response = ctx.http.request({
    method: "POST",
    url:
      trimTrailingSlashes(settings.server) +
      "/" +
      jobPath +
      "/buildWithParameters",
    headers: headers,
    form: triggerForm(request)
  });
  ctx.log(
    "info",
    "触发构建响应 HTTP " + (Number(response && response.status) || 0)
  );
  if (!response || !response.ok) {
    throw new Error(describeHttpFailure("触发构建", response));
  }
  // 触发到真正开始有队列窗口，先按 nextBuildNumber 占位；取不到时保持 0。
  let number = 0;
  try {
    number = readNextBuildNumber(ctx, settings.auth, settings.server, jobPath);
  } catch (error) {
    ctx.log(
      "warn",
      "读取下一构建号失败：" + (error && error.message ? error.message : String(error))
    );
  }
  const key = pendingKey(request.kind, request.project, request.branch);
  const pending = readPending(ctx);
  pending[key] = {
    at: Date.now(),
    number: number,
    queue: queueItemId(response),
    project: request.project,
    kind: request.kind,
    branch: request.branch
  };
  writePending(ctx, pending);
  ctx.notify({
    severity: "info",
    title: "Jenkins 构建已触发",
    body: request.project + "（" + request.branch + "）已提交构建",
    dedupKey: "jenkins-trigger-" + key
  });
  ctx.actionResult({
    ok: true,
    message: "已触发 " + request.project + "（" + request.branch + "）构建"
  });
}

function stopBuild(ctx, config, request) {
  const settings = readSettings(config);
  const key = pendingKey(request.kind, request.project, request.branch);
  const pending = readPending(ctx);
  const record = pending[key];
  if (!record || typeof record !== "object") {
    actionFailure(ctx, "构建尚未开始，无法中止");
    return;
  }
  const jobPath = jobPathFor(request.kind, request.project, request.branch);
  const queueId = Number(record.queue) || 0;
  const number = Number(record.number) || 0;
  // 1. 记录里有队列项且仍在排队：直接取消。
  if (queueId > 0 && cancelQueuedItem(ctx, settings.auth, settings.server, queueId)) {
    return stopDone(ctx, pending, key, "已取消 " + request.project + "（" + request.branch + "）排队构建");
  }
  // 2. 记录里有构建号：按号中止。
  if (
    number > 0 &&
    stopBuildByNumber(ctx, settings.auth, settings.server, jobPath, number)
  ) {
    return stopDone(ctx, pending, key, "已中止 " + request.project + "（" + request.branch + "）#" + number);
  }
  // 3. 队列窗口或号数缺失：按 Job 与参数回查，取消排队项或中止匹配构建。
  const located = locatePendingBuild(ctx, settings, request, jobPath);
  if (
    located.queue > 0 &&
    cancelQueuedItem(ctx, settings.auth, settings.server, located.queue)
  ) {
    return stopDone(ctx, pending, key, "已取消 " + request.project + "（" + request.branch + "）排队构建");
  }
  if (
    located.number > 0 &&
    stopBuildByNumber(ctx, settings.auth, settings.server, jobPath, located.number)
  ) {
    return stopDone(ctx, pending, key, "已中止 " + request.project + "（" + request.branch + "）#" + located.number);
  }
  if (request.kind === "frontend" && request.branch === "main") {
    actionFailure(ctx, "无法确定对应构建，可能已完成或参数不可读");
    return;
  }
  actionFailure(ctx, "构建尚未开始，无法中止");
}

// 中止成功：清理在途记录并回传结果。
function stopDone(ctx, pending, key, message) {
  delete pending[key];
  writePending(ctx, pending);
  ctx.actionResult({ ok: true, message: message });
}

export function onAction(ctx, actionId, config) {
  let request;
  try {
    request = parseActionRequest(actionId);
  } catch (error) {
    actionFailure(ctx, String((error && error.message) || error));
    return;
  }
  if (request.op !== "trigger" && request.op !== "stop") {
    actionFailure(ctx, "不支持的操作：" + request.op);
    return;
  }
  if (request.op === "trigger" && config.allowTrigger !== true) {
    actionFailure(ctx, "未开启快捷触发，请在插件配置中启用");
    return;
  }
  try {
    if (request.op === "trigger") {
      triggerBuild(ctx, config, request);
    } else {
      stopBuild(ctx, config, request);
    }
  } catch (error) {
    actionFailure(ctx, String((error && error.message) || error));
  }
}

export function onPoll(ctx, config) {
  // 未配置属于设置问题，不按连接失败提醒；错误直接交给管理器写入设置页摘要。
  const settings = readSettings(config);
  try {
    pollOnce(ctx, settings);
  } catch (error) {
    reportFailure(ctx, error);
    throw error;
  }
}
