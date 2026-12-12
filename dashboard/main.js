import { createPicker } from "./picker.js";
import { createNotice } from "./notice.js";
import { rankBars, segmentedBar, stackedColumns, timeSeries } from "./chart.js";

const $ = id => document.getElementById(id);
const number = new Intl.NumberFormat("pt-BR");
const dates = new Intl.DateTimeFormat("pt-BR", { dateStyle: "medium", timeZone: "UTC" });
const clock = new Intl.DateTimeFormat("pt-BR", { timeStyle: "medium" });
const months = new Intl.DateTimeFormat("pt-BR", { month: "short", timeZone: "UTC" });
const session = new Map();
const shapes = ["orb", "cat", "robot"];
const colors = ["mint", "blue", "peach", "lilac"];
let current = { usage: [], profiles: [], accounts: [], identities: {}, mascots: [], telemetry: null };
let last = "";
let catalog = [];
let action;
let profile;
let busy = false;
let pendingValidation;
const validationErrors = new Map();
let selectedDay;
let lastHeatmap = "";
let logRevision = "";
let logsPaused = false;
let logsLoading = false;
const legacy = "__legacy__";
const scopePicker = createPicker($("scope"), () => { renderUsage(); renderPool(); });
const metricPicker = createPicker($("metric"), heatmap);
metricPicker.setOptions([{ value: "calls", label: "Gerações" }, { value: "tokens", label: "Tokens" }]);
const telemetryModelPicker = createPicker($("telemetry-model"), () => renderTelemetry());
const toolsModelPicker = createPicker($("tools-model"), () => renderTools());
const resFilterPicker = createPicker($("res-filter"), () => {
  const dot = $("res-filter-dot");
  if (dot) dot.dataset.tone = resFilterPicker.value || "all";
  renderResources();
});
const resSortPicker = createPicker($("res-sort"), () => renderResources());
resSortPicker.setOptions([
  { value: "pss", label: "Maior RAM (PSS)" },
  { value: "rss", label: "Maior RSS" },
  { value: "cpu", label: "Maior CPU %" },
  { value: "threads", label: "Mais threads" },
  { value: "pid", label: "PID crescente" },
]);
let scopeOptionsRevision = "";
let resFilterRevision = "";
let resourcesPaused = false;
let resourcesLoading = false;
let resChartMode = "ram";
let resSideMode = "parts";
let resLeftMode = "components";
let activeTab = "visao";
let selectedToolItem = null;
let selectedModelBar = "";
let orchRankMode = "score";
let orchEditingParams = false;
let orchSaving = false;
let orchBenchmarking = false;
let orchLoadedConfigRev = "";
let waiterEditing = false;
let waiterLoadedConfigRev = "";
let waiterDraft = {
  autoEscalateOnError: true,
  extremeContextChars: 48_000,
  routing: { planning: [], coding: [], extreme: [] },
};
let backendEventSource = null;
let backendSseConnected = false;
let backendReconnectTimer;
let fallbackFastTimer;
let fallbackSlowTimer;
let auxTabPollTimer;
let visionRankMode = "duration";
let visionEditingParams = false;
let visionSaving = false;
let visionBenchmarking = false;
let visionLoadedConfigRev = "";
let visionEventSource = null;
let visionStreamState = "connecting";
const benchModelPicker = createPicker($("bench-model"), () => { if (!benchLoading) void refreshBenchmarks(); });
const benchTransportPicker = createPicker($("bench-transport"), () => { if (!benchLoading) void refreshBenchmarks(); });
const benchModePicker = createPicker($("bench-mode"), () => { if (!benchLoading) void refreshBenchmarks(); });
const benchRoundsPicker = createPicker($("bench-rounds"), () => {});
benchRoundsPicker.setOptions([
  { value: "1", label: "1 rodada" },
  { value: "2", label: "2 rodadas" },
  { value: "3", label: "3 rodadas" },
  { value: "5", label: "5 rodadas" },
]);
benchTransportPicker.setOptions([
  { value: "", label: "Todos os transportes" },
  { value: "playground", label: "Playground (browser)" },
  { value: "nvidia-api", label: "API NVIDIA" },
]);
benchModePicker.setOptions([
  { value: "", label: "Todos os modos" },
  { value: "recycled", label: "Reciclada (Reset)" },
  { value: "warm", label: "Quente (Warm)" },
  { value: "cold", label: "Fria (Cold)" },
  { value: "api", label: "API HTTP" },
]);
let benchRunning = false;
let benchLoading = false;
let benchFiltersRevision = "";
let knownGeneration = null;
let knownDashboardVersion = null;
let knownRestartError = null;
let restartWatchTimer;

function statusBadge(label, tone, live = false) {
  const badge = node("span", undefined, "status-badge");
  badge.dataset.tone = tone;
  const dot = node("span", undefined, "status-dot" + (live ? " is-live" : ""));
  dot.setAttribute("aria-hidden", "true");
  badge.append(dot, node("span", label));
  return badge;
}

function filteredUsage() {
  const scope = scopePicker.value;
  return scope ? current.usage.filter(entry => (entry.account ?? legacy) === scope) : current.usage;
}

function node(tag, text, className) {
  const element = document.createElement(tag);
  if (text !== undefined) element.textContent = text;
  if (className) element.className = className;
  return element;
}

function mascot(value) {
  if (!value) return node("span", undefined, "mascot placeholder");
  return node("span", undefined, "mascot " + shapes.find(shape => shape === value.shape)
    + " " + colors.find(color => color === value.color));
}

function button(label, handler) {
  const element = node("button", label, "button secondary");
  element.type = "button";
  element.addEventListener("click", handler);
  return element;
}

const notice = createNotice(message => {
  const element = $("notice");
  element.hidden = !message;
  if (element.textContent !== message) element.textContent = message;
});
const inform = notice.show;

function heatmap() {
  const metric = metricPicker.value;
  const todayKey = new Date().toISOString().slice(0, 10);
  const entries = filteredUsage();
  const revision = JSON.stringify([metric, todayKey, entries]);
  if (lastHeatmap === revision) return;
  lastHeatmap = revision;
  const usage = new Map();
  for (const entry of entries) usage.set(entry.day, (usage.get(entry.day) || 0) + entry[metric]);
  const today = new Date();
  today.setUTCHours(0, 0, 0, 0);
  const date = new Date(today);
  date.setUTCDate(date.getUTCDate() - ((date.getUTCDay() + 6) % 7) - 52 * 7);
  const peak = Math.max(1, ...usage.values());
  const monthLabels = [];
  const cells = [];
  const unit = metric === "tokens" ? "tokens" : "gerações";
  let month = -1;
  for (let i = 0; i < 53 * 7; i++, date.setUTCDate(date.getUTCDate() + 1)) {
    if (i % 7 === 0) {
      const next = date.getUTCMonth();
      monthLabels.push(node("span", next === month ? "" : months.format(date)));
      month = next;
    }
    const key = date.toISOString().slice(0, 10);
    const value = usage.get(key) ?? 0;
    const label = dates.format(date) + " · " + number.format(value) + " " + unit;
    const cell = node("button", undefined, "day");
    cell.type = "button";
    cell.setAttribute("aria-label", label);
    cell.dataset.level = value ? Math.max(1, Math.ceil(Math.sqrt(value / peak) * 4)) : 0;
    const selected = key === (selectedDay || today.toISOString().slice(0, 10));
    cell.setAttribute("aria-pressed", String(selected));
    cell.tabIndex = selected ? 0 : -1;
    if (date > today) cell.dataset.future = "";
    const choose = () => {
      const old = $("heatmap").querySelector('[aria-pressed="true"]');
      old?.setAttribute("aria-pressed", "false");
      if (old) old.tabIndex = -1;
      selectedDay = key;
      cell.setAttribute("aria-pressed", "true");
      cell.tabIndex = 0;
      $("day-detail").textContent = label;
    };
    if (selected && selectedDay) $("day-detail").textContent = label;
    cell.addEventListener("click", choose);
    cell.addEventListener("pointerenter", () => { $("day-detail").textContent = label; });
    cell.addEventListener("keydown", event => {
      const offset = { ArrowLeft: -7, ArrowRight: 7, ArrowUp: -1, ArrowDown: 1 }[event.key];
      if (!offset) return;
      event.preventDefault();
      const target = cells[i + offset];
      if (target && !Object.hasOwn(target.dataset, "future")) {
        target.click();
        target.focus();
      }
    });
    cells.push(cell);
  }
  $("months").replaceChildren(...monthLabels);
  $("heatmap").replaceChildren(...cells);
}

function renderProfiles() {
  const focused = $("profiles").contains(document.activeElement)
    ? document.activeElement.getAttribute("aria-label") : undefined;
  const rows = current.profiles.map(id => {
    const account = current.accounts.find(item => item.id === id);
    const pet = current.mascots.find(item => item.id === id);
    const active = Boolean(account?.in_flight);
    const row = node("article", undefined, "profile" + (active ? " is-active" : ""));
    const identity = node("div", undefined, "profile-main");
    const details = node("div");
    const validity = session.get(id);
    const badges = node("div", undefined, "profile-badges");
    if (!account) {
      badges.append(statusBadge("Fora do rodízio", "muted"));
    } else if (account.in_flight) {
      badges.append(statusBadge(number.format(account.in_flight) + " em andamento", "busy", true));
    } else if (account.enabled === false) {
      badges.append(statusBadge("Origem desativada", "muted"));
    } else if (account.available) {
      badges.append(statusBadge("Disponível", "ready"));
    } else {
      badges.append(statusBadge("Aguardando", "waiting"));
    }
    const engine = current.browserEngine === "chromium" ? "Chromium" : "Contexto";
    const browserMeta = {
      open: [engine + " aberto", "ready", false],
      opening: ["Abrindo " + engine, "waiting", true],
      closed: [engine + " fechado", "muted", false],
    }[account?.browser];
    if (browserMeta) badges.append(statusBadge(browserMeta[0], browserMeta[1], browserMeta[2]));
    if (validity === true) badges.append(statusBadge("Sessão válida", "ready"));
    else if (validity === false) badges.append(statusBadge("Login necessário", "error"));
    if (account?.current_model) {
      badges.append(statusBadge(account.current_model, "api", true));
    } else if (account?.latest_model) {
      badges.append(statusBadge("Último: " + account.latest_model, "muted"));
    }
    if (pet?.name) badges.append(node("span", "· " + pet.name, "profile-pet"));

    details.append(node("strong", id, "profile-name"), badges);
    const accountIdentity = current.identities?.[id];
    if (accountIdentity?.email) {
      const email = node("span", accountIdentity.email, "profile-email");
      if (accountIdentity.org) email.title = "Organização " + accountIdentity.org;
      details.append(email);
    }
    identity.append(mascot(pet), details);
    const controls = node("div", undefined, "controls");
    if (account?.active_chat_id) {
      const chatBtn = button("Ver chat ao vivo", () => openLiveChat(account.active_chat_id));
      chatBtn.classList.add("is-live-chat");
      chatBtn.setAttribute("aria-label", "Ver chat ao vivo " + id);
      controls.append(chatBtn);
    } else if (account?.latest_chat_id) {
      const chatBtn = button("Último chat", () => openLiveChat(account.latest_chat_id));
      chatBtn.setAttribute("aria-label", "Último chat " + id);
      controls.append(chatBtn);
    }
    const validating = pendingValidation === id;
    const actions = [
      ...(account?.in_flight ? [["Parar", () => stopProfile(id), "danger"]] : []),
      [validating ? "Validando…" : "Validar", () => check(id)], ["Entrar", () => openDialog("add", id)],
      ["Renomear", () => openDialog("rename", id)], ["Mascote", () => openDialog("mascot", id)],
      ["Remover", () => openDialog("remove", id)],
    ];
    for (const [label, handler, cls] of actions) {
      const control = button(label, handler);
      const pending = validating && label === "Validando…";
      control.setAttribute("aria-label", (pending ? "Validar" : label) + " " + id);
      if (cls) control.classList.add(cls);
      if (pending) {
        control.classList.add("loading");
        control.setAttribute("aria-disabled", "true");
      }
      controls.append(control);
    }
    if (validating) {
      const progress = node("span", "Consultando a sessão no Playground…", "profile-progress");
      progress.setAttribute("role", "status");
      details.append(progress);
    } else if (validationErrors.has(id)) {
      details.append(node("span", validationErrors.get(id), "profile-progress form-error"));
    }
    row.append(identity, controls);
    return row;
  });
  for (const account of current.accounts.filter(item => item.transport === "nvidia-api")) {
    const active = Boolean(account.in_flight);
    const row = node("article", undefined, "profile" + (active ? " is-active" : ""));
    const identity = node("div", undefined, "profile-main");
    const icon = node("span", "API", "scope-icon");
    icon.setAttribute("aria-hidden", "true");
    const details = node("div");
    const badges = node("div", undefined, "profile-badges");
    badges.append(statusBadge("API NVIDIA", "api"));
    if (account.in_flight) {
      badges.append(statusBadge(number.format(account.in_flight) + " em andamento", "busy", true));
    } else if (account.available) {
      badges.append(statusBadge("Disponível", "ready"));
    } else {
      badges.append(statusBadge("Aguardando", "waiting"));
    }
    if (account.current_model) {
      badges.append(statusBadge(account.current_model, "api", true));
    } else if (account.latest_model) {
      badges.append(statusBadge("Último: " + account.latest_model, "muted"));
    }
    details.append(node("strong", account.id, "profile-name"), badges);
    identity.append(icon, details);
    const controls = node("div", undefined, "controls");
    if (account.in_flight) {
      const stopBtn = button("Parar", () => stopProfile(account.id));
      stopBtn.classList.add("danger");
      stopBtn.setAttribute("aria-label", "Parar " + account.id);
      controls.append(stopBtn);
    }
    if (account.active_chat_id) {
      const chatBtn = button("Ver chat ao vivo", () => openLiveChat(account.active_chat_id));
      chatBtn.classList.add("is-live-chat");
      chatBtn.setAttribute("aria-label", "Ver chat ao vivo " + account.id);
      controls.append(chatBtn);
    } else if (account.latest_chat_id) {
      const chatBtn = button("Último chat", () => openLiveChat(account.latest_chat_id));
      chatBtn.setAttribute("aria-label", "Último chat " + account.id);
      controls.append(chatBtn);
    }
    row.append(identity, ...(controls.childElementCount ? [controls] : []));
    rows.push(row);
  }
  if (!rows.length) rows.push(node("p", "Adicione um perfil para começar a usar o proxy.", "empty"));
  $("profiles").replaceChildren(...rows);
  if (focused) [...$("profiles").querySelectorAll("button")].find(button =>
    button.getAttribute("aria-label") === focused)?.focus({ preventScroll: true });
}

function renderModels() {
  const telemetry = new Map((current.telemetry?.models ?? []).map(row => [row.model, row]));
  const chartRows = [...telemetry.values()].sort((a, b) => b.total_tokens - a.total_tokens).map(item => ({
    key: item.model,
    label: item.model,
    value: item.total_tokens,
    display: number.format(item.total_tokens) + " tokens",
    hint: number.format(item.input_tokens) + " consumidos · " + number.format(item.output_tokens) + " gerados",
    tone: "model",
  }));
  rankBars($("model-chart"), chartRows, {
    empty: "Nenhuma telemetria de modelo registrada.",
    activeKey: selectedModelBar,
    onSelect: row => {
      selectedModelBar = selectedModelBar === row.key ? "" : row.key;
      renderModels();
    },
  });
  if (!catalog.length) return;
  const usage = filteredUsage();
  const rows = catalog.map(model => {
    const row = node("div", undefined, "model" + (selectedModelBar === model.id ? " is-highlighted" : ""));
    const label = node("div");
    if (model.orchestrator) {
      const members = Array.isArray(model.models) ? model.models.length : 0;
      const head = node("div", undefined, "model-title-row");
      head.append(node("strong", model.id), statusBadge("Orquestrador · " + members + " modelos", "api"));
      label.append(head, node("small", "Escolhe automaticamente o modelo mais rápido e confiável com failover transparente."));
      const right = node("div", undefined, "model-right");
      right.append(
        node("span", model.context_length ? number.format(model.context_length) + " tokens" : "Contexto indisponível"),
        button("Configurar", () => selectTab("orquestrador", true)),
      );
      row.append(label, right);
      return row;
    }
    const calls = usage.filter(item => item.model === model.id).reduce((total, item) => total + item.calls, 0);
    const tel = telemetry.get(model.id);
    const visionTarget = (current.vision?.target_models ?? []).find(item => item.model === model.id);
    const inputModalities = visionTarget?.input_modalities?.length
      ? visionTarget.input_modalities
      : Array.isArray(model.input_modalities) ? model.input_modalities : [];
    const effectiveMode = visionTarget?.effective_mode ?? model.vision_effective ?? (model.supports_vision ? "native" : "bridge");
    const policyMode = visionTarget?.policy ?? model.vision_policy ?? "auto";
    const head = node("div", undefined, "model-title-row");
    head.append(node("strong", model.id));
    if (effectiveMode === "native") {
      head.append(statusBadge(policyMode === "native" ? "Visão nativa (manual)" : "Visão nativa", "ready"));
    } else {
      head.append(statusBadge(policyMode === "bridge" ? "Ponte de visão (manual)" : "Ponte de visão", "api"));
    }
    const detailsParts = [
      number.format(calls) + " gerações concluídas",
      ...(tel ? [number.format(tel.input_tokens) + " consumidos · " + number.format(tel.output_tokens) + " gerados"] : []),
      ...(inputModalities.length ? ["Entrada: " + inputModalities.join(", ")] : []),
      ...(model.parameters ? [String(model.parameters)] : []),
    ];
    label.append(head, node("small", detailsParts.join(" · ")));
    const right = node("div", undefined, "model-right");
    right.append(
      node("span", model.context_length ? number.format(model.context_length) + " tokens" : "Contexto indisponível"),
      button("Visão", () => selectTab("vision", true)),
    );
    row.append(label, right);
    return row;
  });
  $("models").replaceChildren(...rows);
}

function updateScope() {
  const ids = new Set([...current.accounts.map(account => account.id), ...current.profiles,
    ...current.usage.map(entry => entry.account ?? legacy)]);
  ids.delete(legacy);
  const options = [["", "Todas as conexões"], ...[...ids].sort().map(id => [id, id])];
  if (current.usage.some(entry => entry.account === null)) options.push([legacy, "Histórico sem conexão"]);
  const revision = JSON.stringify([options, current.mascots]);
  if (revision === scopeOptionsRevision) return;
  scopeOptionsRevision = revision;
  scopePicker.setOptions(options.map(([value, label]) => ({ value, label, preview: () => scopePreview(value) })));
}

function scopePreview(scope) {
  const api = /^NVIDIA_API_KEY(?:_[1-9]\d*)?$/.test(scope);
  const pet = current.mascots.find(item => item.id === scope);
  return api ? node("span", "API", "scope-icon")
    : scope && scope !== legacy ? mascot(pet)
      : node("span", undefined, scope ? "scope-icon scope-history" : "scope-icon scope-grid");
}

function renderPool() {
  const accounts = current.accounts;
  $("in-flight").textContent = number.format(accounts.reduce((total, account) => total + account.in_flight, 0));
  $("available").textContent = number.format(accounts.filter(account => account.available).length);
  $("queued").textContent = number.format(current.queued);
  const pool = $("pool-list");
  const focused = pool.contains(document.activeElement) ? document.activeElement : null;
  const rows = accounts.slice(0, 5).map(account => {
    const item = node("div", undefined, "pool-item");
    const row = button("", () => {
      scopePicker.select(scopePicker.value === account.id ? "" : account.id);
      renderUsage();
      renderPool();
    });
    row.className = "pool-row";
    row.dataset.account = account.id;
    const generating = account.in_flight && account.active_chat_has_output;
    const status = account.in_flight ? generating ? "generating" : "pending" : account.available ? "ready" : "waiting";
    row.dataset.status = status;
    row.setAttribute("aria-pressed", String(scopePicker.value === account.id));
    const preview = scopePreview(account.id);
    preview.setAttribute("aria-hidden", "true");
    const details = node("span", undefined, "pool-identity");
    const baseTransport = account.transport === "nvidia-api" ? "API NVIDIA" : "Playground";
    details.append(
      node("strong", account.id),
      node("small", account.current_model ? baseTransport + " · " + account.current_model : baseTransport),
    );
    const condition = account.in_flight
      ? generating ? "Gerando" : "Aguardando tokens"
      : account.enabled === false ? "Desativada" : account.available ? "Livre" : "Em espera";
    const state = node("span", undefined, "pool-state");
    if (account.in_flight > 1) state.title = number.format(account.in_flight) + " requisições ativas";
    const dot = node("span", undefined, "status-dot" + (status === "pending" ? " is-live" : ""));
    dot.setAttribute("aria-hidden", "true");
    state.append(dot, node("span", condition));
    row.append(preview, details, state);
    item.append(row);
    const targetChatId = account.active_chat_id || account.latest_chat_id;
    if (targetChatId) {
      const chatBtn = node("button", account.active_chat_id ? "Ver chat" : "Último", "pool-chat-btn" + (account.active_chat_id ? " is-live" : ""));
      chatBtn.type = "button";
      chatBtn.dataset.account = account.id;
      chatBtn.setAttribute("aria-label", (account.active_chat_id ? "Ver chat ao vivo de " : "Ver último chat de ") + account.id);
      chatBtn.addEventListener("click", () => openLiveChat(targetChatId));
      item.append(chatBtn);
    }
    return item;
  });
  if (accounts.length > rows.length) rows.push(node("p", "+" + (accounts.length - rows.length) + " conexões em Perfis", "pool-empty"));
  if (!rows.length) rows.push(node("p", "Adicione um perfil para começar a enviar requisições.", "pool-empty"));
  pool.replaceChildren(...rows);
  if (focused) {
    const selector = focused.matches(".pool-chat-btn") ? ".pool-chat-btn" : ".pool-row";
    [...pool.querySelectorAll(selector)].find(button => button.dataset.account === focused.dataset.account)?.focus({ preventScroll: true });
  }
}

function renderUsage() {
  const scope = scopePicker.value;
  const usage = filteredUsage();
  const api = /^NVIDIA_API_KEY(?:_[1-9]\d*)?$/.test(scope);
  $("scope-preview").replaceChildren(scopePreview(scope));
  $("scope-hint").textContent = scope === legacy ? "Registros anteriores ao filtro por conexão"
    : scope ? api ? "API oficial da NVIDIA" : "Perfil do Playground" : "";
  const totals = usage.reduce((out, row) => ({
    tokens: out.tokens + row.tokens, calls: out.calls + row.calls, measured: out.measured + row.measured,
    longest: Math.max(out.longest, row.longest),
  }), { tokens: 0, calls: 0, measured: 0, longest: 0 });
  $("tokens").textContent = number.format(totals.tokens);
  $("calls").textContent = number.format(totals.calls);
  $("longest").textContent = totals.calls ? number.format(Math.round(totals.longest / 100) / 10) + " s" : "—";
  $("active").textContent = number.format(new Set(usage.map(row => row.day)).size);
  $("usage-note").textContent = totals.calls > totals.measured
    ? "O provedor informou tokens em " + number.format(totals.measured) + " de " + number.format(totals.calls) + " gerações."
    : "Atividade por dia, nos últimos 12 meses.";
  heatmap();
  renderModels();
}

function render() {
  updateScope();
  renderUsage();
  renderPool();
  $("queue").textContent = number.format(current.accounts.length) + " no rodízio · " + number.format(current.queued) + " na fila"
    + (current.cooldown_ms ? " · Cooldown de " + Math.ceil(current.cooldown_ms / 1000) + " s" : "");
  renderProfiles();
  const configuration = current.configuration;
  $("runtime-config").replaceChildren(...(configuration?.length ? configuration : [["Estado", "Configuração indisponível"]])
    .map(([label, value]) => {
      const row = node("div");
      row.append(node("dt", label), node("dd", value));
      return row;
    }));
  renderSettings(current.settings);
}

const settingsForm = $("proxy-settings");
const settingsFields = $("proxy-settings-fields");
const settingsStatus = $("proxy-settings-status");
let shownSettings = [];
let editingSettings = false;
let savingSettings = false;
let settingsRestartGeneration = null;

function updatePriorityVisibility() {
  const priority = $("transport-priority");
  if (priority) priority.hidden = settingsForm.elements.transportMode?.value !== "both";
}

function renderSettings(settings) {
  if (!Array.isArray(settings) || editingSettings || savingSettings
    || JSON.stringify(settings) === JSON.stringify(shownSettings)) return;
  shownSettings = settings;
  const primary = [];
  const advanced = [];
  for (const field of settings) {
    if (field.choices) {
      const group = node("fieldset", undefined, "settings-priority");
      if (field.id === "priority") group.id = "transport-priority";
      group.append(node("legend", field.label));
      for (const [value, title] of Object.entries(field.choices)) {
        const option = node("label");
        const input = node("input");
        input.type = "radio";
        input.name = field.id;
        input.value = value;
        input.checked = field.value === value;
        option.append(input, node("span", title));
        group.append(option);
      }
      if (["transportMode", "priority"].includes(field.id)) primary.push(group);
      else advanced.push(group);
      continue;
    }
    const label = node("label", field.label);
    const input = node("input");
    input.name = field.id;
    if (typeof field.value === "boolean") {
      input.type = "checkbox";
      input.checked = field.value;
    } else if (field.text) {
      input.type = "text";
      input.required = true;
      input.maxLength = 256;
      input.value = field.value;
    } else {
      input.type = "number";
      input.min = field.min;
      input.max = field.max;
      input.required = true;
      input.value = field.value;
    }
    label.append(input);
    advanced.push(label);
  }
  $("proxy-settings-inputs").replaceChildren(...primary);
  $("advanced-settings-inputs").replaceChildren(...advanced);
  $("advanced-settings").hidden = advanced.length === 0;
  updatePriorityVisibility();
  settingsFields.disabled = settings.length === 0;
}

settingsForm.addEventListener("input", () => {
  editingSettings = true;
  settingsStatus.textContent = "Alterações pendentes.";
  updatePriorityVisibility();
});
settingsForm.addEventListener("invalid", event => {
  const disclosure = event.target.closest("details");
  if (disclosure) disclosure.open = true;
}, true);
settingsForm.addEventListener("submit", async event => {
  event.preventDefault();
  if (savingSettings) return;
  const data = new FormData(settingsForm);
  const changes = Object.fromEntries(shownSettings.flatMap(field => {
    const value = data.get(field.id);
    const next = typeof field.value === "boolean" ? value !== null
      : typeof field.value === "number" ? Number(value) : value?.trim();
    return next === field.value ? [] : [[field.id, next]];
  }));
  if (!Object.keys(changes).length) {
    editingSettings = false;
    settingsStatus.textContent = "Nenhuma alteração para aplicar.";
    return;
  }
  savingSettings = true;
  const generationBeforeSave = knownGeneration;
  settingsFields.disabled = true;
  settingsStatus.textContent = "Aplicando…";
  try {
    const post = (path, body) => fetch(path, {
      method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(body),
      signal: AbortSignal.timeout(5000),
    });
    let response = await post("/dashboard/settings", changes);
    // Supervisores antigos conhecem a rota de contas, mas não a de configurações.
    const legacy = response.status === 403;
    if (legacy) {
      await response.body?.cancel();
      response = await post("/dashboard/accounts", { action: "settings", settings: changes });
    }
    const result = await response.json();
    if (!response.ok) throw Error(result.error?.message || "Falha ao aplicar configurações.");
    if (legacy && result.reconnect) {
      const restart = await post("/dashboard/restart", { scope: "all" });
      if (!restart.ok) throw Error("Configuração salva. Não foi possível iniciar a troca do navegador.");
    }
    editingSettings = false;
    savingSettings = false;
    current.settings = result.settings;
    renderSettings(result.settings);
    settingsRestartGeneration = result.reconnect ? generationBeforeSave : null;
    settingsStatus.textContent = result.reconnect
      ? "Salvo. O navegador muda após as gerações ativas."
      : "Salvo. Vale para novas requisições.";
    void refresh();
  } catch (error) {
    settingsStatus.textContent = error.message || "Falha ao aplicar configurações.";
  } finally {
    savingSettings = false;
    settingsFields.disabled = false;
  }
});

/* ------------------------------------------------------------------ *
 * Abas
 * ------------------------------------------------------------------ */

const tabs = [...document.querySelectorAll(".tab")];
const panels = new Map(tabs.map(tab => [tab.dataset.panel, $(tab.getAttribute("aria-controls"))]));

const tabNotes = {
  visao: "Uso, conexões e rodízio do Novidia Backend.",
  telemetria: "Tokens, categorias e tempos de execução por modelo.",
  recursos: "Uso detalhado de CPU e RAM do Novidia Backend, Chromium e máquina.",
  ferramentas: "Índices de uso de tools, MCPs e skills.",
  perfis: "Perfis locais, sessões e validação.",
  modelos: "Catálogo, janela de contexto e uso por modelo.",
  orquestrador: "Roteamento automático por acertividade, Garçom inteligente, benchmark e failover.",
  vision: "Sistema de visão de baixa latência, detecção via NVIDIA details e rodízio em tempo real.",
  benchmarks: "Tempos por fase de geração: fila, preparo, submit, Send → POST, upstream e streaming.",
  logs: "Operações recentes do Novidia Backend.",
  config: "Navegador em uso, prioridade, fila e limites de geração.",
};

function selectTab(name, focus = false) {
  const target = panels.has(name) ? name : "visao";
  activeTab = target;
  for (const tab of tabs) {
    const active = tab.dataset.panel === target;
    tab.setAttribute("aria-selected", String(active));
    tab.tabIndex = active ? 0 : -1;
    const panel = panels.get(tab.dataset.panel);
    panel.hidden = !active;
    if (active) {
      panel.classList.remove("is-entering");
      void panel.offsetWidth;
      panel.classList.add("is-entering");
    }
    if (active) {
      $("topbar-title").textContent = tab.textContent.trim();
      tab.scrollIntoView({ block: "nearest", inline: "nearest" });
      if (focus) tab.focus({ preventScroll: true });
    }
  }
  $("topbar-note").textContent = tabNotes[target];
  $("profile-actions").hidden = target !== "perfis";
  if (location.hash.slice(1) !== target) history.replaceState(null, "", "#" + target);
  if (target === "recursos" && !resourcesPaused && (!backendSseConnected || !current.resources)) void refreshResources();
  if (target === "orquestrador" && (!backendSseConnected || !current.orchestrator)) void refreshOrchestrator();
  if (target === "vision" && (visionStreamState !== "open" || !current.vision)) void refreshVision();
  if (target === "benchmarks") void refreshBenchmarks();
}

for (const tab of tabs) tab.addEventListener("click", () => selectTab(tab.dataset.panel));
$("tabs").addEventListener("keydown", event => {
  const index = tabs.indexOf(document.activeElement);
  if (index < 0) return;
  const offset = { ArrowRight: 1, ArrowLeft: -1, ArrowDown: 1, ArrowUp: -1 }[event.key];
  if (!offset && event.key !== "Home" && event.key !== "End") return;
  event.preventDefault();
  const next = event.key === "Home" ? tabs[0] : event.key === "End" ? tabs.at(-1)
    : tabs[(index + offset + tabs.length) % tabs.length];
  selectTab(next.dataset.panel, true);
});
for (const link of document.querySelectorAll("[data-goto]")) {
  link.addEventListener("click", event => {
    event.preventDefault();
    selectTab(link.dataset.goto, true);
  });
}

/* ------------------------------------------------------------------ *
 * Telemetria
 * ------------------------------------------------------------------ */

function duration(ms) {
  if (!ms) return "—";
  if (ms < 1000) return number.format(Math.round(ms)) + " ms";
  if (ms < 60_000) return number.format(Math.round(ms / 100) / 10) + " s";
  return number.format(Math.floor(ms / 60_000)) + " min " + number.format(Math.round((ms % 60_000) / 1000)) + " s";
}

function telemetryScope(model) {
  const data = current.telemetry;
  if (!data) return null;
  const rows = model ? data.models.filter(row => row.model === model) : data.models;
  const sum = key => rows.reduce((total, row) => total + (row[key] ?? 0), 0);
  return {
    rows,
    totals: {
      events: sum("events"),
      input_tokens: sum("input_tokens"),
      output_tokens: sum("output_tokens"),
      total_tokens: sum("total_tokens"),
      prompt_tokens: sum("prompt_tokens"),
      tool_tokens: sum("tool_tokens"),
      skill_tokens: sum("skill_tokens"),
      mcp_tokens: sum("mcp_tokens"),
      tool_calls: sum("tool_calls"),
      mcp_calls: sum("mcp_calls"),
      skill_calls: sum("skill_calls"),
      duration_ms: sum("duration_ms"),
    },
  };
}

function updateTelemetryOptions() {
  const models = [...new Set((current.telemetry?.models ?? []).map(row => row.model))].sort();
  const options = [["", "Todos os modelos"], ...models.map(id => [id, id])];
  for (const picker of [telemetryModelPicker, toolsModelPicker]) {
    picker.setOptions(options.map(([value, label]) => ({ value, label })));
  }
}

function renderTelemetry() {
  const scope = telemetryScope(telemetryModelPicker.value);
  const metrics = {
    "tel-input": scope?.totals.input_tokens ?? 0,
    "tel-output": scope?.totals.output_tokens ?? 0,
    "tel-total": scope?.totals.total_tokens ?? 0,
    "tel-requests": scope?.totals.events ?? 0,
    "tel-duration": duration(scope?.totals.duration_ms ?? 0),
  };
  for (const [id, value] of Object.entries(metrics)) {
    $(id).textContent = typeof value === "number" ? number.format(value) : value;
  }
  $("telemetry-note").textContent = scope?.totals.events
    ? "Telemetria local de " + number.format(scope.totals.events) + " requisições · nunca sai desta máquina."
    : "Telemetria local, nunca enviada para fora da máquina.";

  const categories = [
    { label: "Prompts", value: scope?.totals.prompt_tokens ?? 0, tone: "prompt" },
    { label: "Tools", value: scope?.totals.tool_tokens ?? 0, tone: "tool" },
    { label: "Skills", value: scope?.totals.skill_tokens ?? 0, tone: "skill" },
    { label: "MCPs", value: scope?.totals.mcp_tokens ?? 0, tone: "mcp" },
  ];
  segmentedBar($("tel-categories"), categories, { empty: "Nenhuma geração registrada." });

  /* Série diária: entrada e saída dos últimos 30 dias. */
  const daily = new Map();
  for (const row of current.telemetry?.daily ?? []) {
    if (telemetryModelPicker.value && row.model !== telemetryModelPicker.value) continue;
    const current_ = daily.get(row.day) ?? { input: 0, output: 0 };
    current_.input += row.input_tokens;
    current_.output += row.output_tokens;
    daily.set(row.day, current_);
  }
  const days = [...daily.keys()].sort().slice(-30);
  const points = days.map(day => ({
    label: day.slice(8) + "/" + day.slice(5, 7),
    hint: day + " · " + number.format(daily.get(day).input) + " consumidos · " + number.format(daily.get(day).output) + " gerados",
    values: [daily.get(day).input, daily.get(day).output],
  }));
  stackedColumns($("tel-daily"), points, {
    series: [{ key: "input", label: "Consumidos" }, { key: "output", label: "Gerados" }],
    title: "Tokens consumidos e gerados por dia",
    empty: "Nenhuma geração registrada nos últimos 30 dias.",
    format: value => number.format(Math.round(value)),
  });

  const recent = (current.telemetry?.events ?? [])
    .filter(row => !telemetryModelPicker.value || row.model === telemetryModelPicker.value)
    .slice(0, 80);
  $("tel-events").querySelector("tbody").replaceChildren(...(recent.length ? recent.map(row => {
    const tr = node("tr");
    const cell = node("td");
    const time = node("time", new Date(row.at).toLocaleString("pt-BR", { dateStyle: "short", timeStyle: "medium" }));
    time.dateTime = row.at;
    cell.append(time);
    tr.append(cell);
    tr.append(node("th", row.model, "cell-name"));
    tr.append(node("td", row.account ?? "—"));
    tr.append(node("td", number.format(row.input_tokens)));
    tr.append(node("td", number.format(row.output_tokens)));
    tr.append(node("td", number.format(row.tool_calls)));
    tr.append(node("td", number.format(row.skill_calls)));
    tr.append(node("td", number.format(row.mcp_calls)));
    tr.append(node("td", duration(row.duration_ms)));
    return tr;
  }) : [emptyRow(9, "Nenhuma requisição registrada.")]));

  const rows = scope?.rows ?? [];
  const grandTotal = rows.reduce((total, row) => total + row.total_tokens, 0);
  $("tel-models").querySelector("tbody").replaceChildren(...(rows.length ? rows.map(row => {
    const tr = node("tr");
    tr.append(node("th", row.model, "cell-name"));
    tr.append(node("td", number.format(row.input_tokens)));
    tr.append(node("td", number.format(row.output_tokens)));
    tr.append(node("td", number.format(row.tool_tokens)));
    tr.append(node("td", number.format(row.skill_tokens)));
    tr.append(node("td", number.format(row.mcp_tokens)));
    tr.append(node("td", duration(row.events ? row.duration_ms / row.events : 0)));
    const share = node("td", undefined, "cell-share");
    const track = node("div", undefined, "share-track");
    const bar = node("div", undefined, "share-bar");
    bar.style.width = (grandTotal ? Math.max(2, Math.round((row.total_tokens / grandTotal) * 100)) : 0) + "%";
    track.append(bar);
    share.append(track, node("small", grandTotal ? Math.round((row.total_tokens / grandTotal) * 100) + "%" : "—"));
    tr.append(share);
    return tr;
  }) : [emptyRow(8, "Nenhuma geração registrada.")]));
}

function emptyRow(columns, message) {
  const tr = node("tr", undefined, "empty-row");
  const td = node("td", message);
  td.colSpan = columns;
  tr.append(td);
  return tr;
}

function renderTools() {
  const data = current.telemetry;
  const model = toolsModelPicker.value;
  const items = (data?.items ?? []).filter(item => !model || item.model === model);
  const index = (kind) => items.filter(item => item.kind === kind)
    .sort((a, b) => b.calls - a.calls || b.tokens - a.tokens)
    .map(item => ({
      key: kind + ":" + item.name,
      kind,
      name: item.name,
      label: item.name,
      value: item.calls,
      display: number.format(item.calls) + (item.calls === 1 ? " chamada" : " chamadas"),
      hint: number.format(item.tokens) + " tokens · " + duration(item.calls ? item.duration_ms / item.calls : 0) + " por uso · "
        + number.format(item.days) + (item.days === 1 ? " dia" : " dias"),
      tone: kind,
    }));
  const activeKey = selectedToolItem ? selectedToolItem.kind + ":" + selectedToolItem.name : "";
  const toggleItem = row => {
    const same = selectedToolItem && selectedToolItem.kind === row.kind && selectedToolItem.name === row.name;
    selectedToolItem = same ? null : { kind: row.kind, name: row.name };
    renderTools();
  };
  rankBars($("index-tools"), index("tool"), { empty: "Nenhuma tool registrada.", activeKey, onSelect: toggleItem });
  rankBars($("index-mcps"), index("mcp"), { empty: "Nenhum MCP registrado.", activeKey, onSelect: toggleItem });
  rankBars($("index-skills"), index("skill"), { empty: "Nenhuma skill registrada.", activeKey, onSelect: toggleItem });

  const runs = (data?.runs ?? [])
    .filter(run => (!model || run.model === model)
      && (!selectedToolItem || (run.kind === selectedToolItem.kind && run.name === selectedToolItem.name)))
    .slice(0, 80);
  const runsNote = $("runs-title")?.nextElementSibling;
  if (runsNote) {
    runsNote.textContent = selectedToolItem
      ? "Filtrado por " + selectedToolItem.name + " · clique novamente no item para limpar."
      : "Tempo real de execução por item e modelo.";
  }
  $("runs-table").querySelector("tbody").replaceChildren(...(runs.length ? runs.map(run => {
    const tr = node("tr");
    const time = node("time", new Date(run.at).toLocaleString("pt-BR"));
    time.dateTime = run.at;
    tr.append(node("td", ""));
    tr.firstChild.replaceChildren(time);
    tr.append(node("td", { tool: "Tool", mcp: "MCP", skill: "Skill" }[run.kind] ?? run.kind, "cell-kind"));
    tr.append(node("th", run.name, "cell-name"));
    tr.append(node("td", run.model));
    tr.append(node("td", duration(run.duration_ms)));
    tr.append(node("td", number.format(run.tokens)));
    tr.append(node("td", run.source === "cliente" ? "Relato do cliente" : "Observado pelo proxy"));
    return tr;
  }) : [emptyRow(7, "Nenhuma execução registrada.")]));
}

/* ------------------------------------------------------------------ *
 * Recursos (CPU e RAM)
 * ------------------------------------------------------------------ */

function formatBytes(bytes) {
  const value = Number(bytes) || 0;
  if (value <= 0) return "0 B";
  if (value < 1024) return Math.round(value) + " B";
  if (value < 1024 ** 2) return Math.round(value / 1024) + " KB";
  if (value < 1024 ** 3) return (value / 1024 ** 2).toFixed(1).replace(".", ",") + " MB";
  return (value / 1024 ** 3).toFixed(2).replace(".", ",") + " GB";
}

function formatPct(value) {
  return (Number(value) || 0).toFixed(1).replace(".", ",") + "%";
}

function formatUptime(seconds) {
  const s = Math.max(0, Math.round(seconds || 0));
  if (s < 60) return s + " s";
  if (s < 3600) return Math.floor(s / 60) + " min " + (s % 60) + " s";
  const hours = Math.floor(s / 3600);
  const mins = Math.floor((s % 3600) / 60);
  return hours + " h " + mins + " min";
}

function updateResourceFilters(components) {
  const list = [["", "Todas as partes", "all"], ...components.map(c => [c.id, c.label, c.id])];
  const revision = JSON.stringify(list);
  if (revision === resFilterRevision) return;
  resFilterRevision = revision;
  resFilterPicker.setOptions(list.map(([value, label, tone]) => ({
    value,
    label,
    preview: () => {
      const dot = node("span", undefined, "res-dot");
      dot.dataset.tone = tone;
      return dot;
    },
  })));
  const dot = $("res-filter-dot");
  if (dot) dot.dataset.tone = resFilterPicker.value || "all";
}

function renderResources() {
  const data = current.resources;
  if (!data) return;
  const { summary, host, components, processes, pool, peaks, history } = data;
  updateResourceFilters(components);

  $("res-status").textContent = resourcesPaused
    ? "Coleta pausada"
    : backendSseConnected ? "Tempo real (SSE)" : "Atualiza a cada 2 s";

  $("res-proxy-ram").textContent = formatBytes(summary.pss_bytes);
  $("res-proxy-cpu").textContent = formatPct(summary.cpu_pct);
  $("res-host-ram").textContent = formatBytes(host.ram.used_bytes) + " / " + formatBytes(host.ram.total_bytes);
  $("res-host-cpu").textContent = formatPct(host.cpu_pct);

  const ramChart = resChartMode === "ram";
  const chartValue = ramChart ? formatBytes : formatPct;
  timeSeries($("res-history"), history.map(sample => {
    const values = ramChart
      ? [sample.proxy_pss_bytes, sample.host_ram_pct * host.ram.total_bytes / 100]
      : [sample.proxy_host_cpu_pct, sample.host_cpu_pct];
    const label = clock.format(sample.at);
    return { at: sample.at, label, values,
      hint: label + " · Proxy " + chartValue(values[0]) + " · Máquina " + chartValue(values[1]) };
  }), {
    title: ramChart ? "RAM do proxy (PSS) e da máquina" : "CPU do proxy e da máquina, em porcentagem da capacidade total",
    format: chartValue,
    max: ramChart ? undefined : 100,
    series: [
      { key: "proxy", label: "Proxy", current: chartValue(ramChart ? summary.pss_bytes : summary.host_cpu_pct) },
      { key: "host", label: "Máquina", current: chartValue(ramChart ? host.ram.used_bytes : host.cpu_pct) },
    ],
  });

  $("res-side-parts").hidden = resSideMode !== "parts";
  $("res-side-cores").hidden = resSideMode !== "cores";
  $("res-side-memory").hidden = resSideMode !== "memory";

  if ($("res-details").open && resSideMode === "parts") {
    const segments = components.map(comp => ({
      key: comp.id,
      label: comp.label,
      value: comp.pss_bytes,
      tone: comp.id,
    }));
    $("res-ram-share").hidden = segments.filter(segment => segment.value > 0).length < 2;
    if (!$("res-ram-share").hidden) segmentedBar($("res-ram-share"), segments, {
      empty: "Nenhum processo medido.",
      formatValue: formatBytes,
      activeKey: resFilterPicker.value,
      onSelect: key => {
        resFilterPicker.select(resFilterPicker.value === key ? "" : key);
        const dot = $("res-filter-dot");
        if (dot) dot.dataset.tone = resFilterPicker.value || "all";
        selectResourceAnalysis("processes");
      },
    });
    const stats = [
      ["Pico de RAM do proxy", formatBytes(peaks.max_pss_bytes)],
      ["Pico de CPU do proxy", formatPct(peaks.max_cpu_pct)],
      ["RSS do proxy", formatBytes(summary.rss_bytes)],
      ["RAM da máquina usada", formatPct(host.ram.used_pct)],
      ["Fatia do proxy na RAM da máquina", formatPct(summary.host_ram_pct)],
      ["CPU do proxy na máquina", formatPct(summary.host_cpu_pct)],
      ["Processos · threads", summary.process_count + " · " + summary.thread_count],
      ["RAM da máquina disponível", formatBytes(host.ram.available_bytes)],
      ["Swap da máquina", formatBytes(host.ram.swap_used_bytes)],
      ["CPU da máquina · usuário / sistema", formatPct(host.user_pct) + " / " + formatPct(host.system_pct)],
      ["Núcleos · carga média", host.cores + " · " + number.format(host.loadavg[0])],
      ["Contextos abertos", pool.contexts_open + " / " + pool.contexts_total],
      ["Abas aquecidas", pool.warm_pages + " / " + pool.warm_pool_limit],
      ["Loop de eventos", summary.event_loop_lag_ms + " ms"],
      ["Tempo em execução", formatUptime(summary.uptime_s)],
      ["Privada total", formatBytes(summary.private_bytes)],
      ["Compartilhada", formatBytes(summary.shared_bytes)],
      ["RSS do runtime", formatBytes(summary.bun.rss_bytes)],
      ["Heap do runtime", formatBytes(summary.bun.heap_used_bytes) + " / " + formatBytes(summary.bun.heap_total_bytes)],
      ["Buffers / Ext", formatBytes(summary.bun.external_bytes + summary.bun.array_buffers_bytes)],
      ["Swap árvore", formatBytes(summary.swap_bytes)],
    ];
    $("res-bun-stats").replaceChildren(...stats.map(([label, val]) => {
      const wrap = node("div");
      wrap.append(node("dt", label), node("dd", val));
      return wrap;
    }));
    const breakdown = [["proxy", "Proxy Rust e driver"], ["chromium_browser", "Chromium"], ["chromium_renderer", "Abas"]];
    const lastSample = history.at(-1);
    timeSeries($("res-component-history"), history.map(sample => {
      const label = clock.format(sample.at);
      const parts = ramChart ? sample.parts_pss : sample.parts_cpu;
      const values = breakdown.map(([key]) => parts[key]);
      return { at: sample.at, label, values, hint: label + " · " + breakdown.map(([, name], index) =>
        name + " " + chartValue(values[index])).join(" · ") };
    }), {
      title: ramChart ? "RAM por componente" : "CPU por componente",
      format: chartValue,
      series: breakdown.map(([key, label]) => ({
        key, label, current: chartValue((ramChart ? lastSample?.parts_pss : lastSample?.parts_cpu)?.[key] ?? 0),
      })),
    });
  } else if ($("res-details").open && resSideMode === "cores") {
    const cells = host.per_core.map(core => {
      const cell = node("div", undefined, "core-cell");
      const head = node("div", undefined, "core-head");
      head.append(node("span", core.id.toUpperCase()), node("strong", formatPct(core.used_pct)));
      const meter = node("div", undefined, "core-meter");
      const fill = node("div", undefined, "core-meter-fill");
      fill.style.width = Math.min(100, Math.max(2, Math.round(core.used_pct))) + "%";
      fill.dataset.heat = core.used_pct >= 85 ? "hot" : core.used_pct >= 55 ? "high" : "";
      meter.append(fill);
      cell.append(head, meter);
      return cell;
    });
    $("res-cores").replaceChildren(...(cells.length ? cells : [node("p", "Sem leitura por núcleo.", "empty")]));
  } else if ($("res-details").open) {
    rankBars($("res-memory-detail"), [
      { label: "Proxy · PSS real", value: summary.pss_bytes, display: formatBytes(summary.pss_bytes), hint: "Memória exclusiva + fração proporcional da compartilhada", tone: "proxy" },
      { label: "Proxy · Memória privada", value: summary.private_bytes, display: formatBytes(summary.private_bytes), hint: "Heap, stack e páginas não compartilhadas", tone: "model" },
      { label: "Proxy · Memória compartilhada", value: summary.shared_bytes, display: formatBytes(summary.shared_bytes), hint: "Binário Chromium/bibliotecas em comum entre processos", tone: "skill" },
      { label: "Runtime · heap usado", value: summary.bun.heap_used_bytes, display: formatBytes(summary.bun.heap_used_bytes), hint: "Total reservado no heap: " + formatBytes(summary.bun.heap_total_bytes), tone: "tool" },
      { label: "Proxy · Swap", value: summary.swap_bytes, display: formatBytes(summary.swap_bytes), hint: "Páginas da árvore do proxy em swap", tone: "mcp" },
      { label: "Máquina · Cache + Buffers", value: host.ram.cached_bytes + host.ram.buffers_bytes, display: formatBytes(host.ram.cached_bytes + host.ram.buffers_bytes), hint: "Memória recuperável pelo SO", tone: "skill" },
    ], { empty: "Sem métricas de memória." });
  }

  $("res-components-wrap").hidden = resLeftMode !== "components";
  $("res-accounts-wrap").hidden = resLeftMode !== "accounts";
  $("res-processes-wrap").hidden = $("res-process-controls").hidden = resLeftMode !== "processes";

  if (resLeftMode === "components") {
    const activeFilter = resFilterPicker.value;
    $("res-components").querySelector("tbody").replaceChildren(...(components.length ? components.map(comp => {
      const selected = activeFilter === comp.id;
      const tr = node("tr", undefined, "res-row-clickable" + (selected ? " res-row-active" : ""));
      const toggle = () => {
        resFilterPicker.select(selected ? "" : comp.id);
        const dot = $("res-filter-dot");
        if (dot) dot.dataset.tone = resFilterPicker.value || "all";
        selectResourceAnalysis("processes");
      };
      const nameTh = node("th");
      const btn = node("button", undefined, "res-comp-btn");
      btn.type = "button";
      btn.setAttribute("aria-pressed", String(selected));
      const dot = node("span", undefined, "res-dot");
      dot.dataset.tone = comp.id;
      btn.append(dot, node("span", comp.label));
      btn.addEventListener("click", event => { event.stopPropagation(); toggle(); });
      nameTh.append(btn);
      tr.addEventListener("click", toggle);
      tr.append(nameTh);
      tr.append(node("td", number.format(comp.processes)));
      tr.append(node("td", number.format(comp.threads)));
      tr.append(node("td", formatPct(comp.cpu_pct)));
      tr.append(node("td", formatBytes(comp.pss_bytes)));
      tr.append(node("td", formatBytes(comp.rss_bytes)));
      tr.append(node("td", formatBytes(comp.private_bytes)));
      const share = node("td", undefined, "cell-share");
      const track = node("div", undefined, "share-track");
      const bar = node("div", undefined, "share-bar");
      bar.style.width = Math.max(2, Math.round(comp.ram_share_pct)) + "%";
      track.append(bar);
      share.append(track, node("small", Math.round(comp.ram_share_pct) + "%"));
      tr.append(share);
      return tr;
    }) : [emptyRow(8, "Nenhum processo detectado.")]));
  } else if (resLeftMode === "accounts") {
    const rows = pool.accounts;
    $("res-accounts").querySelector("tbody").replaceChildren(...(rows.length ? rows.map(acc => {
      const tr = node("tr");
      tr.append(node("th", acc.id, "cell-name"));
      const transportTd = node("td");
      transportTd.append(statusBadge(acc.transport === "nvidia-api" ? "API NVIDIA" : "Playground", acc.transport === "nvidia-api" ? "api" : "ready"));
      tr.append(transportTd);
      const stateMeta = {
        open: ["Aberto", "ready", false],
        opening: ["Abrindo", "waiting", true],
        closed: ["Ocioso (fechado)", "muted", false],
        api: ["Chave HTTP", "api", false],
      }[acc.browser] ?? [acc.browser, "muted", false];
      const stateTd = node("td");
      stateTd.append(statusBadge(stateMeta[0], stateMeta[1], stateMeta[2]));
      tr.append(stateTd);
      tr.append(node("td", number.format(acc.open_pages)));
      tr.append(node("td", number.format(acc.warm_pages)));
      const flightTd = node("td");
      if (acc.in_flight) flightTd.append(statusBadge(number.format(acc.in_flight) + " em andamento", "busy", true));
      else flightTd.textContent = "0";
      tr.append(flightTd);
      return tr;
    }) : [emptyRow(6, "Nenhuma conta configurada.")]));
  }

  if (resLeftMode !== "processes") return;
  const processTable = $("res-processes");
  if (processTable.contains(document.activeElement)) return;
  const expanded = new Set([...processTable.querySelectorAll("details[open]")].map(item => item.dataset.pid));
  const filter = resFilterPicker.value;
  const sortBy = resSortPicker.value || "pss";
  const visibleProcs = processes
    .filter(proc => !filter || proc.component === filter)
    .slice()
    .sort((a, b) => {
      if (sortBy === "rss") return b.rss_bytes - a.rss_bytes || a.pid - b.pid;
      if (sortBy === "cpu") return b.cpu_pct - a.cpu_pct || b.pss_bytes - a.pss_bytes;
      if (sortBy === "threads") return b.threads - a.threads || b.pss_bytes - a.pss_bytes;
      if (sortBy === "pid") return a.pid - b.pid;
      return b.pss_bytes - a.pss_bytes || b.cpu_pct - a.cpu_pct;
    });

  $("res-proc-note").textContent = number.format(visibleProcs.length) + " de "
    + number.format(processes.length) + " processos" + (filter ? " (filtrado)" : "");

  processTable.querySelector("tbody").replaceChildren(...(visibleProcs.length ? visibleProcs.map(proc => {
    const tr = node("tr");
    const process = node("th");
    process.scope = "row";
    const details = node("details", undefined, "process-details");
    details.dataset.pid = String(proc.pid);
    details.open = expanded.has(details.dataset.pid);
    const label = node("summary", proc.role);
    const stats = node("dl");
    for (const [key, value] of [
      ["PID", proc.pid], ["Executável", proc.comm], ["Estado", proc.state], ["Threads", proc.threads],
      ["RSS", formatBytes(proc.rss_bytes)], ["Privada", formatBytes(proc.private_bytes)],
      ["Swap", formatBytes(proc.swap_bytes)],
      ["CPU · usuário / sistema", formatPct(proc.user_cpu_pct) + " / " + formatPct(proc.sys_cpu_pct)],
    ]) stats.append(node("dt", key), node("dd", value));
    details.append(label, stats);
    process.append(details);
    tr.append(process, node("td", formatPct(proc.cpu_pct)), node("td", formatBytes(proc.pss_bytes)));
    return tr;
  }) : [emptyRow(3, "Nenhum processo para este filtro.")]));
}

function applyResourcesPayload(data) {
  if (resourcesPaused || !data || typeof data !== "object") return;
  current.resources = data;
  renderResources();
}

function applyLogsPayload(data) {
  if (logsPaused) return;
  const logs = Array.isArray(data?.logs) ? data.logs : Array.isArray(data) ? data : null;
  if (!logs) return;
  $("log-state").textContent = (backendSseConnected ? "Tempo real (SSE)" : "Atualiza a cada 2 s") + " · Últimos 150 eventos";
  const revision = JSON.stringify(logs);
  if (revision === logRevision) return;
  logRevision = revision;
  const entries = logs.slice().reverse().map(entry => {
    const row = node("li", undefined, "log-row");
    const time = node("time", clock.format(entry.at));
    time.dateTime = new Date(entry.at).toISOString();
    const level = node("span", { info: "Info", warn: "Aviso", error: "Erro" }[entry.level] ?? "Info", "log-level");
    level.dataset.level = entry.level;
    const detail = node("div");
    detail.append(node("strong", entry.message));
    const source = [entry.account, entry.model].filter(Boolean).join(" · ");
    if (source) detail.append(node("small", source));
    row.append(time, level, detail);
    return row;
  });
  $("log-list").replaceChildren(...(entries.length ? entries : [node("li", "Nenhum evento registrado.", "empty")]));
}

function applyStatePayload(newState) {
  if (!newState || typeof newState !== "object") return;
  const serialized = JSON.stringify(newState);
  const restarting = applyRestartState(newState.system?.restart);
  if (!restarting) {
    $("connection").textContent = backendSseConnected ? "Ao vivo" : "Online";
    $("connection").dataset.online = "true";
  }
  if (serialized !== last) {
    last = serialized;
    current = { ...current, ...newState };
    render();
  }
}

function applyTelemetryPayload(telemetry) {
  if (!telemetry || typeof telemetry !== "object") return;
  current.telemetry = telemetry;
  updateTelemetryOptions();
  renderTelemetry();
  renderTools();
  renderModels();
}

function applyOrchestratorPayload(data) {
  if (!data || typeof data !== "object") return;
  current.orchestrator = data;
  renderOrchestrator();
}

function applyProjectChangedPayload(payload) {
  if (!payload || typeof payload !== "object") return;
  if (Array.isArray(payload.projects)) {
    current.projects = payload.projects;
  }
}

async function refreshResources() {
  if (resourcesPaused || resourcesLoading || document.hidden) return;
  resourcesLoading = true;
  try {
    const response = await fetch("/dashboard/resources", { signal: AbortSignal.timeout(5000) });
    if (!response.ok) throw Error();
    applyResourcesPayload(await response.json());
  } catch {
    if (!resourcesPaused && !current.resources) {
      $("res-status").textContent = "Métricas de recursos indisponíveis. Tentando reconectar…";
    }
  } finally {
    resourcesLoading = false;
  }
}

async function refreshLogs() {
  if (logsPaused || logsLoading || document.hidden) return;
  logsLoading = true;
  try {
    const response = await fetch("/dashboard/logs", { signal: AbortSignal.timeout(5000) });
    if (!response.ok) throw Error();
    applyLogsPayload(await response.json());
  } catch {
    if (!logsPaused) $("log-state").textContent = "Logs indisponíveis. Tentando reconectar…";
  } finally {
    logsLoading = false;
  }
}

function applyRestartState(restart) {
  if (!restart) {
    notice.clear("restart");
    return false;
  }
  if (knownGeneration === null) {
    knownGeneration = restart.generation;
    knownRestartError = restart.last_error;
  }
  if (knownDashboardVersion === null) knownDashboardVersion = restart.dashboard_version;
  if (settingsRestartGeneration !== null && restart.status === "idle") {
    if (restart.last_error) {
      if (!editingSettings) settingsStatus.textContent = "Configuração salva. A troca do navegador falhou.";
      settingsRestartGeneration = null;
    } else if (restart.generation > settingsRestartGeneration) {
      if (!editingSettings) settingsStatus.textContent = "Navegador atualizado.";
      settingsRestartGeneration = null;
    }
  }

  if (restart.last_error && restart.last_error !== knownRestartError) {
    knownRestartError = restart.last_error;
    inform("Falha ao reiniciar: " + restart.last_error);
  } else if (!restart.last_error) {
    knownRestartError = null;
  }

  if (restart.status !== "idle") {
    $("connection").textContent = "Reiniciando…";
    $("connection").dataset.online = "restarting";
    const copy = restart.status === "validating"
      ? "Validando módulos e recompilando o dashboard…"
      : restart.status === "draining"
        ? "Reinício agendado · " + number.format(restart.in_flight_old) + " em andamento · "
          + number.format(restart.held_requests) + " aguardando na fila."
        : "Subindo novo núcleo do proxy · " + number.format(restart.held_requests) + " aguardando.";
    notice.pending("restart", copy);
    if (!restartWatchTimer && !backendSseConnected) {
      restartWatchTimer = setInterval(() => { void refresh(); }, 700);
    }
    return true;
  }

  notice.clear("restart");
  if (restartWatchTimer) {
    clearInterval(restartWatchTimer);
    restartWatchTimer = undefined;
  }

  if (restart.generation > knownGeneration && restart.dashboard_version === knownDashboardVersion) {
    knownGeneration = restart.generation;
    inform("Novidia Backend reiniciado (geração #" + number.format(restart.generation) + ") sem interromper os agentes.");
  }
  if (restart.dashboard_version && restart.dashboard_version !== knownDashboardVersion) {
    const restartedGen = restart.generation > knownGeneration ? restart.generation : null;
    knownGeneration = restart.generation;
    knownDashboardVersion = restart.dashboard_version;
    if (!busy && !$("dialog").open) {
      try {
        sessionStorage.setItem("playground_reloaded", restartedGen ? String(restartedGen) : "dashboard");
      } catch {}
      inform("Dashboard atualizado. Recarregando…");
      setTimeout(() => location.reload(), 200);
    }
  }
  return false;
}

async function refresh() {
  try {
    const response = await fetch("/dashboard/state", { signal: AbortSignal.timeout(5000) });
    if (!response.ok) throw Error();
    applyStatePayload(await response.json());
  } catch {
    notice.clear("restart");
    $("connection").textContent = "Indisponível";
    $("connection").dataset.online = "false";
    if (!last) $("pool-list").replaceChildren(node("p", "Conexões indisponíveis. Tentando reconectar…", "pool-empty"));
  }
  await refreshTelemetry();
}

async function refreshTelemetry() {
  try {
    const response = await fetch("/dashboard/telemetry", { signal: AbortSignal.timeout(5000) });
    if (!response.ok) throw Error();
    applyTelemetryPayload(await response.json());
  } catch (error) {
    // A telemetria é acessória: a falta dela não tira o painel do ar.
    console.warn("Telemetria indisponível:", error);
  }
}

async function perform(payload) {
  if (busy) throw Error("Aguarde a operação em andamento.");
  busy = true;
  try {
    const response = await fetch("/dashboard/accounts", {
      method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(payload),
    });
    const result = await response.json();
    if (!response.ok) throw Error(result.error?.message || "Não foi possível concluir a operação.");
    return result;
  } finally {
    await refresh();
    busy = false;
  }
}

async function stopProfile(id) {
  if (busy) { inform("Aguarde a operação em andamento."); return; }
  try {
    await perform({ action: "stop", id });
    inform("Processamento de " + id + " interrompido.");
  } catch (error) {
    inform(error.message);
  }
}

async function check(id) {
  if (busy) { inform("Aguarde a operação em andamento."); return; }
  validationErrors.delete(id);
  pendingValidation = id;
  renderProfiles();
  try {
    const result = await perform({ action: "validate", id });
    session.set(id, result.authenticated);
    inform(result.authenticated ? "Sessão válida para " + id + "." : "Entre novamente em " + id + " pelo botão Entrar.");
  } catch (error) {
    validationErrors.set(id, error.message);
    inform(error.message);
  } finally {
    pendingValidation = undefined;
    renderProfiles();
  }
}

function picked(group) {
  return $("form").elements.namedItem(group).value;
}

function preview() {
  const shape = picked("shape");
  const color = picked("color");
  $("preview").replaceChildren(mascot(action === "mascot" ? { shape, color } : current.mascots.find(item => item.id === profile)));
  for (const control of $("shape-options").querySelectorAll("input")) {
    control.nextElementSibling.replaceChildren(mascot({ shape: control.value, color }));
  }
  for (const control of $("color-options").querySelectorAll("input")) {
    control.nextElementSibling.replaceChildren(mascot({ shape, color: control.value }));
  }
}

function openDialog(kind, id) {
  if (busy) { inform("Aguarde a operação em andamento."); return; }
  action = kind;
  profile = id;
  const pet = current.mascots.find(item => item.id === id);
  const copy = {
    add: [id ? "Entrar em " + id : "Adicionar perfil", "Conclua o login na janela do Chromium aberta nesta máquina.", "Abrir login"],
    rename: ["Renomear " + id, "A sessão local será preservada com o novo nome.", "Renomear"],
    remove: ["Remover " + id, "Os cookies, a sessão local e o mascote desse perfil serão apagados.", "Remover perfil"],
    mascot: ["Mascote de " + id, "Escolha um nome, uma forma e uma cor.", "Salvar mascote"],
  }[kind];
  $("dialog-title").textContent = copy[0];
  $("dialog-description").textContent = copy[1];
  $("confirm").textContent = copy[2];
  $("confirm").className = "button " + (kind === "remove" ? "danger" : "primary");
  $("name-field").hidden = kind === "remove" || (kind === "add" && !!id);
  $("name-label").textContent = kind === "mascot" ? "Nome do mascote" : "Nome do perfil";
  $("name").value = kind === "mascot" ? pet?.name ?? "" : kind === "rename" || id ? id : "";
  $("name").required = !$("name-field").hidden;
  $("name").removeAttribute("aria-invalid");
  $("name").setAttribute("aria-describedby", "form-error");
  $("name").maxLength = kind === "mascot" ? 32 : 64;
  $("name").pattern = kind === "mascot" ? ".*" : "[a-z0-9][a-z0-9_\\-]{0,63}";
  $("mascot-fields").hidden = kind !== "mascot";
  $("form").elements.namedItem("shape").value = pet?.shape || "orb";
  $("form").elements.namedItem("color").value = pet?.color || "mint";
  $("form-error").hidden = true;
  $("form-progress").hidden = true;
  preview();
  $("dialog").showModal();
}

$("form").addEventListener("submit", async event => {
  event.preventDefault();
  $("form-error").hidden = true;
  const name = $("name").value.trim();
  if (!$("name-field").hidden && (!name || !$("name").validity.valid)) {
    $("name").setAttribute("aria-invalid", "true");
    $("form-error").textContent = action === "mascot" ? "Informe o nome do mascote."
      : "Use letras minúsculas, números, hífen ou sublinhado no nome do perfil.";
    $("form-error").hidden = false;
    $("name").focus();
    return;
  }
  $("name").removeAttribute("aria-invalid");
  $("confirm").disabled = $("cancel").disabled = $("dismiss").disabled = true;
  const confirmLabel = $("confirm").textContent;
  $("confirm").classList.add("loading");
  $("confirm").textContent = { add: "Abrindo login…", rename: "Renomeando…", remove: "Removendo…", mascot: "Salvando…" }[action];
  $("form-progress").textContent = action === "add"
    ? "Abrindo o Chromium. Conclua o login ou feche a janela para cancelar."
    : "Operação em andamento.";
  $("form-progress").hidden = false;
  const id = action === "add" ? profile || name : profile;
  const renameScope = action === "rename" && scopePicker.value === id;
  if (action === "add") notice.pending("login", "Conclua o login na janela do Chromium.");
  try {
    await perform({ action, id, name, shape: picked("shape"), color: picked("color") });
    if (action === "add") session.set(id, true);
    if (action === "remove") session.delete(id);
    if (renameScope) {
      scopePicker.select(name);
      renderUsage();
      renderPool();
    }
    renderProfiles();
    $("dialog").close();
    inform({ add: "Perfil pronto no rodízio.", rename: "Perfil renomeado.", remove: "Perfil removido.", mascot: "Mascote salvo." }[action]);
  } catch (error) {
    $("form-error").textContent = error.message;
    $("form-error").hidden = false;
  } finally {
    notice.clear("login");
    $("form-progress").hidden = true;
    $("confirm").classList.remove("loading");
    $("confirm").textContent = confirmLabel;
    $("confirm").disabled = $("cancel").disabled = $("dismiss").disabled = false;
  }
});

$("dialog").setAttribute("aria-labelledby", "dialog-title");
$("dialog").addEventListener("cancel", event => { if (busy) event.preventDefault(); });
$("cancel").addEventListener("click", () => $("dialog").close());
$("dismiss").addEventListener("click", () => $("dialog").close());
$("add").addEventListener("click", () => openDialog("add"));

function syncSummary(result) {
  const plural = (count, one, many) => count + " " + (count === 1 ? one : many);
  const parts = [];
  if (result.added.length) parts.push(plural(result.added.length, "chave adicionada", "chaves adicionadas"));
  if (result.updated.length) parts.push(plural(result.updated.length, "chave rotacionada", "chaves rotacionadas"));
  if (result.removed.length) parts.push(plural(result.removed.length, "chave removida", "chaves removidas"));
  if (result.retiring.length) parts.push(plural(result.retiring.length, "sai do rodízio", "saem do rodízio") + " ao terminar a geração atual");
  if (parts.length) return parts.join(" · ") + ".";
  return result.unchanged
    ? "Nada mudou: " + plural(result.unchanged, "chave já estava", "chaves já estavam") + " no rodízio."
    : "Nenhuma chave da NVIDIA visível para o proxy. Exporte NVIDIA_API_KEY ou use PLAYGROUND_KEYS_FILE.";
}

$("sync-keys").addEventListener("click", async () => {
  if (busy) { inform("Aguarde a operação em andamento."); return; }
  const control = $("sync-keys");
  const label = control.textContent;
  control.disabled = true;
  control.classList.add("loading");
  control.textContent = "Sincronizando…";
  notice.pending("sync", "Sincronizando chaves da API NVIDIA…");
  try {
    inform(syncSummary(await perform({ action: "sync" })));
  } catch (error) {
    inform(error.message);
  } finally {
    notice.clear("sync");
    control.disabled = false;
    control.classList.remove("loading");
    control.textContent = label;
  }
});
for (const [group, choices] of [
  ["shape", { orb: "Esfera", cat: "Gato", robot: "Robô" }],
  ["color", { mint: "Menta", blue: "Azul", peach: "Pêssego", lilac: "Lilás" }],
]) {
  for (const [value, name] of Object.entries(choices)) {
    const label = node("label", undefined, "preview-option");
    const radio = node("input");
    radio.type = "radio";
    radio.name = group;
    radio.value = value;
    radio.setAttribute("aria-label", name);
    radio.addEventListener("change", preview);
    const visual = node("span", undefined, "preview-tile");
    label.dataset.label = name;
    label.append(radio, visual);
    $(group + "-options").append(label);
  }
}
$("pause-logs").addEventListener("click", () => {
  logsPaused = !logsPaused;
  $("pause-logs").textContent = logsPaused ? "Retomar logs" : "Pausar logs";
  $("pause-logs").setAttribute("aria-pressed", String(logsPaused));
  if (logsPaused) $("log-state").textContent = "Atualização pausada";
  else void refreshLogs();
});
for (const btn of document.querySelectorAll("[data-res-chart]")) {
  btn.addEventListener("click", () => {
    resChartMode = btn.dataset.resChart;
    for (const item of document.querySelectorAll("[data-res-chart]")) {
      item.setAttribute("aria-pressed", String(item === btn));
    }
    renderResources();
  });
}
for (const btn of document.querySelectorAll("[data-res-side]")) {
  btn.addEventListener("click", () => {
    resSideMode = btn.dataset.resSide;
    for (const item of document.querySelectorAll("[data-res-side]")) {
      item.setAttribute("aria-pressed", String(item === btn));
    }
    renderResources();
  });
}
function selectResourceAnalysis(mode) {
  resLeftMode = mode;
  for (const item of document.querySelectorAll("[data-res-left]")) {
    item.setAttribute("aria-pressed", String(item.dataset.resLeft === mode));
  }
  renderResources();
}
$("res-details").addEventListener("toggle", renderResources);
for (const btn of document.querySelectorAll("[data-res-left]")) {
  btn.addEventListener("click", () => {
    selectResourceAnalysis(btn.dataset.resLeft);
  });
}
$("pause-resources").addEventListener("click", () => {
  resourcesPaused = !resourcesPaused;
  $("pause-resources").textContent = resourcesPaused ? "Retomar coleta" : "Pausar coleta";
  $("pause-resources").setAttribute("aria-pressed", String(resourcesPaused));
  if (resourcesPaused) renderResources();
  else void refreshResources();
});
$("reset-peaks").addEventListener("click", async () => {
  try {
    const response = await fetch("/dashboard/resources", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ action: "reset_peaks" }),
    });
    if (!response.ok) throw Error();
    current.resources = await response.json();
    renderResources();
    inform("Picos de CPU e RAM zerados.");
  } catch {
    inform("Não foi possível zerar os picos.");
  }
});
$("copy").addEventListener("click", async () => {
  const url = location.origin + "/v1";
  try { await navigator.clipboard.writeText(url); inform("URL copiada."); }
  catch { inform(url); }
});

const restartTrigger = $("restart-trigger");
const restartList = $("restart-list");
const restartItems = [...restartList.querySelectorAll("[data-restart]")];
const setRestartMenu = (open, focusFirst = false) => {
  restartTrigger.setAttribute("aria-expanded", String(open));
  restartList.hidden = !open;
  if (open && focusFirst) restartItems[0]?.focus();
};
restartTrigger.addEventListener("click", () => {
  setRestartMenu(restartList.hidden, false);
});
restartTrigger.addEventListener("keydown", event => {
  if (event.key === "ArrowDown" || event.key === "Enter" || event.key === " ") {
    event.preventDefault();
    setRestartMenu(true, true);
  }
});
restartList.addEventListener("keydown", event => {
  const idx = restartItems.indexOf(document.activeElement);
  if (event.key === "Escape") {
    event.preventDefault();
    setRestartMenu(false);
    restartTrigger.focus();
  } else if (event.key === "ArrowDown" && restartItems.length) {
    event.preventDefault();
    restartItems[(idx + 1) % restartItems.length].focus();
  } else if (event.key === "ArrowUp" && restartItems.length) {
    event.preventDefault();
    restartItems[(idx - 1 + restartItems.length) % restartItems.length].focus();
  } else if (event.key === "Home") {
    event.preventDefault();
    restartItems[0]?.focus();
  } else if (event.key === "End") {
    event.preventDefault();
    restartItems.at(-1)?.focus();
  }
});
document.addEventListener("pointerdown", event => {
  if (!$("restart-menu").contains(event.target)) setRestartMenu(false);
});
for (const item of restartItems) {
  item.addEventListener("click", async () => {
    const scope = item.dataset.restart;
    setRestartMenu(false);
    restartTrigger.disabled = true;
    restartTrigger.classList.add("loading");
    if (scope === "dashboard") notice.pending("dashboard-build", "Recompilando o dashboard…");
    try {
      const response = await fetch("/dashboard/restart", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ scope, wait: scope === "dashboard" }),
      });
      const result = await response.json().catch(() => null);
      if (!response.ok || result?.ok === false) {
        throw Error(result?.error?.message ?? result?.error ?? "Não foi possível reiniciar.");
      }
      if (scope === "dashboard") {
        knownDashboardVersion = result.dashboard_version ?? knownDashboardVersion;
        try { sessionStorage.setItem("playground_reloaded", "dashboard"); } catch {}
        inform("Dashboard reconstruído. Recarregando…");
        setTimeout(() => location.reload(), 200);
      } else {
        applyRestartState(result.system?.restart);
        void refresh();
      }
    } catch (error) {
      inform(error.message);
    } finally {
      notice.clear("dashboard-build");
      restartTrigger.disabled = false;
      restartTrigger.classList.remove("loading");
    }
  });
}

try {
  const reloaded = sessionStorage.getItem("playground_reloaded");
  if (reloaded) {
    sessionStorage.removeItem("playground_reloaded");
    inform(reloaded === "dashboard"
      ? "Dashboard atualizado sem interromper os agentes."
      : "Novidia Backend reiniciado (geração #" + reloaded + ") sem interromper os agentes.");
  }
} catch {}

function unwrapSseData(event) {
  const parsed = JSON.parse(event.data);
  if (parsed && typeof parsed === "object" && "data" in parsed && "type" in parsed) {
    return parsed.data;
  }
  return parsed;
}

function startFallbackPolling() {
  if (!fallbackFastTimer) {
    fallbackFastTimer = setInterval(() => {
      void refreshLogs();
      if (activeTab === "recursos") void refreshResources();
    }, 2000);
  }
  if (!fallbackSlowTimer) {
    fallbackSlowTimer = setInterval(() => {
      void refresh();
      if (activeTab === "orquestrador") void refreshOrchestrator();
    }, 3000);
  }
}

function stopFallbackPolling() {
  if (fallbackFastTimer) {
    clearInterval(fallbackFastTimer);
    fallbackFastTimer = undefined;
  }
  if (fallbackSlowTimer) {
    clearInterval(fallbackSlowTimer);
    fallbackSlowTimer = undefined;
  }
}

function markBackendSseConnected() {
  if (backendReconnectTimer) {
    clearTimeout(backendReconnectTimer);
    backendReconnectTimer = undefined;
  }
  if (backendSseConnected) return;
  backendSseConnected = true;
  stopFallbackPolling();
  if ($("connection").dataset.online !== "restarting") {
    $("connection").textContent = "Ao vivo";
    $("connection").dataset.online = "true";
  }
  if (current.resources && !resourcesPaused) {
    $("res-status").textContent = "Tempo real (SSE)";
  }
  if (!logsPaused && logRevision) {
    $("log-state").textContent = "Tempo real (SSE) · Últimos 150 eventos";
  }
}

function connectBackendEvents() {
  if (typeof EventSource !== "function") {
    backendSseConnected = false;
    startFallbackPolling();
    return;
  }
  if (backendEventSource) {
    backendEventSource.close();
    backendEventSource = null;
  }
  if (backendReconnectTimer) {
    clearTimeout(backendReconnectTimer);
    backendReconnectTimer = undefined;
  }

  const source = new EventSource("/api/events");
  backendEventSource = source;
  const connectGuard = setTimeout(() => {
    if (!backendSseConnected && backendEventSource === source) {
      startFallbackPolling();
    }
  }, 4000);

  const handleEvent = (apply) => (event) => {
    clearTimeout(connectGuard);
    markBackendSseConnected();
    try {
      apply(unwrapSseData(event));
    } catch {
      // Ignora payload malformado sem derrubar o stream.
    }
  };

  source.addEventListener("open", () => {
    clearTimeout(connectGuard);
    markBackendSseConnected();
  });
  source.addEventListener("backend.state", handleEvent(applyStatePayload));
  source.addEventListener("backend.resources", handleEvent(applyResourcesPayload));
  source.addEventListener("backend.telemetry", handleEvent(applyTelemetryPayload));
  source.addEventListener("backend.orchestrator", handleEvent(applyOrchestratorPayload));
  source.addEventListener("backend.logs", handleEvent(applyLogsPayload));
  source.addEventListener("project.changed", handleEvent(applyProjectChangedPayload));

  source.addEventListener("error", () => {
    clearTimeout(connectGuard);
    const wasConnected = backendSseConnected;
    backendSseConnected = false;
    if (wasConnected && current.resources && !resourcesPaused) {
      $("res-status").textContent = "Atualiza a cada 2 s";
    }
    if (wasConnected && !logsPaused && logRevision) {
      $("log-state").textContent = "Atualiza a cada 2 s · Últimos 150 eventos";
    }
    startFallbackPolling();
    if (source.readyState === EventSource.CLOSED && backendEventSource === source) {
      source.close();
      backendEventSource = null;
      if (!backendReconnectTimer) {
        backendReconnectTimer = setTimeout(connectBackendEvents, 3000);
      }
    }
  });
}

refresh();
refreshLogs();
refreshResources();
refreshOrchestrator();
connectBackendEvents();
refreshVision();
connectVisionStream();
refreshBenchmarks();
auxTabPollTimer = setInterval(() => {
  if (activeTab === "vision" && visionStreamState !== "open") void refreshVision();
  if (activeTab === "benchmarks") void refreshBenchmarks();
}, 3000);
document.addEventListener("visibilitychange", () => {
  if (document.hidden) return;
  if (!backendSseConnected) {
    void refresh();
    void refreshLogs();
    if (activeTab === "recursos") void refreshResources();
    if (activeTab === "orquestrador") void refreshOrchestrator();
  }
  if (activeTab === "vision" && visionStreamState !== "open") void refreshVision();
  if (activeTab === "benchmarks") void refreshBenchmarks();
});
function handleHashRoute() {
  const raw = location.hash.slice(1);
  if (raw.startsWith("chat=")) {
    const chatId = decodeURIComponent(raw.slice(5));
    selectTab("perfis", false);
    if (chatId) openLiveChat(chatId);
    return;
  }
  selectTab(raw || "visao");
}

window.addEventListener("hashchange", handleHashRoute);
handleHashRoute();
fetch("/v1/models").then(response => response.json()).then(response => {
  catalog = response.data;
  renderModels();
}).catch(() => { $("models").textContent = "Não foi possível consultar os modelos."; });

/* ------------------------------------------------------------------ *
 * Visualizador de chat ao vivo fixado por conversa (`chatId`)
 * ------------------------------------------------------------------ */

const chatDialog = $("chat-dialog");
const chatFeed = $("chat-feed");
let activeChatId = null;
let activeChatSource = null;
let chatAutoScroll = true;
let chatLive = null;

function closeLiveChatStream() {
  if (activeChatSource) {
    activeChatSource.close();
    activeChatSource = null;
  }
  if (chatLive?.rafId) {
    cancelAnimationFrame(chatLive.rafId);
    chatLive.rafId = 0;
  }
}

function updateChatStatusHeader(meta) {
  const statusMap = {
    running: ["Gerando ao vivo…", "busy", true],
    completed: ["Concluído", "ready", false],
    failed: ["Falhou", "error", false],
    cancelled: ["Cancelado", "waiting", false],
  };
  const [label, tone, live] = statusMap[meta.status] ?? [meta.status, "muted", false];
  $("chat-dialog-title").textContent = meta.account + " · " + meta.model;
  $("chat-dialog-badges").replaceChildren(
    statusBadge(meta.transport === "nvidia-api" ? "API NVIDIA" : "Playground", meta.transport === "nvidia-api" ? "api" : "muted"),
    statusBadge(label, tone, live),
  );
  const footInfo = meta.error
    ? "Erro: " + meta.error
    : meta.status === "running"
      ? "Recebendo tokens em tempo real…"
      : "Conversa finalizada" + (meta.finish_reason ? " (" + meta.finish_reason + ")" : "") + (meta.duration_ms ? " · " + duration(meta.duration_ms) : "");
  $("chat-foot-info").textContent = footInfo;
  if (meta.usage && (meta.usage.prompt_tokens != null || meta.usage.completion_tokens != null)) {
    $("chat-foot-usage").textContent = number.format(meta.usage.prompt_tokens ?? 0) + " entrada · " + number.format(meta.usage.completion_tokens ?? 0) + " saída";
  } else {
    $("chat-foot-usage").textContent = "";
  }
}

function scrollChatToBottom() {
  if (!chatAutoScroll) return;
  chatFeed.scrollTop = chatFeed.scrollHeight;
}

function renderToolCallCard(tc) {
  const card = node("details", undefined, "chat-tool-card");
  const summary = node("summary", "Tool: " + (tc.name || "função"));
  const pre = node("pre", tc.arguments || "{}");
  card.append(summary, pre);
  return card;
}

function renderHistoryMessage(msg) {
  if (msg.role === "system" || msg.role === "tool") {
    const fold = node("details", undefined, "chat-fold chat-role-" + msg.role);
    const label = msg.role === "system" ? "Prompt de sistema" : "Resultado da ferramenta";
    const summary = node("summary", label + " (" + number.format(msg.content.length) + " chars" + (msg.truncated ? ", truncado" : "") + ")");
    const body = node("pre", msg.content || "(vazio)", "chat-text");
    fold.append(summary, body);
    return fold;
  }
  const article = node("article", undefined, "chat-msg chat-role-" + msg.role);
  const head = node("div", undefined, "chat-msg-head");
  head.append(node("strong", msg.role === "user" ? "Usuário" : "Assistente"));
  if (msg.truncated) head.append(node("small", "truncado de " + number.format(msg.original_length || msg.content.length) + " chars"));
  article.append(head);
  if (msg.content) article.append(node("div", msg.content, "chat-text"));
  if (Array.isArray(msg.tool_calls) && msg.tool_calls.length) {
    const tools = node("div", undefined, "chat-tools-list");
    for (const tc of msg.tool_calls) tools.append(renderToolCallCard(tc));
    article.append(tools);
  }
  return article;
}

function createLiveTurn(assistant, isRunning) {
  const article = node("article", undefined, "chat-msg chat-role-assistant is-live-turn");
  const head = node("div", undefined, "chat-msg-head");
  head.append(node("strong", "Assistente (resposta atual)"));
  const cursor = node("span", isRunning ? "gerando" : "", "chat-cursor");
  cursor.hidden = !isRunning;
  head.append(cursor);

  const reasoningDetails = node("details", undefined, "chat-reasoning");
  reasoningDetails.open = true;
  reasoningDetails.hidden = !assistant.reasoning;
  reasoningDetails.append(node("summary", "Raciocínio"));
  const reasoningBody = node("pre", assistant.reasoning || "", "chat-text");
  reasoningDetails.append(reasoningBody);

  const contentBody = node("div", assistant.content || "", "chat-text");
  const refusalBody = node("div", assistant.refusal || "", "chat-text chat-refusal");
  refusalBody.hidden = !assistant.refusal;

  const toolsWrap = node("div", undefined, "chat-tools-list");
  const toolNodes = new Map();
  for (const tc of assistant.tool_calls ?? []) {
    const card = renderToolCallCard(tc);
    toolNodes.set(tc.index, { card, summary: card.firstChild, pre: card.lastChild, name: tc.name || "", args: tc.arguments || "" });
    toolsWrap.append(card);
  }

  article.append(head, reasoningDetails, contentBody, refusalBody, toolsWrap);
  return {
    article,
    cursor,
    reasoningDetails,
    reasoningBody,
    contentBody,
    refusalBody,
    toolsWrap,
    toolNodes,
    pendingContent: "",
    pendingReasoning: "",
    pendingRefusal: "",
    pendingTools: [],
    rafId: 0,
  };
}

function flushChatDeltas() {
  if (!chatLive) return;
  chatLive.rafId = 0;
  if (chatLive.pendingReasoning) {
    chatLive.reasoningDetails.hidden = false;
    chatLive.reasoningBody.append(document.createTextNode(chatLive.pendingReasoning));
    chatLive.pendingReasoning = "";
  }
  if (chatLive.pendingContent) {
    chatLive.contentBody.append(document.createTextNode(chatLive.pendingContent));
    chatLive.pendingContent = "";
  }
  if (chatLive.pendingRefusal) {
    chatLive.refusalBody.hidden = false;
    chatLive.refusalBody.append(document.createTextNode(chatLive.pendingRefusal));
    chatLive.pendingRefusal = "";
  }
  if (chatLive.pendingTools.length) {
    for (const delta of chatLive.pendingTools) {
      let entry = chatLive.toolNodes.get(delta.index);
      if (!entry) {
        const card = node("details", undefined, "chat-tool-card");
        const summary = node("summary", "Tool: ");
        const pre = node("pre", "");
        card.append(summary, pre);
        entry = { card, summary, pre, name: "", args: "" };
        chatLive.toolNodes.set(delta.index, entry);
        chatLive.toolsWrap.append(card);
      }
      if (delta.name_delta) {
        entry.name += delta.name_delta;
        entry.summary.textContent = "Tool: " + entry.name;
      }
      if (delta.arguments_delta) {
        entry.args += delta.arguments_delta;
        entry.pre.textContent = entry.args;
      }
    }
    chatLive.pendingTools.length = 0;
  }
  scrollChatToBottom();
}

function openLiveChat(chatId) {
  if (!chatId) return;
  closeLiveChatStream();
  activeChatId = chatId;
  chatAutoScroll = true;
  $("chat-autoscroll").setAttribute("aria-pressed", "true");
  $("chat-open-tab").href = "#chat=" + encodeURIComponent(chatId);
  $("chat-dialog-title").textContent = "Carregando conversa…";
  $("chat-dialog-badges").replaceChildren();
  $("chat-foot-info").textContent = "Conectando ao stream…";
  $("chat-foot-usage").textContent = "";
  chatFeed.replaceChildren(node("p", "Carregando histórico da conversa…", "empty"));
  if (!chatDialog.open) chatDialog.showModal();

  const source = new EventSource("/dashboard/chats/" + encodeURIComponent(chatId) + "/stream");
  activeChatSource = source;
  let currentMeta = null;

  source.addEventListener("snapshot", event => {
    if (activeChatId !== chatId) return;
    const snap = JSON.parse(event.data);
    currentMeta = snap;
    updateChatStatusHeader(snap);
    const nodes = snap.messages.map(renderHistoryMessage);
    chatLive = createLiveTurn(snap.assistant, snap.status === "running");
    nodes.push(chatLive.article);
    chatFeed.replaceChildren(...nodes);
    scrollChatToBottom();
    if (snap.status !== "running") closeLiveChatStream();
  });

  source.addEventListener("delta", event => {
    if (activeChatId !== chatId || !chatLive) return;
    const data = JSON.parse(event.data);
    if (currentMeta && (data.account !== currentMeta.account || data.transport !== currentMeta.transport)) {
      currentMeta.account = data.account;
      currentMeta.transport = data.transport;
      updateChatStatusHeader(currentMeta);
    }
    if (data.reasoning_delta) chatLive.pendingReasoning += data.reasoning_delta;
    if (data.content_delta) chatLive.pendingContent += data.content_delta;
    if (data.refusal_delta) chatLive.pendingRefusal += data.refusal_delta;
    if (Array.isArray(data.tool_call_deltas)) chatLive.pendingTools.push(...data.tool_call_deltas);
    if (data.usage && currentMeta) {
      currentMeta.usage = data.usage;
      updateChatStatusHeader(currentMeta);
    }
    if (!chatLive.rafId) {
      chatLive.rafId = requestAnimationFrame(flushChatDeltas);
    }
  });

  source.addEventListener("reset", event => {
    if (activeChatId !== chatId || !chatLive) return;
    const data = JSON.parse(event.data);
    chatLive.pendingContent = "";
    chatLive.pendingReasoning = "";
    chatLive.pendingRefusal = "";
    chatLive.pendingTools.length = 0;
    chatLive.reasoningBody.textContent = "";
    chatLive.reasoningDetails.hidden = true;
    chatLive.contentBody.textContent = "";
    chatLive.refusalBody.textContent = "";
    chatLive.refusalBody.hidden = true;
    chatLive.toolNodes.clear();
    chatLive.toolsWrap.replaceChildren();
    if (currentMeta) {
      currentMeta.account = data.account;
      currentMeta.transport = data.transport;
      updateChatStatusHeader(currentMeta);
    }
  });

  source.addEventListener("done", event => {
    if (activeChatId !== chatId) return;
    const data = JSON.parse(event.data);
    if (chatLive) {
      flushChatDeltas();
      chatLive.cursor.hidden = true;
    }
    if (data.snapshot) {
      currentMeta = data.snapshot;
      updateChatStatusHeader(data.snapshot);
    }
    closeLiveChatStream();
  });

  source.onerror = () => {
    if (activeChatId !== chatId) return;
    if (!currentMeta) {
      chatFeed.replaceChildren(node("p", "Conversa não encontrada ou já expirada da memória recente.", "empty"));
      $("chat-dialog-title").textContent = "Conversa indisponível";
      $("chat-foot-info").textContent = "Sem stream ativo.";
      closeLiveChatStream();
    }
  };
}

chatFeed.addEventListener("scroll", () => {
  const dist = chatFeed.scrollHeight - chatFeed.scrollTop - chatFeed.clientHeight;
  if (dist > 48 && chatAutoScroll) {
    chatAutoScroll = false;
    $("chat-autoscroll").setAttribute("aria-pressed", "false");
  }
});

$("chat-autoscroll").addEventListener("click", () => {
  chatAutoScroll = !chatAutoScroll;
  $("chat-autoscroll").setAttribute("aria-pressed", String(chatAutoScroll));
  if (chatAutoScroll) scrollChatToBottom();
});

$("chat-close").addEventListener("click", () => chatDialog.close());
chatDialog.addEventListener("close", () => {
  closeLiveChatStream();
  activeChatId = null;
  chatLive = null;
  if (location.hash.startsWith("#chat=")) {
    history.replaceState(null, "", "#" + activeTab);
  }
});

/* ------------------------------------------------------------------ *
 * Orquestrador
 * ------------------------------------------------------------------ */

const orchStrategyLabels = {
  balanced: "Equilibrado",
  fastest: "Mais rápido",
  reliable: "Máxima acertividade",
};

const orchReasonLabels = {
  balanced: "Equilibrado",
  fastest: "Mais rápido",
  reliable: "Acertividade",
  waiter: "Garçom",
  benchmark: "Sonda de bench",
  recovery: "Recuperação",
  failover: "Failover",
  fallback_open: "Reserva (circuito)",
};

const waiterTaskLabels = {
  planning: "Planning",
  coding: "Coding",
  extreme: "Extreme",
};

const waiterTierMeta = [
  { key: "planning", label: "Planning", desc: "Planejamento, perguntas, arquitetura e análise." },
  { key: "coding", label: "Coding", desc: "Edição de código, diffs, ferramentas e debug." },
  { key: "extreme", label: "Extreme", desc: "Contexto longo, loop de erros ou alta complexidade." },
];

function waiterTaskBadge(taskKind) {
  const normalized = String(taskKind || "").toLowerCase();
  const label = waiterTaskLabels[normalized] ?? taskKind;
  const badge = node("span", label, "task-badge");
  if (normalized === "planning" || normalized === "coding" || normalized === "extreme") {
    badge.dataset.task = normalized;
  }
  return badge;
}

function createSwitchControl(id, labelText, ariaLabel) {
  const btn = node("button", undefined, "orch-switch");
  btn.type = "button";
  if (id) btn.id = id;
  btn.setAttribute("role", "switch");
  btn.setAttribute("aria-checked", "false");
  btn.setAttribute("aria-label", ariaLabel);
  const track = node("span", undefined, "orch-switch-track");
  track.append(node("span", undefined, "orch-switch-thumb"));
  btn.append(track, node("span", labelText, "orch-switch-label"));
  return btn;
}

function ensureWaiterPanel() {
  if ($("orch-waiter-panel")) return;
  const hostPanel = $("panel-orquestrador");
  const anchor = hostPanel?.querySelector(".orchestrator-grid");
  if (!hostPanel || !anchor) return;

  const section = node("section", undefined, "panel");
  section.id = "orch-waiter-panel";
  section.setAttribute("aria-labelledby", "orch-waiter-title");

  const head = node("div", undefined, "section-head");
  const titleWrap = node("div");
  const title = node("h2", "Garçom inteligente");
  title.id = "orch-waiter-title";
  titleWrap.append(title, node("p", "Classifica cada pedido em Planning, Coding ou Extreme e roteia para os modelos do tier."));

  const headActions = node("div", undefined, "waiter-head-actions");
  const waiterSwitch = createSwitchControl("orch-waiter-switch", "Garçom ativo", "Ativar ou desativar Garçom inteligente");
  waiterSwitch.addEventListener("click", () => {
    const next = !(current.orchestrator?.config?.waiterEnabled !== false);
    void postWaiter({ waiterEnabled: next }, next ? "Garçom inteligente ativado." : "Garçom inteligente desativado.", false);
  });
  headActions.append(waiterSwitch);
  head.append(titleWrap, headActions);

  const form = node("form", undefined, "orch-waiter-form");
  form.id = "orch-waiter-form";

  const tiersGrid = node("div", undefined, "waiter-tiers-grid");
  tiersGrid.id = "orch-waiter-tiers";

  const settingsRow = node("div", undefined, "waiter-settings-row");
  const thresholdLabel = node("label", "Limite de contexto Extreme (chars)", "waiter-threshold-field");
  const thresholdInput = node("input");
  thresholdInput.type = "number";
  thresholdInput.name = "extremeContextChars";
  thresholdInput.min = "1000";
  thresholdInput.max = "2000000";
  thresholdInput.step = "1000";
  thresholdInput.required = true;
  thresholdLabel.append(thresholdInput);

  const escalateSwitch = createSwitchControl(
    "orch-waiter-escalate-switch",
    "Escalar em erro repetido",
    "Escalar automaticamente para Extreme após erros repetidos",
  );
  escalateSwitch.addEventListener("click", () => {
    const next = !waiterDraft.autoEscalateOnError;
    waiterDraft.autoEscalateOnError = next;
    updateSwitch(escalateSwitch, next, next ? "Escalar em erro repetido" : "Sem escalonamento em erro");
    void postWaiter(
      { autoEscalateOnError: next },
      next ? "Escalonamento automático em erro ativado." : "Escalonamento automático em erro desativado.",
      false,
    );
  });
  settingsRow.append(thresholdLabel, escalateSwitch);

  const actions = node("div", undefined, "orch-params-actions");
  const submitBtn = node("button", "Salvar Garçom", "button primary");
  submitBtn.type = "submit";
  submitBtn.id = "orch-save-waiter";
  const statusEl = node("span", "", "panel-note");
  statusEl.id = "orch-waiter-status";
  statusEl.setAttribute("role", "status");
  actions.append(submitBtn, statusEl);

  form.addEventListener("input", () => {
    waiterEditing = true;
    statusEl.textContent = "Alterações pendentes.";
  });

  form.addEventListener("submit", async event => {
    event.preventDefault();
    const extremeChars = Number(form.elements.extremeContextChars.value);
    if (!Number.isSafeInteger(extremeChars) || extremeChars < 1000 || extremeChars > 2_000_000) {
      statusEl.textContent = "Limite de contexto Extreme deve ficar entre 1.000 e 2.000.000 chars.";
      return;
    }
    for (const tier of waiterTierMeta) {
      if (!waiterDraft.routing[tier.key]?.length) {
        statusEl.textContent = "Selecione pelo menos 1 modelo em " + tier.label + ".";
        return;
      }
    }
    await postWaiter({
      waiterEnabled: current.orchestrator?.config?.waiterEnabled !== false,
      autoEscalateOnError: Boolean(waiterDraft.autoEscalateOnError),
      extremeContextChars: extremeChars,
      waiterRouting: {
        planning: [...waiterDraft.routing.planning],
        coding: [...waiterDraft.routing.coding],
        extreme: [...waiterDraft.routing.extreme],
      },
    }, "Configuração do Garçom inteligente salva.", true);
  });

  form.append(tiersGrid, settingsRow, actions);
  section.append(head, form);
  hostPanel.insertBefore(section, anchor);
}

function renderWaiterTiers(models) {
  const tiersEl = $("orch-waiter-tiers");
  if (!tiersEl) return;
  const focusedChip = tiersEl.contains(document.activeElement)
    ? document.activeElement?.dataset?.waiterChip : undefined;
  const knownModels = (models ?? []).map(item => ({ model: item.model, available: item.available }));

  const cards = waiterTierMeta.map(tier => {
    const selected = waiterDraft.routing[tier.key] ?? [];
    const card = node("div", undefined, "waiter-tier-card");
    const head = node("div", undefined, "waiter-tier-head");
    head.append(
      waiterTaskBadge(tier.key),
      node("span", number.format(selected.length) + (selected.length === 1 ? " modelo" : " modelos"), "waiter-tier-count"),
    );
    const chipsWrap = node("div", undefined, "waiter-tier-models");
    const extraModels = selected
      .filter(name => !knownModels.some(item => item.model === name))
      .map(name => ({ model: name, available: true }));
    for (const item of [...knownModels, ...extraModels]) {
      const isSelected = selected.includes(item.model);
      const chip = node("button", undefined, "waiter-model-chip" + (!item.available ? " is-unavailable" : ""));
      chip.type = "button";
      chip.setAttribute("aria-pressed", String(isSelected));
      chip.setAttribute("aria-label", tier.label + ": " + item.model);
      chip.dataset.waiterChip = tier.key + ":" + item.model;
      const dot = node("span", undefined, "waiter-chip-dot");
      dot.setAttribute("aria-hidden", "true");
      chip.append(dot, node("span", item.model));
      chip.addEventListener("click", () => {
        const list = waiterDraft.routing[tier.key] ?? [];
        if (list.includes(item.model)) {
          if (list.length <= 1) {
            const msg = "Mantenha pelo menos 1 modelo em " + tier.label + ".";
            $("orch-waiter-status").textContent = msg;
            inform(msg);
            return;
          }
          waiterDraft.routing[tier.key] = list.filter(name => name !== item.model);
        } else {
          waiterDraft.routing[tier.key] = [...list, item.model];
        }
        waiterEditing = true;
        $("orch-waiter-status").textContent = "Alterações pendentes.";
        renderWaiterTiers(models);
      });
      chipsWrap.append(chip);
    }
    card.append(head, node("p", tier.desc, "waiter-tier-desc"), chipsWrap);
    return card;
  });

  tiersEl.replaceChildren(...cards);
  if (focusedChip) {
    [...tiersEl.querySelectorAll("[data-waiter-chip]")]
      .find(btn => btn.dataset.waiterChip === focusedChip)
      ?.focus({ preventScroll: true });
  }
}

function renderWaiterPanel(config, models) {
  ensureWaiterPanel();
  const form = $("orch-waiter-form");
  if (!form) return;

  const waiterEnabled = config.waiterEnabled !== false;
  updateSwitch($("orch-waiter-switch"), waiterEnabled, waiterEnabled ? "Garçom ativo" : "Garçom desativado");
  form.classList.toggle("is-disabled", !waiterEnabled);

  const waiterRev = JSON.stringify([
    config.waiterRouting ?? null,
    config.extremeContextChars ?? 48_000,
    config.autoEscalateOnError ?? true,
  ]);
  if (!waiterEditing && !orchSaving && waiterRev !== waiterLoadedConfigRev) {
    waiterLoadedConfigRev = waiterRev;
    const routing = config.waiterRouting ?? {};
    waiterDraft = {
      autoEscalateOnError: config.autoEscalateOnError !== false,
      extremeContextChars: Number(config.extremeContextChars ?? 48_000),
      routing: {
        planning: Array.isArray(routing.planning) ? [...routing.planning] : [],
        coding: Array.isArray(routing.coding) ? [...routing.coding] : [],
        extreme: Array.isArray(routing.extreme) ? [...routing.extreme] : [],
      },
    };
    form.elements.extremeContextChars.value = String(waiterDraft.extremeContextChars);
    updateSwitch(
      $("orch-waiter-escalate-switch"),
      waiterDraft.autoEscalateOnError,
      waiterDraft.autoEscalateOnError ? "Escalar em erro repetido" : "Sem escalonamento em erro",
    );
  }
  renderWaiterTiers(models);
}

const orchFailureLabels = {
  captcha: "Captcha",
  rate_limit: "Rate limit",
  consent: "Aviso pendente",
  auth: "Autenticação",
  client: "Requisição inválida",
  browser: "Navegador",
  stall: "Timeout / Stall",
  server: "Erro upstream",
};

function orchRate(value) {
  return value === null || value === undefined ? "—" : value.toFixed(1).replace(".", ",") + "%";
}

function orchMs(value) {
  if (value === null || value === undefined) return "—";
  return value < 1000 ? number.format(Math.round(value)) + " ms" : (value / 1000).toFixed(2).replace(".", ",") + " s";
}

function renderOrchestrator() {
  const data = current.orchestrator;
  if (!data) return;
  const { config, summary, models, recent, history, benchmark_running } = data;

  $("orch-leader").textContent = summary.leader ?? "Nenhum";
  $("orch-accuracy").textContent = orchRate(summary.effective_accuracy_pct);
  $("orch-ttft").textContent = orchMs(summary.avg_ttft_ms);
  $("orch-failovers").textContent = number.format(summary.failover_saves);
  $("orch-failures").textContent = number.format(summary.total_timeouts) + " / " + number.format(summary.total_failures);

  const benchBtn = $("orch-benchmark");
  if (!orchBenchmarking) {
    benchBtn.disabled = Boolean(benchmark_running) || summary.available_count === 0;
    benchBtn.classList.toggle("loading", Boolean(benchmark_running));
    benchBtn.textContent = benchmark_running ? "Medindo…" : "Executar benchmark";
  }

  for (const btn of document.querySelectorAll("[data-orch-strategy]")) {
    btn.setAttribute("aria-pressed", String(btn.dataset.orchStrategy === config.strategy));
  }

  const configRev = JSON.stringify(config);
  const paramsForm = $("orch-params-form");
  if (!orchEditingParams && !orchSaving && configRev !== orchLoadedConfigRev) {
    orchLoadedConfigRev = configRev;
    paramsForm.elements.responseTimeoutSec.value = Math.max(1, Math.round(config.responseTimeoutMs / 1000));
    paramsForm.elements.stallTimeoutSec.value = Math.max(1, Math.round(config.stallTimeoutMs / 1000));
    paramsForm.elements.benchStaleMin.value = Math.max(0, Math.round(config.benchStaleMs / 60_000));
    paramsForm.elements.exploreEvery.value = config.exploreEvery;
    paramsForm.elements.maxFailovers.value = config.maxFailovers;
    paramsForm.elements.circuitBreakerFailures.value = config.circuitBreakerFailures;
    paramsForm.elements.circuitBreakerCooldownSec.value = Math.max(1, Math.round(config.circuitBreakerCooldownMs / 1000));
  }

  const modelsContainer = $("orch-models");
  const focusedModel = modelsContainer.contains(document.activeElement)
    ? document.activeElement?.dataset?.orchFocusKey : undefined;
  const modelCards = models.map(item => {
    const card = node("article", undefined, "orch-model-row" + (item.leader ? " is-leader" : "") + (!item.enabled ? " is-disabled" : ""));
    const head = node("div", undefined, "orch-model-head");
    const left = node("div", undefined, "orch-model-info");
    left.append(node("strong", item.model, "orch-model-name"));

    const badges = node("div", undefined, "profile-badges");
    if (item.leader) badges.append(statusBadge("Líder #1", "ready", true));
    if (!item.enabled) badges.append(statusBadge("Desativado", "muted"));
    else if (!item.available) badges.append(statusBadge("Indisponível", "error"));
    else if (item.circuit === "open") {
      badges.append(statusBadge("Circuito aberto · " + Math.ceil(item.cooldown_remaining_ms / 1000) + " s", "error"));
    } else if (item.circuit === "half-open") {
      badges.append(statusBadge("Em recuperação", "waiting"));
    } else if (item.needs_bench) {
      badges.append(statusBadge(item.bench_reason === "cold" ? "Sem amostra" : "Precisa bench", "waiting"));
    } else {
      badges.append(statusBadge("Saudável", "ready"));
    }
    left.append(badges);

    const actions = node("div", undefined, "orch-model-controls");
    if (item.circuit !== "closed") {
      const reopen = button("Reabrir circuito", () => void postOrchestrator({ action: "reset_circuit", model: item.model }, "Circuito reaberto para " + item.model + "."));
      reopen.dataset.orchFocusKey = "circuit:" + item.model;
      actions.append(reopen);
    }
    const toggle = node("button", undefined, "orch-switch");
    toggle.type = "button";
    toggle.setAttribute("role", "switch");
    toggle.setAttribute("aria-checked", String(item.enabled));
    toggle.setAttribute("aria-label", (item.enabled ? "Desativar " : "Ativar ") + item.model + " no orquestrador");
    toggle.dataset.orchFocusKey = "switch:" + item.model;
    const track = node("span", undefined, "orch-switch-track");
    const thumb = node("span", undefined, "orch-switch-thumb");
    track.append(thumb);
    toggle.append(track, node("span", item.enabled ? "No pool" : "Fora", "orch-switch-label"));
    toggle.addEventListener("click", () => {
      const nextModels = item.enabled
        ? config.models.filter(name => name !== item.model)
        : [...config.models, item.model];
      if (!nextModels.length) {
        inform("Mantenha pelo menos um modelo ativo no orquestrador.");
        return;
      }
      void postOrchestrator({ action: "configure", config: { models: nextModels } },
        item.enabled ? item.model + " removido do orquestrador." : item.model + " incluído no orquestrador.");
    });
    actions.append(toggle);
    head.append(left, actions);

    const meta = node("div", undefined, "orch-model-meta");
    const tpsText = item.tokens_per_sec_ewma !== null ? item.tokens_per_sec_ewma.toFixed(1).replace(".", ",") + " tok/s" : "—";
    meta.textContent = "Pontos " + item.score.toFixed(1).replace(".", ",")
      + " · Acertividade " + orchRate(item.success_rate)
      + " · TTFT " + orchMs(item.ttft_ewma_ms)
      + " · " + tpsText
      + " · " + number.format(item.samples) + " amostras";
    card.append(head, meta);
    return card;
  });
  modelsContainer.replaceChildren(...modelCards);
  if (focusedModel) {
    [...modelsContainer.querySelectorAll("button")].find(btn => btn.dataset.orchFocusKey === focusedModel)?.focus({ preventScroll: true });
  }

  renderWaiterPanel(config, models);

  const rankRows = models
    .map(item => {
      let value = item.score;
      let display = item.score.toFixed(1).replace(".", ",") + " pts";
      if (orchRankMode === "accuracy") {
        value = item.success_rate ?? 0;
        display = orchRate(item.success_rate);
      } else if (orchRankMode === "ttft") {
        value = item.ttft_ewma_ms ?? 0;
        display = orchMs(item.ttft_ewma_ms);
      } else if (orchRankMode === "tps") {
        value = item.tokens_per_sec_ewma ?? 0;
        display = item.tokens_per_sec_ewma !== null ? item.tokens_per_sec_ewma.toFixed(1).replace(".", ",") + " tok/s" : "—";
      }
      return {
        key: item.model,
        label: item.model + (item.leader ? " ★" : ""),
        value,
        display,
        hint: "Confiabilidade " + item.reliability_score + "% · Velocidade " + item.speed_score + "% · " + number.format(item.samples) + " amostras",
        tone: item.leader ? "model" : item.enabled ? "tool" : "mcp",
        raw: item,
      };
    })
    .sort((a, b) => {
      if (orchRankMode === "ttft") {
        const av = a.raw.ttft_ewma_ms ?? Infinity;
        const bv = b.raw.ttft_ewma_ms ?? Infinity;
        return av - bv;
      }
      return b.value - a.value;
    });
  rankBars($("orch-rank-chart"), rankRows, { empty: "Nenhum modelo cadastrado." });

  const timedHistory = history.filter(point => point.ttft_ms !== null);
  const seriesModels = models.map(item => item.model);
  if (timedHistory.length) {
    // Interpola série com o último TTFT conhecido por modelo para facilitar comparação contínua.
    const latestByModel = new Map();
    const continuousPoints = timedHistory.slice(-40).map((point, idx) => {
      latestByModel.set(point.model, point.ttft_ms);
      return {
        at: idx + ":" + point.at,
        label: clock.format(new Date(point.at)),
        values: seriesModels.map(modelName => latestByModel.get(modelName) ?? point.ttft_ms ?? 0),
      };
    });
    timeSeries($("orch-latency-chart"), continuousPoints, {
      title: "TTFT recente por modelo (ms)",
      format: value => orchMs(value),
      series: seriesModels.map(modelName => {
        const currentModel = models.find(item => item.model === modelName);
        return { key: modelName, label: modelName, current: orchMs(currentModel?.ttft_ewma_ms ?? null) };
      }),
    });
  } else {
    timeSeries($("orch-latency-chart"), [], { empty: "Execute um benchmark ou envie requisições via orchestrator." });
  }

  $("orch-models-table").querySelector("tbody").replaceChildren(...models.map(item => {
    const tr = node("tr");
    tr.append(node("th", item.model, "cell-name"));
    const circuitTd = node("td");
    const circuitLabel = item.circuit === "open"
      ? "Aberto (" + Math.ceil(item.cooldown_remaining_ms / 1000) + " s)"
      : item.circuit === "half-open" ? "Meio-aberto" : "Fechado";
    circuitTd.append(statusBadge(circuitLabel, item.circuit === "open" ? "error" : item.circuit === "half-open" ? "waiting" : "ready"));
    tr.append(circuitTd);
    tr.append(node("td", item.score.toFixed(1).replace(".", ",")));
    tr.append(node("td", orchRate(item.success_rate)));
    tr.append(node("td", orchMs(item.ttft_ewma_ms) + " / " + orchMs(item.ttft_p50_ms) + " / " + orchMs(item.ttft_p95_ms)));
    tr.append(node("td", item.tokens_per_sec_ewma !== null ? item.tokens_per_sec_ewma.toFixed(1).replace(".", ",") + " tok/s" : "—"));
    tr.append(node("td", orchMs(item.duration_ewma_ms)));
    tr.append(node("td", number.format(item.samples) + " (" + number.format(item.successes) + " / " + number.format(item.timeouts) + " / " + number.format(item.failures - item.timeouts) + ")"));
    tr.append(node("td", item.last_measured_at ? clock.format(new Date(item.last_measured_at)) : "—"));
    return tr;
  }));

  $("orch-recent-table").querySelector("tbody").replaceChildren(...(recent.length ? recent.slice(0, 80).map(entry => {
    const tr = node("tr");
    const timeTd = node("td");
    const timeEl = node("time", clock.format(new Date(entry.at)));
    timeEl.dateTime = entry.at;
    timeTd.append(timeEl);
    tr.append(timeTd);
    tr.append(node("td", { orchestrator: "Orquestrador", benchmark: "Benchmark", direct: "Direta" }[entry.source] ?? entry.source));
    tr.append(node("th", entry.model, "cell-name"));
    const reasonTd = node("td");
    const reasonText = entry.failover_from
      ? "Failover de " + entry.failover_from
      : orchReasonLabels[entry.decision_reason] ?? entry.decision_reason ?? "—";
    if (entry.task_kind) {
      const wrap = node("span", undefined, "orch-reason-cell");
      wrap.append(waiterTaskBadge(entry.task_kind), node("span", reasonText));
      reasonTd.append(wrap);
    } else {
      reasonTd.textContent = reasonText;
    }
    tr.append(reasonTd);
    const statusTd = node("td");
    statusTd.append(entry.ok
      ? statusBadge("OK", "ready")
      : statusBadge(entry.timed_out ? "Timeout" : (orchFailureLabels[entry.failure_kind] ?? "Falha"), "error"));
    tr.append(statusTd);
    tr.append(node("td", orchMs(entry.ttft_ms)));
    tr.append(node("td", duration(entry.duration_ms)));
    tr.append(node("td", entry.tokens_per_sec !== null ? entry.tokens_per_sec.toFixed(1).replace(".", ",") + " tok/s" : "—"));
    return tr;
  }) : [emptyRow(8, "Nenhuma decisão ou medição registrada.")]));
}

async function refreshOrchestrator() {
  if (document.hidden) return;
  try {
    const response = await fetch("/dashboard/orchestrator", { signal: AbortSignal.timeout(5000) });
    if (!response.ok) throw Error();
    applyOrchestratorPayload(await response.json());
  } catch {
    // Mantém o último snapshot em tela se a consulta falhar momentaneamente.
  }
}

async function sendOrchestratorAction(payload, signal) {
  const post = (path, body) => fetch(path, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(body),
    ...(signal ? { signal } : {}),
  });
  let response = await post("/dashboard/orchestrator", payload);
  // Supervisores antigos conhecem a rota de contas, mas ainda não liberam /dashboard/orchestrator.
  if (response.status === 403) {
    await response.body?.cancel();
    response = await post("/dashboard/accounts", { action: "orchestrator", payload });
  }
  const result = await response.json();
  if (!response.ok) {
    const msg = result.error?.message || "Falha ao atualizar o orquestrador.";
    if (response.status === 400 && msg === "Informe uma conta válida.") {
      throw Error("O núcleo do Novidia Backend está desatualizado. Use Reiniciar → Reiniciar proxy + dashboard.");
    }
    throw Error(msg);
  }
  return result;
}

async function saveOrchestratorAction(payload, statusEl, successMessage, onApplied) {
  orchSaving = true;
  if (statusEl) statusEl.textContent = "Aplicando…";
  try {
    const result = await sendOrchestratorAction(payload, AbortSignal.timeout(5000));
    current.orchestrator = result.orchestrator;
    onApplied?.();
    orchSaving = false;
    renderOrchestrator();
    if (statusEl) statusEl.textContent = successMessage || "Salvo.";
    if (successMessage) inform(successMessage);
  } catch (error) {
    const msg = error.message || "Falha ao atualizar o orquestrador.";
    if (statusEl) statusEl.textContent = msg;
    inform(msg);
  } finally {
    orchSaving = false;
  }
}

async function postOrchestrator(payload, successMessage) {
  await saveOrchestratorAction(payload, $("orch-params-status"), successMessage, () => {
    orchEditingParams = false;
  });
}

async function postWaiter(configPatch, successMessage, clearEditing) {
  await saveOrchestratorAction({ action: "configure", config: configPatch }, $("orch-waiter-status"), successMessage, () => {
    if (clearEditing) {
      waiterEditing = false;
      waiterLoadedConfigRev = "";
    }
  });
}

$("orch-params-form").addEventListener("input", () => {
  orchEditingParams = true;
  $("orch-params-status").textContent = "Alterações pendentes.";
});

$("orch-params-form").addEventListener("submit", async event => {
  event.preventDefault();
  const el = $("orch-params-form").elements;
  await postOrchestrator({
    action: "configure",
    config: {
      responseTimeoutMs: Number(el.responseTimeoutSec.value) * 1000,
      stallTimeoutMs: Number(el.stallTimeoutSec.value) * 1000,
      benchStaleMs: Number(el.benchStaleMin.value) * 60_000,
      exploreEvery: Number(el.exploreEvery.value),
      maxFailovers: Number(el.maxFailovers.value),
      circuitBreakerFailures: Number(el.circuitBreakerFailures.value),
      circuitBreakerCooldownMs: Number(el.circuitBreakerCooldownSec.value) * 1000,
    },
  }, "Parâmetros do orquestrador salvos.");
});

for (const btn of document.querySelectorAll("[data-orch-strategy]")) {
  btn.addEventListener("click", () => {
    const strategy = btn.dataset.orchStrategy;
    void postOrchestrator({ action: "configure", config: { strategy } },
      "Estratégia alterada para " + (orchStrategyLabels[strategy] ?? strategy) + ".");
  });
}

for (const btn of document.querySelectorAll("[data-orch-rank]")) {
  btn.addEventListener("click", () => {
    orchRankMode = btn.dataset.orchRank;
    for (const item of document.querySelectorAll("[data-orch-rank]")) {
      item.setAttribute("aria-pressed", String(item === btn));
    }
    renderOrchestrator();
  });
}

$("orch-benchmark").addEventListener("click", async () => {
  if (orchBenchmarking) return;
  orchBenchmarking = true;
  const btn = $("orch-benchmark");
  btn.disabled = true;
  btn.classList.add("loading");
  btn.textContent = "Medindo modelos…";
  notice.pending("orch-bench", "Executando benchmark nos modelos do orquestrador…");
  try {
    const result = await sendOrchestratorAction({ action: "benchmark" });
    current.orchestrator = result.orchestrator;
    renderOrchestrator();
    const okCount = (result.results ?? []).filter(item => item.ok).length;
    inform("Benchmark concluído: " + okCount + " de " + (result.results?.length ?? 0) + " modelos responderam.");
  } catch (error) {
    inform(error.message || "Falha ao executar benchmark.");
  } finally {
    notice.clear("orch-bench");
    orchBenchmarking = false;
    btn.disabled = false;
    btn.classList.remove("loading");
    btn.textContent = "Executar benchmark";
  }
});

$("orch-reset").addEventListener("click", () => {
  void postOrchestrator({ action: "reset_metrics" }, "Métricas do orquestrador zeradas.");
});

$("orch-copy").addEventListener("click", async () => {
  try { await navigator.clipboard.writeText("orchestrator"); inform("ID orchestrator copiado."); }
  catch { inform("orchestrator"); }
});

/* ------------------------------------------------------------------ *
 * Benchmarks e tempos por fase
 * ------------------------------------------------------------------ */

const benchStageTone = {
  queue_ms: "queue",
  page_prep_ms: "prep",
  submit_ms: "submit",
  dispatch_ms: "dispatch",
  upstream_wait_ms: "upstream",
  stream_ms: "stream",
};

const benchStageOrder = ["queue_ms", "page_prep_ms", "submit_ms", "dispatch_ms", "upstream_wait_ms", "stream_ms"];

const benchModeLabels = {
  recycled: "Reciclada",
  warm: "Quente",
  cold: "Fria",
  api: "API HTTP",
};

const benchSourceLabels = {
  orchestrator: "Orquestrador",
  benchmark: "Benchmark",
  direct: "Direta",
};

const benchTransportLabels = {
  playground: "Playground",
  "nvidia-api": "API NVIDIA",
};

function benchTps(value) {
  return value === null || value === undefined ? "—" : value.toFixed(1).replace(".", ",") + " tok/s";
}

function syncBenchmarkPickers(filters) {
  if (!filters) return;
  const rev = JSON.stringify(filters);
  if (rev === benchFiltersRevision) return;
  benchFiltersRevision = rev;
  benchLoading = true;
  try {
    const modelItems = (filters.models ?? []).map(name => ({ value: name, label: name }));
    benchModelPicker.setOptions([{ value: "", label: "Todos os modelos" }, ...modelItems]);
  } finally {
    benchLoading = false;
  }
}

function benchmarkQueryString() {
  const params = new URLSearchParams();
  if (benchModelPicker.value) params.set("model", benchModelPicker.value);
  if (benchTransportPicker.value) params.set("transport", benchTransportPicker.value);
  if (benchModePicker.value) params.set("page_mode", benchModePicker.value);
  const query = params.toString();
  return query ? "?" + query : "";
}

function renderBenchmarks() {
  const data = current.benchmarks;
  if (!data) return;
  syncBenchmarkPickers(data.filters);

  const { summary, stages, by_page_mode, by_account, by_model, recent, benchmark_running } = data;
  $("bench-samples").textContent = number.format(summary.samples);
  $("bench-success").textContent = summary.samples
    ? orchRate(summary.success_rate) + " (" + number.format(summary.ok_count) + "/" + number.format(summary.samples) + ")"
    : "—";
  $("bench-p50-p95").textContent = orchMs(summary.p50_total_ms) + " / " + orchMs(summary.p95_total_ms);
  $("bench-ttft").textContent = orchMs(summary.avg_ttft_ms);
  $("bench-tps").textContent = benchTps(summary.avg_tokens_per_sec);

  const runBtn = $("bench-run");
  if (!benchRunning) {
    runBtn.disabled = Boolean(benchmark_running);
    runBtn.classList.toggle("loading", Boolean(benchmark_running));
    runBtn.textContent = benchmark_running ? "Executando…" : "Rodar benchmark";
  }

  const stageMap = new Map((stages ?? []).map(item => [item.key, item]));
  const barSegments = benchStageOrder
    .map(key => {
      const stage = stageMap.get(key);
      if (!stage || stage.avg_ms === null || stage.avg_ms <= 0) return null;
      return {
        key,
        tone: benchStageTone[key],
        label: stage.label,
        value: Math.round(stage.avg_ms),
      };
    })
    .filter(Boolean);
  segmentedBar($("bench-stages-bar"), barSegments, {
    empty: "Envie requisições ou rode um benchmark para decompor cada fase.",
    formatValue: value => orchMs(value),
  });

  $("bench-stages-table").querySelector("tbody").replaceChildren(...((stages ?? []).length ? stages.map(stage => {
    const tr = node("tr");
    tr.append(node("th", stage.label));
    tr.append(node("td", number.format(stage.count)));
    tr.append(node("td", orchMs(stage.avg_ms)));
    tr.append(node("td", orchMs(stage.p50_ms)));
    tr.append(node("td", orchMs(stage.p95_ms)));
    tr.append(node("td", orchMs(stage.min_ms) + " / " + orchMs(stage.max_ms)));
    return tr;
  }) : [emptyRow(6, "Sem medições registradas.")]));

  const chrono = (recent ?? []).filter(entry => entry.total_ms !== null).slice(0, 40).reverse();
  if (chrono.length) {
    const points = chrono.map((entry, idx) => ({
      at: String(entry.id ?? idx),
      label: clock.format(new Date(entry.at)) + " · " + entry.model,
      values: [
        entry.total_ms ?? 0,
        entry.first_byte_ms ?? 0,
        entry.upstream_wait_ms ?? 0,
      ],
    }));
    const last = chrono[chrono.length - 1];
    timeSeries($("bench-trend-chart"), points, {
      title: "Últimas requisições (ms)",
      format: value => orchMs(value),
      series: [
        { key: "total", label: "Total", current: orchMs(last?.total_ms ?? null) },
        { key: "ttft", label: "1º byte (TTFT)", current: orchMs(last?.first_byte_ms ?? null) },
        { key: "upstream", label: "Upstream", current: orchMs(last?.upstream_wait_ms ?? null) },
      ],
    });
  } else {
    timeSeries($("bench-trend-chart"), [], { empty: "Nenhuma requisição cronometrada ainda." });
  }

  $("bench-modes-table").querySelector("tbody").replaceChildren(...((by_page_mode ?? []).length ? by_page_mode.map(item => {
    const tr = node("tr");
    const modeTh = node("th");
    const tone = item.key === "recycled" || item.key === "warm" ? "ready" : item.key === "api" ? "api" : item.key === "cold" ? "waiting" : "muted";
    modeTh.append(statusBadge(benchModeLabels[item.key] ?? item.key, tone));
    tr.append(modeTh);
    tr.append(node("td", number.format(item.samples) + " (" + orchRate(item.success_rate) + ")"));
    tr.append(node("td", orchMs(item.avg_page_prep_ms)));
    tr.append(node("td", orchMs(item.avg_submit_ms)));
    tr.append(node("td", orchMs(item.avg_dispatch_ms)));
    tr.append(node("td", orchMs(item.avg_upstream_wait_ms)));
    tr.append(node("td", orchMs(item.avg_stream_ms)));
    tr.append(node("td", orchMs(item.p50_total_ms) + " / " + orchMs(item.p95_total_ms)));
    return tr;
  }) : [emptyRow(8, "Sem amostras por modo de página.")]));

  $("bench-accounts-table").querySelector("tbody").replaceChildren(...((by_account ?? []).length ? by_account.map(item => {
    const tr = node("tr");
    tr.append(node("th", item.key, "cell-name"));
    tr.append(node("td", number.format(item.samples)));
    tr.append(node("td", orchRate(item.success_rate)));
    tr.append(node("td", orchMs(item.avg_dispatch_ms)));
    tr.append(node("td", orchMs(item.avg_upstream_wait_ms)));
    tr.append(node("td", orchMs(item.avg_first_byte_ms)));
    tr.append(node("td", orchMs(item.p50_total_ms)));
    tr.append(node("td", benchTps(item.avg_tokens_per_sec)));
    return tr;
  }) : [emptyRow(8, "Sem amostras por conta.")]));

  $("bench-models-table").querySelector("tbody").replaceChildren(...((by_model ?? []).length ? by_model.map(item => {
    const tr = node("tr");
    tr.append(node("th", item.key, "cell-name"));
    tr.append(node("td", number.format(item.samples)));
    tr.append(node("td", orchRate(item.success_rate)));
    tr.append(node("td", orchMs(item.avg_queue_ms)));
    tr.append(node("td", orchMs(item.avg_page_prep_ms)));
    tr.append(node("td", orchMs(item.avg_submit_ms)));
    tr.append(node("td", orchMs(item.avg_dispatch_ms)));
    tr.append(node("td", orchMs(item.avg_upstream_wait_ms)));
    tr.append(node("td", orchMs(item.avg_stream_ms)));
    tr.append(node("td", orchMs(item.avg_total_ms) + " / " + orchMs(item.p50_total_ms) + " / " + orchMs(item.p95_total_ms)));
    tr.append(node("td", benchTps(item.avg_tokens_per_sec)));
    return tr;
  }) : [emptyRow(11, "Sem amostras por modelo.")]));

  $("bench-recent-table").querySelector("tbody").replaceChildren(...((recent ?? []).length ? recent.slice(0, 100).map(entry => {
    const tr = node("tr");
    const timeTd = node("td");
    const timeEl = node("time", clock.format(new Date(entry.at)));
    timeEl.dateTime = entry.at;
    timeTd.append(timeEl);
    tr.append(timeTd);
    tr.append(node("td", benchSourceLabels[entry.source] ?? entry.source));
    tr.append(node("th", entry.model, "cell-name"));
    const accLabel = (entry.account ?? "—") + (entry.transport ? " · " + (benchTransportLabels[entry.transport] ?? entry.transport) : "");
    tr.append(node("td", accLabel));
    const modeTd = node("td");
    const modeTone = entry.page_mode === "recycled" || entry.page_mode === "warm" ? "ready" : entry.page_mode === "api" ? "api" : entry.page_mode === "cold" ? "waiting" : "muted";
    modeTd.append(statusBadge(benchModeLabels[entry.page_mode] ?? (entry.page_mode || "—"), modeTone));
    tr.append(modeTd);
    const statusTd = node("td");
    statusTd.append(entry.ok
      ? statusBadge(entry.http_status ? "OK · " + entry.http_status : "OK", "ready")
      : statusBadge(orchFailureLabels[entry.failure_kind] ?? ("Erro" + (entry.http_status ? " · " + entry.http_status : "")), "error"));
    tr.append(statusTd);
    tr.append(node("td", orchMs(entry.queue_ms)));
    tr.append(node("td", orchMs(entry.page_prep_ms)));
    tr.append(node("td", orchMs(entry.submit_ms)));
    tr.append(node("td", orchMs(entry.dispatch_ms)));
    tr.append(node("td", orchMs(entry.upstream_wait_ms)));
    tr.append(node("td", orchMs(entry.stream_ms)));
    tr.append(node("td", orchMs(entry.total_ms)));
    tr.append(node("td", benchTps(entry.tokens_per_sec)));
    return tr;
  }) : [emptyRow(14, "Nenhuma medição cronometrada registrada.")]));
}

async function refreshBenchmarks() {
  if (document.hidden) return;
  try {
    const response = await fetch("/dashboard/benchmarks" + benchmarkQueryString(), { signal: AbortSignal.timeout(5000) });
    if (!response.ok) throw Error();
    current.benchmarks = await response.json();
    renderBenchmarks();
  } catch {
    // Mantém o último snapshot em tela se a consulta falhar momentaneamente.
  }
}

async function sendBenchmarkAction(payload, signal) {
  const post = (path, body) => fetch(path, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(body),
    ...(signal ? { signal } : {}),
  });
  let response = await post("/dashboard/benchmarks", payload);
  if (response.status === 403) {
    await response.body?.cancel();
    response = await post("/dashboard/accounts", { action: "benchmarks", payload });
  }
  const result = await response.json();
  if (!response.ok) {
    throw Error(result.error?.message || "Falha ao executar ação de benchmark.");
  }
  return result;
}

$("bench-run").addEventListener("click", async () => {
  if (benchRunning) return;
  benchRunning = true;
  const btn = $("bench-run");
  btn.disabled = true;
  btn.classList.add("loading");
  btn.textContent = "Executando…";
  const count = Number(benchRoundsPicker.value || "1");
  const model = benchModelPicker.value || "all";
  notice.pending("bench-run", "Rodando benchmark (" + count + "x · " + (model === "all" ? "todos os modelos" : model) + ")…");
  try {
    const result = await sendBenchmarkAction({ action: "run", model, count });
    await refreshBenchmarks();
    const okCount = (result.results ?? []).filter(item => item.ok).length;
    inform("Benchmark concluído: " + okCount + " de " + (result.results?.length ?? 0) + " rodadas OK.");
  } catch (error) {
    inform(error.message || "Falha ao rodar benchmark.");
  } finally {
    notice.clear("bench-run");
    benchRunning = false;
    btn.disabled = false;
    btn.classList.remove("loading");
    btn.textContent = "Rodar benchmark";
    renderBenchmarks();
  }
});

$("bench-reset").addEventListener("click", async () => {
  try {
    await sendBenchmarkAction({ action: "reset" }, AbortSignal.timeout(5000));
    await refreshBenchmarks();
    inform("Histórico de timestamps de benchmark limpo.");
  } catch (error) {
    inform(error.message || "Falha ao limpar histórico de benchmarks.");
  }
});

/* ------------------------------------------------------------------ *
 * Sistema de Visão em tempo real (SSE + rodízio por latência)
 * ------------------------------------------------------------------ */

const visionStrategyLabels = {
  fastest: "Menor latência",
  balanced: "Equilibrado",
  round_robin: "Rodízio alternado",
};

const visionReasonLabels = {
  fastest: "Menor latência",
  balanced: "Equilibrado",
  round_robin: "Rodízio",
  cold_probe: "Sonda inicial",
  latency_probe: "Sonda de latência",
  failover: "Failover",
  oversize_fallback: "Fallback >180 KB",
  fallback_open: "Circuito em espera",
  cache: "Cache",
  benchmark: "Teste",
};

const visionPolicyLabels = {
  auto: "Auto (details)",
  bridge: "Usar visão",
  native: "Nativo",
};

function setVisionStreamBadge(state) {
  visionStreamState = state;
  const badge = $("vision-live-badge");
  if (!badge) return;
  const tone = state === "open" ? "ready" : state === "connecting" ? "waiting" : "error";
  const label = state === "open" ? "Tempo real (SSE)" : state === "connecting" ? "Conectando SSE" : "Reconectando";
  badge.replaceWith(statusBadge(label, tone, state === "open"));
  const next = document.querySelector("#panel-vision .vision-title-row .status-badge");
  if (next) next.id = "vision-live-badge";
}

function updateSwitch(el, checked, labelText) {
  if (!el) return;
  el.setAttribute("aria-checked", String(Boolean(checked)));
  const label = el.querySelector(".orch-switch-label");
  if (label && labelText !== undefined) label.textContent = labelText;
}

function formatBytesShort(bytes) {
  if (bytes === null || bytes === undefined) return "—";
  if (bytes < 1024) return number.format(bytes) + " B";
  return (bytes / 1024).toFixed(1).replace(".", ",") + " KB";
}

function renderVision() {
  const data = current.vision;
  if (!data) return;
  const { config, summary, vision_models, target_models, recent, history, benchmark_running, metadata_updated_at } = data;

  $("vision-leader").textContent = summary.leader ?? "Nenhum";
  $("vision-latency").textContent = orchMs(summary.avg_duration_ms);
  $("vision-success").textContent = orchRate(summary.success_rate_pct);
  $("vision-cache").textContent = number.format(summary.cache_hits) + " (" + number.format(summary.cache_entries) + " em memória)";
  $("vision-failures").textContent = number.format(summary.failovers) + " / " + number.format(summary.failures);

  updateSwitch($("vision-enabled-switch"), config.enabled, config.enabled ? "Visão ativa" : "Visão desativada");

  const benchBtn = $("vision-benchmark");
  if (!visionBenchmarking) {
    benchBtn.disabled = Boolean(benchmark_running);
    benchBtn.classList.toggle("loading", Boolean(benchmark_running));
    benchBtn.textContent = benchmark_running ? "Testando…" : "Testar latência";
  }

  for (const btn of document.querySelectorAll("[data-vision-strategy]")) {
    btn.setAttribute("aria-pressed", String(btn.dataset.visionStrategy === config.strategy));
  }

  const configRev = JSON.stringify(config);
  const paramsForm = $("vision-params-form");
  if (!visionEditingParams && !visionSaving && configRev !== visionLoadedConfigRev) {
    visionLoadedConfigRev = configRev;
    paramsForm.elements.timeoutMs.value = config.timeoutMs;
    paramsForm.elements.exploreEvery.value = config.exploreEvery;
    paramsForm.elements.maxConcurrentImages.value = config.maxConcurrentImages;
    paramsForm.elements.cacheTtlSec.value = Math.round(config.cacheTtlMs / 1000);
    paramsForm.elements.circuitBreakerFailures.value = config.circuitBreakerFailures;
    paramsForm.elements.circuitBreakerCooldownSec.value = Math.max(1, Math.round(config.circuitBreakerCooldownMs / 1000));
    paramsForm.elements.paligemmaMaxTokens.value = config.paligemmaMaxTokens;
    paramsForm.elements.nemotronMaxTokens.value = config.nemotronMaxTokens;
    paramsForm.elements.nemotronReasoningBudget.value = config.nemotronReasoningBudget;
    paramsForm.elements.visionPrompt.value = config.visionPrompt;
  }

  updateSwitch($("vision-cache-switch"), config.cacheEnabled, config.cacheEnabled ? "Cache ativo" : "Cache desligado");
  updateSwitch($("vision-keep-image-switch"), config.keepOriginalImageWithDescription);

  const modelsContainer = $("vision-models");
  const focusedModel = modelsContainer.contains(document.activeElement)
    ? document.activeElement?.dataset?.visionFocusKey : undefined;
  const modelCards = (vision_models ?? []).map(item => {
    const card = node("article", undefined, "orch-model-row" + (item.leader ? " is-leader" : "") + (!item.enabled ? " is-disabled" : ""));
    const head = node("div", undefined, "orch-model-head");
    const left = node("div", undefined, "orch-model-info");
    left.append(node("strong", item.label + " · " + item.model, "orch-model-name"));

    const badges = node("div", undefined, "profile-badges");
    if (item.leader) badges.append(statusBadge("Líder #1", "ready", true));
    if (item.in_flight > 0) badges.append(statusBadge("Em execução · " + item.in_flight, "busy", true));
    if (!item.enabled) badges.append(statusBadge("Desativado", "muted"));
    else if (!item.available) badges.append(statusBadge(item.transport_kind === "nvidia-api" ? "Requer API key" : "Indisponível", "error"));
    else if (item.circuit === "open") {
      badges.append(statusBadge("Circuito aberto · " + Math.ceil(item.cooldown_remaining_ms / 1000) + " s", "error"));
    } else if (item.circuit === "half-open") {
      badges.append(statusBadge("Em recuperação", "waiting"));
    } else {
      badges.append(statusBadge("Saudável", "ready"));
    }
    if (item.max_base64_chars) badges.append(statusBadge("Limite 180 KB b64", "api"));
    else badges.append(statusBadge("API + Playground", "api"));
    left.append(badges);

    const actions = node("div", undefined, "orch-model-controls");
    if (item.circuit !== "closed") {
      const reopen = button("Reabrir circuito", () => void postVision({ action: "reset_circuit", model: item.model }, "Circuito reaberto para " + item.model + "."));
      reopen.dataset.visionFocusKey = "circuit:" + item.model;
      actions.append(reopen);
    }
    const toggle = node("button", undefined, "orch-switch");
    toggle.type = "button";
    toggle.setAttribute("role", "switch");
    toggle.setAttribute("aria-checked", String(item.enabled));
    toggle.setAttribute("aria-label", (item.enabled ? "Desativar " : "Ativar ") + item.model + " na visão");
    toggle.dataset.visionFocusKey = "switch:" + item.model;
    const track = node("span", undefined, "orch-switch-track");
    track.append(node("span", undefined, "orch-switch-thumb"));
    toggle.append(track, node("span", item.enabled ? "No rodízio" : "Fora", "orch-switch-label"));
    toggle.addEventListener("click", () => {
      const nextModels = item.enabled
        ? config.models.filter(name => name !== item.model)
        : [...config.models, item.model];
      if (!nextModels.length) {
        inform("Mantenha pelo menos um modelo de visão ativo no rodízio.");
        return;
      }
      void postVision({ action: "configure", config: { models: nextModels } },
        item.enabled ? item.model + " removido do rodízio de visão." : item.model + " incluído no rodízio de visão.");
    });
    actions.append(toggle);
    head.append(left, actions);

    const meta = node("div", undefined, "orch-model-meta");
    meta.textContent = "Duração EWMA " + orchMs(item.duration_ewma_ms)
      + " · TTFT " + orchMs(item.ttft_ewma_ms)
      + " · p50/p95 " + orchMs(item.duration_p50_ms) + " / " + orchMs(item.duration_p95_ms)
      + " · Sucesso " + orchRate(item.success_rate)
      + " · " + number.format(item.samples) + " amostras"
      + (item.last_error ? " · Último erro: " + item.last_error : "");
    card.append(head, meta);
    return card;
  });
  modelsContainer.replaceChildren(...modelCards);
  if (focusedModel) {
    [...modelsContainer.querySelectorAll("button")].find(btn => btn.dataset.visionFocusKey === focusedModel)?.focus({ preventScroll: true });
  }

  $("vision-metadata-note").textContent = metadata_updated_at
    ? "Detalhes da NVIDIA atualizados às " + clock.format(new Date(metadata_updated_at)) + "."
    : "Modalidades e contexto extraídos da página pública de detalhes da NVIDIA.";

  const targetsContainer = $("vision-targets");
  const focusedTarget = targetsContainer.contains(document.activeElement)
    ? document.activeElement?.dataset?.visionTargetKey : undefined;
  const targetRows = (target_models ?? []).map(target => {
    const row = node("div", undefined, "vision-target-row");
    const info = node("div", undefined, "vision-target-info");
    const head = node("div", undefined, "model-title-row");
    head.append(node("strong", target.model, "orch-model-name"));
    const detectedLabel = target.supports_vision === true
      ? "Details: Visão nativa"
      : target.supports_vision === false
        ? "Details: Sem visão"
        : "Details: Não informado";
    head.append(statusBadge(detectedLabel, target.supports_vision === true ? "ready" : "waiting"));
    head.append(statusBadge(target.effective_mode === "bridge" ? "Ativo: Ponte de visão" : "Ativo: Nativo", target.effective_mode === "bridge" ? "api" : "ready"));
    info.append(head);
    const modalitiesText = target.input_modalities?.length ? target.input_modalities.join(", ") : "—";
    const ctxText = target.context_length ? number.format(target.context_length) + " tokens" : "—";
    info.append(node("div", "Contexto: " + ctxText + " · Parâmetros: " + (target.parameters ?? "—") + " · Entrada: " + modalitiesText, "vision-target-meta"));

    const switcher = node("div", undefined, "mode-switch");
    switcher.setAttribute("role", "group");
    switcher.setAttribute("aria-label", "Política de visão para " + target.model);
    for (const policy of ["auto", "bridge", "native"]) {
      const btn = node("button", visionPolicyLabels[policy]);
      btn.type = "button";
      btn.setAttribute("aria-pressed", String(target.policy === policy));
      btn.dataset.visionTargetKey = target.model + ":" + policy;
      btn.addEventListener("click", () => {
        if (target.policy === policy) return;
        void postVision({ action: "configure", config: { modelOverrides: { [target.model]: policy } } },
          target.model + ": modo de visão alterado para " + visionPolicyLabels[policy] + ".");
      });
      switcher.append(btn);
    }
    row.append(info, switcher);
    return row;
  });
  targetsContainer.replaceChildren(...targetRows);
  if (focusedTarget) {
    [...targetsContainer.querySelectorAll("button")].find(btn => btn.dataset.visionTargetKey === focusedTarget)?.focus({ preventScroll: true });
  }

  const rankRows = (vision_models ?? [])
    .map(item => {
      let value = item.duration_ewma_ms ?? 0;
      let display = orchMs(item.duration_ewma_ms);
      if (visionRankMode === "ttft") {
        value = item.ttft_ewma_ms ?? 0;
        display = orchMs(item.ttft_ewma_ms);
      } else if (visionRankMode === "success") {
        value = item.success_rate ?? 0;
        display = orchRate(item.success_rate);
      }
      return {
        key: item.model,
        label: item.label + (item.leader ? " ★" : ""),
        value,
        display,
        hint: "Confiabilidade " + item.reliability_score + "% · Velocidade " + item.speed_score + "% · " + number.format(item.samples) + " amostras",
        tone: item.leader ? "model" : item.enabled ? "tool" : "mcp",
        raw: item,
      };
    })
    .sort((a, b) => {
      if (visionRankMode === "success") return b.value - a.value;
      const av = (visionRankMode === "ttft" ? a.raw.ttft_ewma_ms : a.raw.duration_ewma_ms) ?? Infinity;
      const bv = (visionRankMode === "ttft" ? b.raw.ttft_ewma_ms : b.raw.duration_ewma_ms) ?? Infinity;
      return av - bv;
    });
  rankBars($("vision-rank-chart"), rankRows, { empty: "Sem medições de visão ainda." });

  const timedHistory = (history ?? []).filter(point => !point.cache_hit);
  const seriesModels = (vision_models ?? []).map(item => item.model);
  if (timedHistory.length) {
    const latestByModel = new Map();
    const continuousPoints = timedHistory.slice(-40).map((point, idx) => {
      latestByModel.set(point.vision_model, point.duration_ms);
      return {
        at: idx + ":" + point.at,
        label: clock.format(new Date(point.at)),
        values: seriesModels.map(name => latestByModel.get(name) ?? point.duration_ms ?? 0),
      };
    });
    timeSeries($("vision-latency-chart"), continuousPoints, {
      title: "Duração recente por modelo de visão (ms)",
      format: value => orchMs(value),
      series: seriesModels.map(name => {
        const currentModel = vision_models.find(item => item.model === name);
        return { key: name, label: currentModel?.label ?? name, current: orchMs(currentModel?.duration_ewma_ms ?? null) };
      }),
    });
  } else {
    timeSeries($("vision-latency-chart"), [], { empty: "Envie uma imagem ou clique em Testar latência." });
  }

  $("vision-recent-table").querySelector("tbody").replaceChildren(...(recent.length ? recent.slice(0, 80).map(entry => {
    const tr = node("tr");
    const timeTd = node("td");
    const timeEl = node("time", clock.format(new Date(entry.at)));
    timeEl.dateTime = entry.at;
    timeTd.append(timeEl);
    tr.append(timeTd);
    tr.append(node("td", entry.target_model ?? "Teste direto"));
    tr.append(node("th", entry.vision_model, "cell-name"));
    const sourceLabel = entry.account ? entry.account + (entry.transport ? " · " + (benchTransportLabels[entry.transport] ?? entry.transport) : "") : (entry.source === "benchmark" ? "Teste" : "Ponte");
    tr.append(node("td", sourceLabel));
    const reasonText = entry.failover_from
      ? "Failover de " + entry.failover_from
      : visionReasonLabels[entry.decision_reason] ?? entry.decision_reason ?? "—";
    tr.append(node("td", reasonText));
    const statusTd = node("td");
    statusTd.append(entry.cache_hit
      ? statusBadge("Cache", "api")
      : entry.ok
        ? statusBadge("OK", "ready")
        : statusBadge(entry.timed_out ? "Timeout" : (orchFailureLabels[entry.failure_kind] ?? "Falha"), "error"));
    tr.append(statusTd);
    tr.append(node("td", orchMs(entry.ttft_ms)));
    tr.append(node("td", orchMs(entry.duration_ms)));
    tr.append(node("td", formatBytesShort(entry.image_bytes)));
    return tr;
  }) : [emptyRow(9, "Nenhuma descrição de imagem registrada.")]));
}

async function refreshVision() {
  if (document.hidden) return;
  try {
    const response = await fetch("/dashboard/vision", { signal: AbortSignal.timeout(5000) });
    if (!response.ok) throw Error();
    current.vision = await response.json();
    renderVision();
    renderModels();
  } catch {
    // Mantém último snapshot em tela.
  }
}

function connectVisionStream() {
  if (typeof EventSource !== "function") return;
  if (visionEventSource) {
    visionEventSource.close();
    visionEventSource = null;
  }
  setVisionStreamBadge("connecting");
  const source = new EventSource("/dashboard/vision/stream");
  visionEventSource = source;
  source.addEventListener("open", () => {
    setVisionStreamBadge("open");
  });
  source.addEventListener("snapshot", event => {
    try {
      current.vision = JSON.parse(event.data);
      setVisionStreamBadge("open");
      renderVision();
      renderModels();
    } catch {}
  });
  source.addEventListener("error", () => {
    setVisionStreamBadge(source.readyState === EventSource.CONNECTING ? "connecting" : "error");
  });
}

async function sendVisionAction(payload, signal) {
  const post = (path, body) => fetch(path, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(body),
    ...(signal ? { signal } : {}),
  });
  let response = await post("/dashboard/vision", payload);
  if (response.status === 403) {
    await response.body?.cancel();
    response = await post("/dashboard/accounts", { action: "vision", payload });
  }
  const result = await response.json();
  if (!response.ok) {
    throw Error(result.error?.message || "Falha ao atualizar sistema de visão.");
  }
  return result;
}

async function postVision(payload, successMessage) {
  visionSaving = true;
  $("vision-params-status").textContent = "Aplicando…";
  try {
    const result = await sendVisionAction(payload, AbortSignal.timeout(8000));
    current.vision = result.vision;
    visionEditingParams = false;
    visionSaving = false;
    renderVision();
    renderModels();
    $("vision-params-status").textContent = successMessage || "Salvo.";
    if (successMessage) inform(successMessage);
  } catch (error) {
    $("vision-params-status").textContent = error.message || "Falha ao atualizar visão.";
    inform(error.message || "Falha ao atualizar visão.");
  } finally {
    visionSaving = false;
  }
}

$("vision-enabled-switch").addEventListener("click", () => {
  const next = !current.vision?.config?.enabled;
  void postVision({ action: "configure", config: { enabled: next } },
    next ? "Sistema de visão ativado." : "Sistema de visão desativado.");
});

$("vision-cache-switch").addEventListener("click", () => {
  const next = !current.vision?.config?.cacheEnabled;
  void postVision({ action: "configure", config: { cacheEnabled: next } },
    next ? "Cache de descrições ativado." : "Cache de descrições desativado.");
});

$("vision-keep-image-switch").addEventListener("click", () => {
  const next = !current.vision?.config?.keepOriginalImageWithDescription;
  void postVision({ action: "configure", config: { keepOriginalImageWithDescription: next } },
    next ? "Imagem original mantida junto à descrição." : "Somente descrição textual enviada a modelos sem visão.");
});

for (const btn of document.querySelectorAll("[data-vision-strategy]")) {
  btn.addEventListener("click", () => {
    const strategy = btn.dataset.visionStrategy;
    void postVision({ action: "configure", config: { strategy } },
      "Estratégia de visão alterada para " + (visionStrategyLabels[strategy] ?? strategy) + ".");
  });
}

for (const btn of document.querySelectorAll("[data-vision-rank]")) {
  btn.addEventListener("click", () => {
    visionRankMode = btn.dataset.visionRank;
    for (const item of document.querySelectorAll("[data-vision-rank]")) {
      item.setAttribute("aria-pressed", String(item === btn));
    }
    renderVision();
  });
}

$("vision-params-form").addEventListener("input", () => {
  visionEditingParams = true;
  $("vision-params-status").textContent = "Alterações pendentes.";
});

$("vision-params-form").addEventListener("submit", async event => {
  event.preventDefault();
  const el = $("vision-params-form").elements;
  await postVision({
    action: "configure",
    config: {
      timeoutMs: Number(el.timeoutMs.value),
      exploreEvery: Number(el.exploreEvery.value),
      maxConcurrentImages: Number(el.maxConcurrentImages.value),
      cacheTtlMs: Number(el.cacheTtlSec.value) * 1000,
      circuitBreakerFailures: Number(el.circuitBreakerFailures.value),
      circuitBreakerCooldownMs: Number(el.circuitBreakerCooldownSec.value) * 1000,
      paligemmaMaxTokens: Number(el.paligemmaMaxTokens.value),
      nemotronMaxTokens: Number(el.nemotronMaxTokens.value),
      nemotronReasoningBudget: Number(el.nemotronReasoningBudget.value),
      visionPrompt: el.visionPrompt.value,
    },
  }, "Parâmetros de visão salvos.");
});

$("vision-benchmark").addEventListener("click", async () => {
  if (visionBenchmarking) return;
  visionBenchmarking = true;
  const btn = $("vision-benchmark");
  btn.disabled = true;
  btn.classList.add("loading");
  btn.textContent = "Testando…";
  notice.pending("vision-bench", "Testando latência dos modelos de visão…");
  try {
    const result = await sendVisionAction({ action: "benchmark" });
    current.vision = result.vision;
    renderVision();
    const okCount = (result.results ?? []).filter(item => item.ok).length;
    inform("Teste de visão concluído: " + okCount + " de " + (result.results?.length ?? 0) + " modelos responderam.");
  } catch (error) {
    inform(error.message || "Falha ao testar modelos de visão.");
  } finally {
    notice.clear("vision-bench");
    visionBenchmarking = false;
    btn.disabled = false;
    btn.classList.remove("loading");
    btn.textContent = "Testar latência";
  }
});

$("vision-reset").addEventListener("click", () => {
  void postVision({ action: "reset_metrics" }, "Métricas de visão zeradas.");
});

$("vision-clear-cache").addEventListener("click", () => {
  void postVision({ action: "clear_cache" }, "Cache de descrições limpo.");
});

$("vision-refresh-meta").addEventListener("click", async () => {
  const btn = $("vision-refresh-meta");
  btn.disabled = true;
  try {
    await postVision({ action: "refresh_metadata" }, "Detalhes dos modelos atualizados via NVIDIA.");
  } finally {
    btn.disabled = false;
  }
});
