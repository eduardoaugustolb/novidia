// O menu mantém o foco na opção ativa e devolve-o ao gatilho ao confirmar ou cancelar.
export function createPicker(root, onChange) {
  const trigger = root.querySelector("button");
  const valueLabel = trigger.querySelector("[data-value]");
  const list = root.querySelector('[role="listbox"]');
  let options = [];
  let value = "";

  const close = (restoreFocus = false) => {
    if (list.hidden) return;
    list.hidden = true;
    trigger.setAttribute("aria-expanded", "false");
    if (restoreFocus) trigger.focus();
  };

  const select = next => {
    const option = options.find(option => option.value === next);
    if (!option) return;
    value = next;
    valueLabel.textContent = option.label;
    for (const item of list.children) item.setAttribute("aria-selected", String(item.dataset.value === value));
  };

  const open = () => {
    if (!options.length) return;
    list.hidden = false;
    trigger.setAttribute("aria-expanded", "true");
    (list.querySelector('[aria-selected="true"]') ?? list.firstElementChild)?.focus();
  };
  trigger.addEventListener("click", () => list.hidden ? open() : close(true));
  trigger.addEventListener("keydown", event => {
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      open();
    }
  });
  list.addEventListener("keydown", event => {
    const items = [...list.children];
    const index = items.indexOf(document.activeElement);
    if (event.key === "Escape") {
      event.preventDefault();
      close(true);
      return;
    }
    if (!["ArrowUp", "ArrowDown", "Home", "End"].includes(event.key)) return;
    event.preventDefault();
    const target = event.key === "Home" ? 0 : event.key === "End" ? items.length - 1
      : (index + (event.key === "ArrowDown" ? 1 : -1) + items.length) % items.length;
    items[target]?.focus();
  });
  root.addEventListener("focusout", event => {
    if (!root.contains(event.relatedTarget)) close();
  });
  document.addEventListener("pointerdown", event => {
    if (!root.contains(event.target)) close();
  });

  return {
    get value() { return value; },
    select,
    setOptions(next) {
      const wasOpen = !list.hidden;
      const focusedValue = document.activeElement?.dataset.value;
      options = next;
      list.replaceChildren(...next.map(option => {
        const item = document.createElement("button");
        item.type = "button";
        item.tabIndex = -1;
        item.setAttribute("role", "option");
        item.dataset.value = option.value;
        const preview = option.preview?.();
        if (preview) {
          preview.setAttribute("aria-hidden", "true");
          item.append(preview);
        }
        item.append(document.createTextNode(option.label));
        item.addEventListener("click", () => {
          select(option.value);
          close(true);
          onChange();
        });
        return item;
      }));
      select(next.some(option => option.value === value) ? value : next[0]?.value);
      if (wasOpen) {
        list.hidden = false;
        trigger.setAttribute("aria-expanded", "true");
        ([...list.children].find(item => item.dataset.value === focusedValue)
          ?? list.querySelector('[aria-selected="true"]'))?.focus();
      }
    },
  };
}
