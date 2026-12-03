import "./style.css";
import { createPicker } from "./picker.js";

const $ = id => document.getElementById(id);
const number = new Intl.NumberFormat("pt-BR");
const dates = new Intl.DateTimeFormat("pt-BR", { dateStyle: "medium", timeZone: "UTC" });
const clock = new Intl.DateTimeFormat("pt-BR", { timeStyle: "medium" });
const months = new Intl.DateTimeFormat("pt-BR", { month: "short", timeZone: "UTC" });
const session = new Map();
const shapes = ["orb", "cat", "robot"];
const colors = ["mint", "blue", "peach", "lilac"];
let current = { usage: [], profiles: [], accounts: [], mascots: [] };
let last = "";
let catalog = [];
let action;
let profile;
let busy = false;
let selectedDay;
let lastHeatmap = "";
let logRevision = "";
let logsPaused = false;
let logsLoading = false;
const legacy = "__legacy__";
const scopePicker = createPicker($("scope"), renderUsage);
const metricPicker = createPicker($("metric"), heatmap);
metricPicker.setOptions([{ value: "calls", label: "Gerações" }, { value: "tokens", label: "Tokens" }]);
let scopeOptionsRevision = "";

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

function inform(message) {
  $("notice").hidden = !message;
  $("notice").textContent = message || "";
}

function heatmap() {
  const metric = metricPicker.value;
  const todayKey = new Date().toISOString().slice(0, 10);
  const entries = filteredUsage();
  const revision = JSON.stringify([metric, todayKey, entries]);
  if (lastHeatmap === revision) return;
  const firstRender = !lastHeatmap;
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
  if (firstRender) {
    const scroller = $("heatmap").closest(".graph-scroll");
    scroller.scrollLeft = scroller.scrollWidth;
  }
}

function renderProfiles() {
  const focused = $("profiles").contains(document.activeElement)
    ? document.activeElement.getAttribute("aria-label") : undefined;
  const rows = current.profiles.map(id => {
    const account = current.accounts.find(item => item.id === id);
    const pet = current.mascots.find(item => item.id === id);
    const row = node("article", undefined, "profile");
    const identity = node("div", undefined, "profile-main");
    const details = node("div");
    const status = !account ? "Fora do rodízio"
      : account.in_flight ? number.format(account.in_flight) + " em andamento"
      : account.available ? "Disponível" : "Aguardando";
    const validity = session.get(id);
    const browser = { open: "Chromium aberto", opening: "Abrindo Chromium", closed: "Chromium fechado" }[account?.browser];
    details.append(node("strong", id, "profile-name"), node("span",
      [status, browser, validity === true ? "Sessão válida" : validity === false ? "Login necessário" : "", pet?.name]
        .filter(Boolean).join(" · "), "profile-meta"));
    identity.append(mascot(pet), details);
    const controls = node("div", undefined, "controls");
    const actions = [
      ["Validar", () => check(id)], ["Entrar", () => openDialog("add", id)],
      ["Renomear", () => openDialog("rename", id)], ["Mascote", () => openDialog("mascot", id)],
      ["Remover", () => openDialog("remove", id)],
    ];
    for (const [label, handler] of actions) {
      const control = button(label, handler);
      control.setAttribute("aria-label", label + " " + id);
      controls.append(control);
    }
    row.append(identity, controls);
    return row;
  });
  for (const account of current.accounts.filter(item => item.transport === "nvidia-api")) {
    const row = node("article", undefined, "profile");
    const label = node("div");
    const status = account.in_flight
      ? number.format(account.in_flight) + " em andamento" : account.available ? "Disponível" : "Aguardando";
    label.append(node("strong", account.id, "profile-name"), node("span", "API NVIDIA · " + status, "profile-meta"));
    row.append(label);
    rows.push(row);
  }
  if (!rows.length) rows.push(node("p", "Adicione um perfil para começar a usar o proxy.", "empty"));
  $("profiles").replaceChildren(...rows);
  if (focused) [...$("profiles").querySelectorAll("button")].find(button =>
    button.getAttribute("aria-label") === focused)?.focus({ preventScroll: true });
}

function renderModels() {
  if (!catalog.length) return;
  const usage = filteredUsage();
  const rows = catalog.map(model => {
    const row = node("div", undefined, "model");
    const label = node("div");
    const calls = usage.filter(item => item.model === model.id).reduce((total, item) => total + item.calls, 0);
    label.append(node("strong", model.id), node("small", number.format(calls) + " gerações concluídas"));
    row.append(label, node("span", model.context_length ? number.format(model.context_length) + " tokens" : "Contexto indisponível"));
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
    : scope && scope !== legacy ? mascot(pet) : node("span", scope ? "↶" : "▦", "scope-icon");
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
  $("queue").textContent = number.format(current.accounts.length) + " no rodízio · " + number.format(current.queued) + " na fila"
    + (current.cooldown_ms ? " · Cooldown de " + Math.ceil(current.cooldown_ms / 1000) + " s" : "");
  renderProfiles();
}

async function refreshLogs() {
  if (logsPaused || logsLoading || document.hidden) return;
  logsLoading = true;
  try {
    const response = await fetch("/dashboard/logs", { signal: AbortSignal.timeout(5000) });
    if (!response.ok) throw Error();
    const { logs } = await response.json();
    if (logsPaused) return;
    $("log-state").textContent = "Atualiza a cada 2 s · Últimos 150 eventos";
    const revision = JSON.stringify(logs);
    if (revision === logRevision) return;
    logRevision = revision;
    const entries = logs.slice().reverse().map(entry => {
      const row = node("li", undefined, "log-row");
      const time = node("time", clock.format(entry.at));
      time.dateTime = new Date(entry.at).toISOString();
      const level = node("span", { info: "Info", warn: "Aviso", error: "Erro" }[entry.level], "log-level");
      level.dataset.level = entry.level;
      const detail = node("div");
      detail.append(node("strong", entry.message));
      const source = [entry.account, entry.model].filter(Boolean).join(" · ");
      if (source) detail.append(node("small", source));
      row.append(time, level, detail);
      return row;
    });
    $("log-list").replaceChildren(...(entries.length ? entries : [node("li", "Nenhum evento registrado.", "empty")]));
  } catch {
    if (!logsPaused) $("log-state").textContent = "Logs indisponíveis. Tentando reconectar…";
  } finally {
    logsLoading = false;
  }
}

async function refresh() {
  try {
    const response = await fetch("/dashboard/state");
    if (!response.ok) throw Error();
    const newState = await response.json();
    const serialized = JSON.stringify(newState);
    $("connection").textContent = "Proxy online";
    $("connection").dataset.online = "true";
    if (serialized !== last) {
      last = serialized;
      current = newState;
      render();
    }
  } catch {
    $("connection").textContent = "Proxy indisponível";
    $("connection").dataset.online = "false";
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
    busy = false;
    await refresh();
  }
}

async function check(id) {
  inform("Verificando " + id + " no Playground…");
  try {
    const result = await perform({ action: "validate", id });
    session.set(id, result.authenticated);
    renderProfiles();
    inform(result.authenticated ? "Sessão válida para " + id + "." : "Entre novamente em " + id + " pelo botão Entrar.");
  } catch (error) {
    inform(error.message);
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
  const id = action === "add" ? profile || name : profile;
  const renameScope = action === "rename" && scopePicker.value === id;
  if (action === "add") inform("Conclua o login na janela do Chromium.");
  try {
    await perform({ action, id, name, shape: picked("shape"), color: picked("color") });
    if (action === "add") session.set(id, true);
    if (action === "remove") session.delete(id);
    if (renameScope) {
      scopePicker.select(name);
      renderUsage();
    }
    renderProfiles();
    $("dialog").close();
    inform({ add: "Perfil pronto no rodízio.", rename: "Perfil renomeado.", remove: "Perfil removido.", mascot: "Mascote salvo." }[action]);
  } catch (error) {
    $("form-error").textContent = error.message;
    $("form-error").hidden = false;
  } finally {
    $("confirm").disabled = $("cancel").disabled = $("dismiss").disabled = false;
  }
});

$("dialog").setAttribute("aria-labelledby", "dialog-title");
$("dialog").addEventListener("cancel", event => { if (busy) event.preventDefault(); });
$("cancel").addEventListener("click", () => $("dialog").close());
$("dismiss").addEventListener("click", () => $("dialog").close());
$("add").addEventListener("click", () => openDialog("add"));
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
$("copy").addEventListener("click", async () => {
  const url = location.origin + "/v1";
  try { await navigator.clipboard.writeText(url); inform("URL copiada."); }
  catch { inform(url); }
});

refresh();
setInterval(refresh, 3000);
refreshLogs();
setInterval(refreshLogs, 2000);
document.addEventListener("visibilitychange", refreshLogs);
fetch("/v1/models").then(response => response.json()).then(response => {
  catalog = response.data;
  renderModels();
}).catch(() => { $("models").textContent = "Não foi possível consultar os modelos."; });
