(function recorderInit() {
  const key = "__novidiaLoginRecorder";
  const scope = window;
  if (scope[key])
    return;
  scope[key] = true;
  const clean = (value) => String(value ?? "").replace(/\s+/g, " ").trim().slice(0, 160);
  const cssEscape = (value) => {
    if (typeof CSS !== "undefined" && typeof CSS.escape === "function")
      return CSS.escape(value);
    return value.replace(/[^a-zA-Z0-9_-]/g, (character) => `\\${character}`);
  };
  const cssPath = (element) => {
    if (!element)
      return;
    if (element.id)
      return `#${cssEscape(element.id)}`;
    const testid = element.getAttribute("data-testid") ?? element.getAttribute("data-test-id");
    if (testid)
      return `[data-testid="${testid.replace(/\\/g, "\\\\").replace(/"/g, "\\\"")}"]`;
    const parts = [];
    let node = element;
    while (node && node.nodeType === 1 && parts.length < 8) {
      let part = node.tagName.toLowerCase();
      if (node.id) {
        parts.unshift(`#${cssEscape(node.id)}`);
        break;
      }
      const parent = node.parentElement;
      if (parent) {
        const siblings = Array.from(parent.children).filter((child) => child.tagName === node.tagName);
        if (siblings.length > 1)
          part += `:nth-of-type(${siblings.indexOf(node) + 1})`;
      }
      parts.unshift(part);
      node = parent;
    }
    return parts.join(" > ");
  };
  const interactive = (element) => element?.closest('button, a, input, select, textarea, label, summary, [role="button"], [role="link"], [role="tab"], [role="checkbox"], [role="radio"], [aria-label]') ?? element;
  const describe = (element) => {
    if (!element)
      return;
    const rect = element.getBoundingClientRect();
    return {
      selector: cssPath(element),
      id: element.id || undefined,
      name: element.getAttribute("name") || undefined,
      testid: element.getAttribute("data-testid") || element.getAttribute("data-test-id") || undefined,
      aria: element.getAttribute("aria-label") || undefined,
      placeholder: element.getAttribute("placeholder") || undefined,
      text: clean(element.innerText || element.textContent),
      tag: element.tagName.toLowerCase(),
      type: (element.getAttribute("type") || "").toLowerCase(),
      role: element.getAttribute("role") || undefined,
      x: Math.round(rect.x + rect.width / 2),
      y: Math.round(rect.y + rect.height / 2),
      url: location.href
    };
  };
  const send = (step) => {
    try {
      scope.__novidiaLoginStep?.(JSON.stringify(step));
    } catch {}
  };
  let pending;
  const flush = () => {
    if (!pending)
      return;
    const current = pending;
    pending = undefined;
    if (!current.target)
      return;
    send({ kind: "fill", target: current.target, value: current.value, secret: current.secret });
  };
  window.addEventListener("click", (event) => {
    if (!event.isTrusted)
      return;
    flush();
    const element = interactive(event.target instanceof Element ? event.target : null);
    const target = describe(element);
    if (target)
      send({ kind: "click", target });
  }, true);
  window.addEventListener("input", (event) => {
    if (!event.isTrusted)
      return;
    const element = event.target;
    if (!(element instanceof HTMLInputElement || element instanceof HTMLTextAreaElement || element.isContentEditable))
      return;
    const secret = element instanceof HTMLInputElement && element.type === "password";
    pending = { target: describe(element), value: element.value, secret };
  }, true);
  window.addEventListener("change", (event) => {
    if (!event.isTrusted)
      return;
    const element = event.target;
    if (element instanceof HTMLSelectElement) {
      flush();
      const target = describe(element);
      if (target)
        send({ kind: "select", target, value: element.value });
      return;
    }
    flush();
  }, true);
  window.addEventListener("blur", () => flush(), true);
  window.addEventListener("keydown", (event) => {
    if (!event.isTrusted)
      return;
    if (event.key !== "Enter")
      return;
    flush();
    const target = describe(event.target instanceof Element ? event.target : null);
    if (target)
      send({ kind: "press", target, key: "Enter" });
  }, true);
  window.addEventListener("pagehide", () => flush(), true);
});
