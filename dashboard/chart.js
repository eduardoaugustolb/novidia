/* Gráficos em SVG próprio: leves, sem dependência e com foco no dado. */

const NS = "http://www.w3.org/2000/svg";
const format = new Intl.NumberFormat("pt-BR");

const tsState = new WeakMap();
const colState = new WeakMap();

function svg(tag, attrs = {}) {
  const element = document.createElementNS(NS, tag);
  for (const [name, value] of Object.entries(attrs)) {
    if (value === undefined || value === null) continue;
    element.setAttribute(name, String(value));
  }
  return element;
}

function text(value, attrs = {}) {
  const element = svg("text", attrs);
  element.textContent = value;
  return element;
}

function createTooltip(stage) {
  const tip = document.createElement("div");
  tip.className = "chart-tooltip";
  tip.hidden = true;
  stage.append(tip);

  const show = (anchorX, anchorY, titleText, rows, noteText) => {
    const titleEl = document.createElement("strong");
    titleEl.className = "chart-tooltip-title";
    titleEl.textContent = titleText;

    const list = document.createElement("div");
    list.className = "chart-tooltip-rows";
    for (const row of rows) {
      const rowEl = document.createElement("div");
      rowEl.className = "chart-tooltip-row";
      const key = document.createElement("span");
      key.className = "chart-tooltip-key";
      if (row.swatchClass || row.tone) {
        const dot = document.createElement("i");
        if (row.swatchClass) dot.className = row.swatchClass;
        if (row.tone) dot.dataset.tone = row.tone;
        key.append(dot);
      }
      const label = document.createElement("span");
      label.textContent = row.label;
      key.append(label);
      const val = document.createElement("strong");
      val.textContent = row.value;
      rowEl.append(key, val);
      list.append(rowEl);
    }

    const parts = [titleEl, list];
    if (noteText) {
      const note = document.createElement("span");
      note.className = "chart-tooltip-note";
      note.textContent = noteText;
      parts.push(note);
    }
    tip.replaceChildren(...parts);
    tip.hidden = false;

    const stageW = stage.clientWidth || 320;
    const stageH = stage.clientHeight || 200;
    const tipW = tip.offsetWidth || 170;
    const tipH = tip.offsetHeight || 70;
    const preferRight = anchorX + 14 + tipW <= stageW - 6;
    const left = preferRight
      ? Math.max(6, anchorX + 14)
      : Math.max(6, Math.min(stageW - tipW - 6, anchorX - tipW - 14));
    const top = Math.max(6, Math.min(stageH - tipH - 6, anchorY - tipH / 2));
    tip.style.transform = `translate(${Math.round(left)}px, ${Math.round(top)}px)`;
  };

  const hide = () => {
    tip.hidden = true;
  };

  return { show, hide };
}

const WIDTH = 720;
const HEIGHT = 220;
const PADDING = { top: 16, right: 8, bottom: 26, left: 46 };

/**
 * Colunas empilhadas por dia: consumo (entrada) e geração (saída).
 * `points`: [{ label, hint, values: [número, ...] }]
 */
export function stackedColumns(container, points, options = {}) {
  const series = options.series ?? [];
  container.replaceChildren();
  if (!points.length) {
    const empty = document.createElement("p");
    empty.className = "empty";
    empty.textContent = options.empty ?? "Sem dados para o período.";
    container.append(empty);
    return;
  }

  let state = colState.get(container);
  if (!state) {
    state = { pinnedLabel: null };
    colState.set(container, state);
  }

  const stage = document.createElement("div");
  stage.className = "chart-stage";

  const plotWidth = WIDTH - PADDING.left - PADDING.right;
  const plotHeight = HEIGHT - PADDING.top - PADDING.bottom;
  const totals = points.map(point => point.values.reduce((sum, value) => sum + value, 0));
  const peak = Math.max(1, ...totals);
  const nicePeak = peak <= 5 ? peak : Math.pow(10, Math.floor(Math.log10(peak))) * Math.ceil(peak / Math.pow(10, Math.floor(Math.log10(peak))));
  const step = plotWidth / points.length;
  const width = Math.max(3, Math.min(26, step * 0.58));

  const root = svg("svg", { viewBox: `0 0 ${WIDTH} ${HEIGHT}`, class: "chart", role: "img" });
  const rootTitle = svg("title");
  rootTitle.textContent = options.title ?? "Gráfico de consumo";
  root.append(rootTitle);

  for (let step_ = 0; step_ <= 4; step_++) {
    const value = (nicePeak / 4) * step_;
    const y = PADDING.top + plotHeight - (value / nicePeak) * plotHeight;
    root.append(svg("line", { x1: PADDING.left, x2: WIDTH - PADDING.right, y1: y, y2: y, class: "chart-grid" }));
    const label = text(options.format ? options.format(value) : Math.round(value), { x: PADDING.left - 8, y: y + 4, class: "chart-axis" });
    label.setAttribute("text-anchor", "end");
    root.append(label);
  }

  const selection = document.createElement("p");
  selection.className = "chart-selection";
  selection.hidden = true;
  stage.append(root, selection);
  container.append(stage);

  const tooltip = createTooltip(stage);
  const groups = [];

  const updateSelectionNote = () => {
    const selectedPoint = state.pinnedLabel ? points.find(p => p.label === state.pinnedLabel) : null;
    if (!selectedPoint) {
      selection.hidden = true;
      selection.textContent = "";
      return;
    }
    selection.hidden = false;
    selection.textContent = selectedPoint.hint ?? selectedPoint.label;
  };

  const inspectGroup = (index, clientEvent) => {
    const point = points[index];
    root.classList.add("has-hover");
    groups.forEach((g, idx) => g.classList.toggle("is-hovered", idx === index));
    const rect = stage.getBoundingClientRect();
    const xPx = clientEvent ? clientEvent.clientX - rect.left : ((PADDING.left + step * index + step / 2) / WIDTH) * (stage.clientWidth || WIDTH);
    const yPx = clientEvent ? clientEvent.clientY - rect.top : (stage.clientHeight || HEIGHT) * 0.35;
    const seriesLabels = [
      { label: "Entrada", swatchClass: "chart-bar--0" },
      { label: "Saída", swatchClass: "chart-bar--1" },
    ];
    const rows = point.values.map((val, sIdx) => ({
      label: series[sIdx]?.label ?? seriesLabels[sIdx]?.label ?? "Série " + (sIdx + 1),
      swatchClass: seriesLabels[sIdx]?.swatchClass,
      value: options.format ? options.format(val) : format.format(val),
    }));
    const total = point.values.reduce((acc, v) => acc + v, 0);
    rows.push({
      label: "Total",
      value: options.format ? options.format(total) : format.format(total),
    });
    const pinned = state.pinnedLabel === point.label;
    tooltip.show(xPx, yPx, point.label, rows, pinned ? "Fixado · clique ou Esc para soltar" : "Clique para fixar o dia");
  };

  const clearHover = () => {
    root.classList.remove("has-hover");
    groups.forEach(g => g.classList.remove("is-hovered"));
    tooltip.hide();
  };

  const togglePin = index => {
    const point = points[index];
    state.pinnedLabel = state.pinnedLabel === point.label ? null : point.label;
    groups.forEach((g, idx) => {
      const isSelected = state.pinnedLabel === points[idx].label;
      g.classList.toggle("is-selected", isSelected);
      g.setAttribute("aria-pressed", String(isSelected));
    });
    updateSelectionNote();
    options.onSelect?.(state.pinnedLabel ? point : null);
  };

  points.forEach((point, index) => {
    const selected = state.pinnedLabel === point.label;
    const group = svg("g", {
      class: "chart-column" + (selected ? " is-selected" : ""),
      tabindex: "0",
      role: "button",
      "aria-label": point.hint ?? point.label,
      "aria-pressed": String(selected),
    });
    const x = PADDING.left + step * index + (step - width) / 2;
    group.append(svg("rect", {
      x: PADDING.left + step * index,
      y: PADDING.top,
      width: step,
      height: plotHeight,
      class: "chart-hit",
    }));
    let cursor = PADDING.top + plotHeight;
    point.values.forEach((value, seriesIndex) => {
      const height = (value / nicePeak) * plotHeight;
      if (height <= 0) return;
      cursor -= height;
      const rect = svg("rect", {
        x, y: cursor, width, height: Math.max(1, height), rx: 2,
        class: "chart-bar chart-bar--" + (series[seriesIndex]?.key ?? seriesIndex),
      });
      group.append(rect);
    });
    group.addEventListener("pointerenter", event => inspectGroup(index, event));
    group.addEventListener("pointermove", event => inspectGroup(index, event));
    group.addEventListener("focus", () => inspectGroup(index));
    group.addEventListener("blur", clearHover);
    group.addEventListener("click", () => togglePin(index));
    group.addEventListener("keydown", event => {
      if (event.key === "Enter" || event.key === " ") {
        event.preventDefault();
        togglePin(index);
      } else if (event.key === "Escape" && state.pinnedLabel) {
        state.pinnedLabel = null;
        groups.forEach(g => { g.classList.remove("is-selected"); g.setAttribute("aria-pressed", "false"); });
        updateSelectionNote();
        clearHover();
        options.onSelect?.(null);
      } else if (event.key === "ArrowLeft" && index > 0) {
        event.preventDefault();
        groups[index - 1]?.focus();
      } else if (event.key === "ArrowRight" && index < groups.length - 1) {
        event.preventDefault();
        groups[index + 1]?.focus();
      }
    });
    groups.push(group);
    root.append(group);

    const every = Math.ceil(points.length / 8);
    if (index % every === 0) {
      const label = text(point.label, { x: x + width / 2, y: HEIGHT - 8, class: "chart-axis" });
      label.setAttribute("text-anchor", "middle");
      root.append(label);
    }
  });

  root.addEventListener("pointerleave", clearHover);
  updateSelectionNote();
}

/** Barra única segmentada: proporção de cada categoria/componente com hover e seleção bidirecionais. */
export function segmentedBar(container, segments, options = {}) {
  container.replaceChildren();
  const total = segments.reduce((sum, segment) => sum + segment.value, 0);
  if (!total) {
    const empty = document.createElement("p");
    empty.className = "empty";
    empty.textContent = options.empty ?? "Sem dados para o período.";
    container.append(empty);
    return;
  }
  const formatVal = options.formatValue ?? (value => format.format(value));
  const stage = document.createElement("div");
  stage.className = "chart-stage";
  const bar = document.createElement("div");
  bar.className = "segmented";
  const legend = document.createElement("ul");
  legend.className = "chart-legend";
  stage.append(bar, legend);
  container.append(stage);

  const tooltip = createTooltip(stage);
  const pieces = [];
  const legendItems = [];

  const highlight = (index, anchorEl) => {
    bar.classList.add("has-hover");
    pieces.forEach((p, idx) => p.classList.toggle("is-hovered", idx === index));
    legendItems.forEach((li, idx) => li.classList.toggle("is-hovered", idx === index));
    const segment = segments[index];
    const share = Math.round((segment.value / total) * 100);
    const stageRect = stage.getBoundingClientRect();
    const targetRect = anchorEl?.getBoundingClientRect();
    const xPx = targetRect ? targetRect.left - stageRect.left + targetRect.width / 2 : (stage.clientWidth || 240) / 2;
    const yPx = targetRect ? targetRect.bottom - stageRect.top + 8 : 24;
    tooltip.show(
      xPx,
      yPx,
      segment.label,
      [
        { label: "Valor", tone: segment.tone, value: formatVal(segment.value) },
        { label: "Participação", value: share + "%" },
      ],
      options.onSelect ? "Clique para filtrar" : undefined,
    );
  };

  const clear = () => {
    bar.classList.remove("has-hover");
    pieces.forEach(p => p.classList.remove("is-hovered"));
    legendItems.forEach(li => li.classList.remove("is-hovered"));
    tooltip.hide();
  };

  segments.forEach((segment, index) => {
    const key = segment.key ?? segment.tone ?? segment.label;
    const isActive = Boolean(options.activeKey && options.activeKey === key);
    const piece = document.createElement(options.onSelect ? "button" : "span");
    if (options.onSelect) {
      piece.type = "button";
      piece.setAttribute("aria-label", segment.label + " · " + formatVal(segment.value));
      piece.setAttribute("aria-pressed", String(isActive));
      piece.addEventListener("click", () => options.onSelect(key));
    }
    piece.className = "segmented-piece" + (isActive ? " is-active" : "");
    piece.dataset.tone = segment.tone ?? "";
    piece.style.flexGrow = String(segment.value);
    piece.addEventListener("pointerenter", () => highlight(index, piece));
    piece.addEventListener("focus", () => highlight(index, piece));
    piece.addEventListener("blur", clear);
    pieces.push(piece);
    bar.append(piece);

    const item = document.createElement("li");
    if (isActive) item.classList.add("is-active");
    if (options.onSelect) item.classList.add("is-interactive");

    const dot = document.createElement("i");
    dot.dataset.tone = segment.tone ?? "";
    const label = document.createElement("span");
    label.textContent = segment.label + " · " + formatVal(segment.value);
    const share = document.createElement("small");
    share.textContent = Math.round((segment.value / total) * 100) + "%";

    if (options.onSelect) {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "legend-toggle";
      btn.setAttribute("aria-pressed", String(isActive));
      btn.append(dot, label, share);
      btn.addEventListener("click", () => options.onSelect(key));
      btn.addEventListener("pointerenter", () => highlight(index, pieces[index]));
      btn.addEventListener("focus", () => highlight(index, pieces[index]));
      btn.addEventListener("blur", clear);
      item.append(btn);
    } else {
      item.append(dot, label, share);
      item.addEventListener("pointerenter", () => highlight(index, pieces[index]));
    }
    legendItems.push(item);
    legend.append(item);
  });

  stage.addEventListener("pointerleave", clear);
}

/** Barras horizontais compactas para rankings (uso de tools, mcps, skills e modelos). */
export function rankBars(container, rows, options = {}) {
  container.replaceChildren();
  if (!rows.length) {
    const empty = document.createElement("p");
    empty.className = "empty";
    empty.textContent = options.empty ?? "Sem dados para o período.";
    container.append(empty);
    return;
  }
  const peak = Math.max(1, ...rows.map(row => row.value));
  for (const row of rows) {
    const rowKey = row.key ?? row.label;
    const isActive = Boolean(options.activeKey && options.activeKey === rowKey);
    const item = document.createElement(options.onSelect ? "button" : "div");
    if (options.onSelect) {
      item.type = "button";
      item.setAttribute("aria-pressed", String(isActive));
      item.addEventListener("click", () => options.onSelect(row));
    }
    item.className = "rank-row" + (options.onSelect ? " is-interactive" : "") + (isActive ? " is-active" : "");
    const head = document.createElement("div");
    head.className = "rank-head";
    const name = document.createElement("strong");
    name.textContent = row.label;
    const value = document.createElement("span");
    value.textContent = row.display ?? format.format(row.value);
    head.append(name, value);
    const track = document.createElement("div");
    track.className = "rank-track";
    const bar = document.createElement("div");
    bar.className = "rank-bar";
    bar.dataset.tone = row.tone ?? "";
    bar.style.width = Math.max(2, Math.round((row.value / peak) * 100)) + "%";
    track.append(bar);
    item.append(head, track);
    if (row.hint) {
      const hint = document.createElement("small");
      hint.textContent = row.hint;
      item.append(hint);
    }
    container.append(item);
  }
}

/**
 * Série temporal multi-linha em SVG próprio para CPU e memória em tempo real.
 * Suporta hover com crosshair + tooltip, fixação por clique/Esc e alternância de séries na legenda.
 */
export function timeSeries(container, points, options = {}) {
  const series = options.series ?? [];
  container.replaceChildren();
  if (!points.length) {
    const empty = document.createElement("p");
    empty.className = "empty";
    empty.textContent = options.empty ?? "Aguardando amostras…";
    container.append(empty);
    return;
  }

  let state = tsState.get(container);
  if (!state) {
    state = { hidden: new Set(), pinnedAt: null };
    tsState.set(container, state);
  }

  const stage = document.createElement("div");
  stage.className = "chart-stage";

  const tsWidth = Math.max(240, Math.min(720, container.clientWidth || 720));
  const tsHeight = 190;
  const pad = { top: 14, right: 12, bottom: 24, left: 56 };
  const plotWidth = tsWidth - pad.left - pad.right;
  const plotHeight = tsHeight - pad.top - pad.bottom;

  const seriesCount = Math.max(series.length, points[0]?.values.length ?? 0);
  const visibleIndices = [];
  for (let i = 0; i < seriesCount; i++) {
    if (!state.hidden.has(i)) visibleIndices.push(i);
  }
  if (!visibleIndices.length && seriesCount > 0) {
    state.hidden.clear();
    for (let i = 0; i < seriesCount; i++) visibleIndices.push(i);
  }

  let peak = 1;
  for (const point of points) {
    for (const s of visibleIndices) {
      const value = point.values[s];
      if (Number.isFinite(value) && value > peak) peak = value;
    }
  }
  const maxVal = options.max ?? (() => {
    if (peak <= 5) return Math.ceil(peak);
    const pow = Math.pow(10, Math.floor(Math.log10(peak)));
    return pow * Math.ceil(peak / pow);
  })();

  const root = svg("svg", { viewBox: `0 0 ${tsWidth} ${tsHeight}`, class: "chart", role: "img" });
  const rootTitle = svg("title");
  rootTitle.textContent = options.title ?? "Série temporal";
  root.append(rootTitle);

  for (let step = 0; step <= 4; step++) {
    const value = (maxVal / 4) * step;
    const y = pad.top + plotHeight - (value / maxVal) * plotHeight;
    root.append(svg("line", { x1: pad.left, x2: tsWidth - pad.right, y1: y, y2: y, class: "chart-grid" }));
    const label = text(options.format ? options.format(value) : String(Math.round(value)), {
      x: pad.left - 8, y: y + 4, class: "chart-axis",
    });
    label.setAttribute("text-anchor", "end");
    root.append(label);
  }

  const xAt = index => points.length === 1
    ? pad.left + plotWidth / 2
    : pad.left + (index / (points.length - 1)) * plotWidth;
  const yAt = value => pad.top + plotHeight - (Math.min(maxVal, Math.max(0, value)) / maxVal) * plotHeight;

  for (let i = visibleIndices.length - 1; i >= 0; i--) {
    const s = visibleIndices[i];
    const coords = points.map((point, index) => `${xAt(index).toFixed(1)},${yAt(point.values[s] ?? 0).toFixed(1)}`);
    if (s === visibleIndices[0] && points.length > 1) {
      const baseY = (pad.top + plotHeight).toFixed(1);
      const firstX = xAt(0).toFixed(1);
      const lastX = xAt(points.length - 1).toFixed(1);
      root.append(svg("path", {
        d: `M${firstX},${baseY} L${coords.join(" L")} L${lastX},${baseY} Z`,
        class: "chart-area chart-area--0",
      }));
    }
    if (points.length > 1) {
      root.append(svg("polyline", {
        fill: "none",
        points: coords.join(" "),
        class: "chart-line chart-line--" + s,
      }));
    }
    const lastIdx = points.length - 1;
    root.append(svg("circle", {
      cx: xAt(lastIdx).toFixed(1),
      cy: yAt(points[lastIdx].values[s] ?? 0).toFixed(1),
      r: 3.5,
      class: "chart-dot chart-dot--" + s,
    }));
  }

  const crosshair = svg("line", {
    x1: pad.left, x2: pad.left, y1: pad.top, y2: pad.top + plotHeight,
    class: "chart-crosshair", hidden: "true",
  });
  root.append(crosshair);

  const focusDots = new Map();
  for (const s of visibleIndices) {
    const dot = svg("circle", { cx: 0, cy: 0, r: 4, class: "chart-focus-dot chart-dot--" + s, hidden: "true" });
    focusDots.set(s, dot);
    root.append(dot);
  }

  const labelIndices = points.length === 1
    ? [0]
    : points.length === 2
      ? [0, 1]
      : [0, Math.floor((points.length - 1) / 2), points.length - 1];
  for (const index of labelIndices) {
    const anchor = index === 0 && points.length > 1 ? "start" : index === points.length - 1 && points.length > 1 ? "end" : "middle";
    const label = text(points[index].label, { x: xAt(index), y: tsHeight - 6, class: "chart-axis" });
    label.setAttribute("text-anchor", anchor);
    root.append(label);
  }

  stage.append(root);

  if (series.length) {
    const legend = document.createElement("ul");
    legend.className = "chart-legend inline-legend";
    for (let i = 0; i < series.length; i++) {
      const item = document.createElement("li");
      item.className = "is-interactive";
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "legend-toggle";
      const active = !state.hidden.has(i);
      btn.setAttribute("aria-pressed", String(active));
      const dot = document.createElement("i");
      dot.className = "series-swatch series-swatch--" + i;
      const label = document.createElement("span");
      label.textContent = series[i].label;
      const current = document.createElement("small");
      current.textContent = series[i].current ?? "";
      btn.append(dot, label, current);
      btn.addEventListener("click", () => {
        if (state.hidden.has(i)) state.hidden.delete(i);
        else if (visibleIndices.length > 1) state.hidden.add(i);
        timeSeries(container, points, options);
      });
      item.append(btn);
      legend.append(item);
    }
    stage.append(legend);
  }

  container.append(stage);
  const tooltip = createTooltip(stage);

  const showAtIndex = (index, clientEvent, pinned = false) => {
    const point = points[index];
    if (!point) return;
    const xSvg = xAt(index);
    crosshair.setAttribute("x1", xSvg.toFixed(1));
    crosshair.setAttribute("x2", xSvg.toFixed(1));
    crosshair.classList.toggle("is-pinned", pinned);
    crosshair.removeAttribute("hidden");
    for (const [s, dot] of focusDots.entries()) {
      dot.setAttribute("cx", xSvg.toFixed(1));
      dot.setAttribute("cy", yAt(point.values[s] ?? 0).toFixed(1));
      dot.removeAttribute("hidden");
    }
    const stageRect = stage.getBoundingClientRect();
    const svgRect = root.getBoundingClientRect();
    const xPx = clientEvent
      ? clientEvent.clientX - stageRect.left
      : (svgRect.width ? (xSvg / tsWidth) * svgRect.width : (xSvg / tsWidth) * (stage.clientWidth || tsWidth));
    const yPx = clientEvent ? clientEvent.clientY - stageRect.top : 46;
    const rows = visibleIndices.map(s => {
      const val = point.values[s] ?? 0;
      return {
        label: series[s]?.label ?? "Série " + (s + 1),
        swatchClass: "series-swatch--" + s,
        value: options.format ? options.format(val) : String(Math.round(val)),
      };
    });
    tooltip.show(
      xPx,
      yPx,
      point.label,
      rows,
      pinned ? "Fixado · clique ou Esc para soltar" : "Clique para fixar · clique na legenda para ocultar",
    );
  };

  const restorePinnedOrHide = () => {
    if (state.pinnedAt !== null) {
      const idx = points.findIndex(p => p.at === state.pinnedAt);
      if (idx >= 0) {
        showAtIndex(idx, undefined, true);
        return;
      }
      state.pinnedAt = null;
    }
    crosshair.setAttribute("hidden", "true");
    for (const dot of focusDots.values()) dot.setAttribute("hidden", "true");
    tooltip.hide();
  };

  const sliceWidth = Math.max(6, plotWidth / Math.max(1, points.length));
  points.forEach((point, index) => {
    const hit = svg("rect", {
      x: Math.max(pad.left, xAt(index) - sliceWidth / 2),
      y: pad.top,
      width: sliceWidth,
      height: plotHeight,
      class: "chart-hit",
    });
    hit.addEventListener("pointerenter", event => showAtIndex(index, event, state.pinnedAt !== null && point.at === state.pinnedAt));
    hit.addEventListener("pointermove", event => showAtIndex(index, event, state.pinnedAt !== null && point.at === state.pinnedAt));
    hit.addEventListener("click", event => {
      const id = point.at ?? index;
      state.pinnedAt = state.pinnedAt === id ? null : id;
      if (state.pinnedAt !== null) showAtIndex(index, event, true);
      else showAtIndex(index, event, false);
    });
    root.append(hit);
  });

  root.addEventListener("pointerleave", restorePinnedOrHide);
  stage.tabIndex = -1;
  stage.addEventListener("keydown", event => {
    if (event.key === "Escape" && state.pinnedAt !== null) {
      state.pinnedAt = null;
      restorePinnedOrHide();
    }
  });
  restorePinnedOrHide();
}
