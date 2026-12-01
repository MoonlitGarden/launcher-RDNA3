// SixLauncher's languages. The window starts in the system's language (navigator.languages,
// which WebKitGTK takes from LANG / LANGUAGE) and the player can pick another one in the top
// bar; the choice is kept in localStorage, like the theme. Each language is one file in
// locales/ that calls I18N.add(code, {key: text}); pt-BR is the source and has every key,
// and a key missing from a language falls back to English, then to Portuguese.
//
// In the page: data-i18n="key" sets the text, data-i18n-attr="placeholder:key;title:key"
// sets attributes. In app.js: t("key", {name: value}) with {name} placeholders, or
// I18N.text(el, "key", vars) for a message that should follow a later change of language
// (I18N.raw(el, text) for text that is not ours: a path, a game's name, an error).
// A placeholder's value may itself be {k: "key", v: vars}, translated when shown.
//
// Loaded in <head>, before the locales and app.js.
(() => {
  const KEY = "sixlauncher-lang";

  // The most spoken languages in the world (native + second-language speakers), each named
  // in itself, with the flag of a country where it is spoken (img/flags, from flag-icons, as on
  // the site). dir: "rtl" for the scripts written right to left.
  const LANGS = [
    { code: "en", name: "English", flag: "us" },
    { code: "zh-CN", name: "简体中文", flag: "cn" },
    { code: "hi", name: "हिन्दी", flag: "in" },
    { code: "es", name: "Español", flag: "es" },
    { code: "ar", name: "العربية", flag: "sa", dir: "rtl" },
    { code: "fr", name: "Français", flag: "fr" },
    { code: "bn", name: "বাংলা", flag: "bd" },
    { code: "pt-BR", name: "Português (Brasil)", flag: "br" },
    { code: "ru", name: "Русский", flag: "ru" },
    { code: "ur", name: "اردو", flag: "pk", dir: "rtl" },
    { code: "id", name: "Bahasa Indonesia", flag: "id" },
    { code: "de", name: "Deutsch", flag: "de" },
    { code: "ja", name: "日本語", flag: "jp" },
    { code: "tr", name: "Türkçe", flag: "tr" },
    { code: "ko", name: "한국어", flag: "kr" },
  ];
  const SOURCE = "pt-BR";
  const dicts = {};
  const listeners = [];
  const varsOf = new WeakMap();

  const stored = () => {
    try { return localStorage.getItem(KEY); } catch { return null; }
  };

  // The best of our languages for a list of BCP 47 tags: the exact tag, then the same
  // base language (pt-PT -> pt-BR, zh-TW -> zh-CN, es-MX -> es), else English.
  function pick(prefs) {
    const codes = LANGS.map((l) => l.code);
    for (const raw of prefs) {
      if (!raw) continue;
      const tag = raw.replace("_", "-").split(".")[0];
      const exact = codes.find((c) => c.toLowerCase() === tag.toLowerCase());
      if (exact) return exact;
      const base = tag.split("-")[0].toLowerCase();
      const same = codes.find((c) => c.split("-")[0].toLowerCase() === base);
      if (same) return same;
    }
    return "en";
  }

  const system = () => pick(navigator.languages?.length ? navigator.languages : [navigator.language]);

  const I18N = {
    langs: LANGS,
    lang: SOURCE,
    // "auto" (follow the system) or a code the player picked.
    choice: "auto",

    add(code, dict) {
      dicts[code] = dict;
    },

    t(key, vars) {
      let s = dicts[I18N.lang]?.[key] ?? dicts.en?.[key] ?? dicts[SOURCE]?.[key] ?? key;
      if (vars) {
        s = s.replace(/\{(\w+)\}/g, (m, k) => {
          if (!(k in vars)) return m;
          const v = vars[k];
          return v && typeof v === "object" && "k" in v ? I18N.t(v.k, v.v) : String(v);
        });
      }
      return s;
    },

    // Sets an element's text from a key, and keeps the key so a change of language redraws it.
    text(el, key, vars) {
      el.dataset.i18n = key;
      if (vars) varsOf.set(el, vars);
      else varsOf.delete(el);
      el.textContent = I18N.t(key, vars);
    },

    // Sets text that is not translated, so a change of language leaves it alone.
    raw(el, text) {
      delete el.dataset.i18n;
      varsOf.delete(el);
      el.textContent = text;
    },

    // For Intl: the language with Latin digits, so the scores and bars read the same in
    // every language.
    locale() {
      return `${I18N.lang}-u-nu-latn`;
    },

    dir() {
      return LANGS.find((l) => l.code === I18N.lang)?.dir || "ltr";
    },

    // Translates every marked element under root.
    apply(root = document) {
      const t = I18N.t;
      for (const el of root.querySelectorAll("[data-i18n]")) el.textContent = t(el.dataset.i18n, varsOf.get(el));
      for (const el of root.querySelectorAll("[data-i18n-attr]")) {
        for (const pair of el.dataset.i18nAttr.split(";")) {
          const [attr, key] = pair.split(":").map((s) => s.trim());
          if (attr && key) el.setAttribute(attr, t(key));
        }
      }
    },

    // Switches the language ("auto" follows the system), translates the page and tells
    // app.js so it can redraw what it built.
    set(choice) {
      I18N.choice = choice && choice !== "auto" && LANGS.some((l) => l.code === choice) ? choice : "auto";
      I18N.lang = I18N.choice === "auto" ? system() : I18N.choice;
      try {
        if (I18N.choice === "auto") localStorage.removeItem(KEY);
        else localStorage.setItem(KEY, I18N.choice);
      } catch { /* private mode: keep it for this run */ }
      const root = document.documentElement;
      root.lang = I18N.lang;
      root.dir = I18N.dir();
      if (document.readyState !== "loading") I18N.apply();
      for (const fn of listeners) fn(I18N.lang);
    },

    onChange(fn) {
      listeners.push(fn);
    },

    flagSrc(code) {
      return `img/flags/${LANGS.find((l) => l.code === code)?.flag || "us"}.svg`;
    },
  };


  // The language menu, as on the site: closed, only the flag of the language in use; open, each
  // language with its flag and own name, and "system language" first.
  function mountPicker() {
    const btn = document.getElementById("lang-btn");
    const menu = document.getElementById("lang-menu");
    if (!btn || !menu) return;
    const flag = document.getElementById("lang-flag");

    const item = (value, code, label, sub, l) => {
      const b = document.createElement("button");
      b.type = "button";
      b.setAttribute("role", "menuitemradio");
      b.dataset.lang = value;
      const img = document.createElement("img");
      img.className = "flag";
      img.src = I18N.flagSrc(code);
      img.alt = "";
      img.width = 22;
      img.height = 16;
      const span = document.createElement("span");
      span.textContent = label;
      if (l) {
        span.lang = l.code;
        span.dir = l.dir || "ltr";
      }
      if (sub) {
        const small = document.createElement("small");
        small.textContent = sub;
        span.append(small);
      }
      b.append(img, span);
      b.setAttribute("aria-checked", String(value === I18N.choice));
      return b;
    };

    function render() {
      const sys = LANGS.find((l) => l.code === system());
      const sep = document.createElement("hr");
      sep.className = "lang-sep";
      menu.replaceChildren(item("auto", sys.code, I18N.t("lang.auto"), sys.name), sep, ...LANGS.map((l) => item(l.code, l.code, l.name, "", l)));
      flag.src = I18N.flagSrc(I18N.lang);
      flag.alt = LANGS.find((l) => l.code === I18N.lang)?.name || "";
    }
    const items = () => [...menu.querySelectorAll("[data-lang]")];
    function open() {
      menu.hidden = false;
      btn.setAttribute("aria-expanded", "true");
      (menu.querySelector('[aria-checked="true"]') || items()[0]).focus();
    }
    function close(focusBtn) {
      if (menu.hidden) return;
      menu.hidden = true;
      btn.setAttribute("aria-expanded", "false");
      if (focusBtn) btn.focus();
    }
    btn.addEventListener("click", (e) => {
      e.stopPropagation();
      if (menu.hidden) open();
      else close();
    });
    menu.addEventListener("click", (e) => {
      e.stopPropagation();
      const b = e.target.closest("[data-lang]");
      if (!b) return;
      I18N.set(b.dataset.lang);
      close(true);
    });
    menu.addEventListener("keydown", (e) => {
      const list = items();
      const i = list.indexOf(document.activeElement);
      if (e.key === "ArrowDown") { e.preventDefault(); list[(i + 1) % list.length].focus(); }
      else if (e.key === "ArrowUp") { e.preventDefault(); list[(i - 1 + list.length) % list.length].focus(); }
      else if (e.key === "Home") { e.preventDefault(); list[0].focus(); }
      else if (e.key === "End") { e.preventDefault(); list[list.length - 1].focus(); }
      else if (e.key === "Tab") close();
    });
    document.addEventListener("click", () => close());
    document.addEventListener("keydown", (e) => { if (e.key === "Escape") close(true); });
    I18N.onChange(render);
    render();
  }

  window.I18N = I18N;
  window.t = I18N.t;

  // Set the language before the body is drawn (no flash of Portuguese); the locales load
  // after this file, so the page is translated once they are in.
  const saved = stored();
  I18N.choice = saved && LANGS.some((l) => l.code === saved) ? saved : "auto";
  I18N.lang = I18N.choice === "auto" ? system() : I18N.choice;
  document.documentElement.lang = I18N.lang;
  document.documentElement.dir = I18N.dir();
  document.addEventListener("DOMContentLoaded", () => {
    I18N.apply();
    mountPicker();
  });
})();
