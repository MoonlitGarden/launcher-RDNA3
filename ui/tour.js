// The tutorial: a guided tour of the window, one part at a time. Each step lights up a real part
// of the window (the rest dims) and a card beside it tells what it does, with Voltar, Próximo and
// Pular. It opens by itself the first time the launcher starts, and again from the ? button in
// the top bar; finishing or skipping it is remembered in localStorage.
//
// A step names the tab (and sub-tab) its part lives on, so the tour walks the tabs itself, and
// a list of selectors: the first one shown is lit. A step whose part is not shown on this system
// (Windows has no Overlay, say) is skipped. Loaded before app.js, which opens it at start; it
// calls app.js's selectTab and selectSubtab only once open.
(() => {
  const KEY = "sixlauncher-tour";
  const $ = (s) => document.querySelector(s);

  const STEPS = [
    { id: "welcome" },
    { id: "play", tab: "game", at: ["#play"] },
    { id: "live", tab: "game", at: ["#live"] },
    { id: "folder", tab: "game", at: ["#game-steps"] },
    { id: "ready", tab: "game", at: [".readiness"] },
    { id: "graphics", tab: "compat", sub: ["settings", "graphics"], at: ["#gfx-tune", "#subtab-settings-graphics"] },
    { id: "compat", tab: "compat", sub: ["settings", "compat"], at: ['.subtabs[data-group="compat"]', "#subtab-settings-compat"] },
    { id: "doctor", tab: "doctor", at: ["#doctor"] },
    { id: "log", tab: "log", at: ["#report-export", "#log"] },
    { id: "tools", at: [".nav-tools"] },
  ];

  const shown = (el) => el && el.getClientRects().length > 0 && !el.closest("[hidden]");
  let layer = null;
  let index = 0;
  let before = null; // the element focused when the tour opened, focused again when it closes

  // Brings the step's tab up and returns its lit element (null: a card in the middle).
  function stage(step) {
    if (step.tab && typeof selectTab === "function") selectTab(step.tab);
    if (step.sub && typeof selectSubtab === "function") selectSubtab(step.sub[0], step.sub[1]);
    for (const sel of step.at || []) {
      const el = $(sel);
      if (shown(el)) return el;
    }
    return null;
  }

  // The steps this window can show: the welcome, and those whose part is there.
  function steps() {
    return STEPS.filter((s) => !s.at || s.at.some((sel) => $(sel)));
  }

  function build() {
    layer = document.createElement("div");
    layer.className = "tour";
    layer.innerHTML =
      '<div class="tour-shade"></div><div class="tour-spot" aria-hidden="true"></div>' +
      '<div class="tour-card" role="dialog" aria-modal="true" aria-labelledby="tour-title" aria-describedby="tour-body">' +
      '<p class="tour-count" id="tour-count"></p><h3 id="tour-title"></h3><p id="tour-body"></p>' +
      '<div class="tour-actions"><button type="button" class="ghost tour-skip" id="tour-skip"></button>' +
      '<span class="tour-nav"><button type="button" class="ghost" id="tour-back"></button>' +
      '<button type="button" class="primary" id="tour-next"></button></span></div></div>';
    document.body.append(layer);
    $("#tour-skip").addEventListener("click", () => close());
    $("#tour-back").addEventListener("click", () => go(index - 1));
    $("#tour-next").addEventListener("click", () => go(index + 1));
    layer.addEventListener("keydown", onKey);
    window.addEventListener("resize", place);
  }

  function onKey(ev) {
    if (ev.key === "Escape") {
      ev.preventDefault();
      close();
    } else if (ev.key === "ArrowRight" && ev.target.tagName !== "INPUT") {
      ev.preventDefault();
      go(index + 1);
    } else if (ev.key === "ArrowLeft") {
      ev.preventDefault();
      go(index - 1);
    } else if (ev.key === "Tab") {
      // Focus stays on the card while the tour is open.
      const list = [...layer.querySelectorAll(".tour-card button:not([hidden])")];
      const i = list.indexOf(document.activeElement);
      const next = ev.shiftKey ? (i <= 0 ? list.length - 1 : i - 1) : (i + 1) % list.length;
      ev.preventDefault();
      list[next].focus();
    }
    // The window's own shortcuts (Ctrl+Enter plays) wait until the tour is closed.
    if (ev.ctrlKey || ev.metaKey) ev.stopPropagation();
  }

  function show() {
    const list = steps();
    const step = list[index];
    const t = I18N.t;
    $("#tour-count").textContent = t("tour.count", { n: index + 1, total: list.length });
    $("#tour-title").textContent = t(`tour.${step.id}.title`);
    $("#tour-body").textContent = t(`tour.${step.id}.body`);
    $("#tour-skip").textContent = t("tour.skip");
    $("#tour-skip").hidden = index === list.length - 1;
    $("#tour-back").textContent = t("tour.back");
    $("#tour-back").hidden = index === 0;
    $("#tour-next").textContent = index === list.length - 1 ? t("tour.done") : index === 0 ? t("tour.start") : t("tour.next");
    place();
  }

  // Lights the step's part and puts the card beside it: below, else above, else in the middle.
  function place() {
    if (!layer) return;
    const step = steps()[index];
    const target = stage(step);
    const spot = layer.querySelector(".tour-spot");
    const card = layer.querySelector(".tour-card");
    const gap = 14;
    const pad = 8;
    const vw = document.documentElement.clientWidth;
    const vh = window.innerHeight;
    layer.classList.toggle("centered", !target);
    if (!target) {
      spot.hidden = true;
      card.style.left = `${Math.max(16, (vw - card.offsetWidth) / 2)}px`;
      card.style.top = `${Math.max(16, (vh - card.offsetHeight) / 2)}px`;
      return;
    }
    target.scrollIntoView({ block: "center", inline: "nearest" });
    const r = target.getBoundingClientRect();
    const top = Math.max(8, r.top - pad);
    const bottom = Math.min(vh - 8, r.bottom + pad);
    spot.hidden = false;
    Object.assign(spot.style, {
      left: `${r.left - pad}px`,
      top: `${top}px`,
      width: `${r.width + pad * 2}px`,
      height: `${Math.max(0, bottom - top)}px`,
    });
    const w = card.offsetWidth;
    const h = card.offsetHeight;
    let y = bottom + gap;
    if (y + h > vh - 16) y = top - gap - h;
    if (y < 16) y = Math.max(16, (vh - h) / 2);
    const x = Math.min(Math.max(16, r.left + r.width / 2 - w / 2), vw - w - 16);
    card.style.left = `${x}px`;
    card.style.top = `${y}px`;
  }

  function go(i) {
    const list = steps();
    if (i < 0) return;
    if (i >= list.length) return close();
    index = i;
    show();
    $("#tour-next").focus();
  }

  function open() {
    if (layer) return;
    before = document.activeElement;
    build();
    index = 0;
    show();
    $("#tour-next").focus();
  }

  // Finished or skipped: remembered, back on Jogo, focus where it was.
  function close() {
    if (!layer) return;
    try { localStorage.setItem(KEY, "done"); } catch { /* private mode: it opens again next time */ }
    window.removeEventListener("resize", place);
    layer.remove();
    layer = null;
    if (typeof selectTab === "function") selectTab("game");
    if (before && document.contains(before)) before.focus();
  }

  const seen = () => {
    try { return localStorage.getItem(KEY) === "done"; } catch { return false; }
  };

  window.Tour = {
    open,
    // At start (app.js, once the window is filled): the first time only.
    firstRun() {
      if (!seen()) open();
    },
  };

  I18N.onChange(() => layer && show());
  document.addEventListener("DOMContentLoaded", () => {
    $("#tour-btn")?.addEventListener("click", open);
  });
})();
