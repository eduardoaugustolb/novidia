export function createNotice(render, duration = 5000) {
  const pending = new Map();
  let transient = "";
  let timer;

  function update() {
    clearTimeout(timer);
    const active = [...pending.values()].at(-1);
    render(active ?? transient);
    if (!active && transient) {
      timer = setTimeout(() => {
        transient = "";
        render("");
      }, duration);
    }
  }

  return {
    show(message) {
      transient = message || "";
      update();
    },
    pending(key, message) {
      if (pending.get(key) === message) return;
      pending.set(key, message);
      update();
    },
    clear(key) {
      if (pending.delete(key)) update();
    },
  };
}
