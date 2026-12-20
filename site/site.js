"use strict";

const $ = selector => document.querySelector(selector);
const params = new URLSearchParams(location.search);
const fr = (params.get("lang") || navigator.language).startsWith("fr");
const t = (en, french) => fr ? french : en;
if (fr) {
  document.documentElement.lang = "fr";
  document.title = "Taskless pour Windows 11";
  for (const root of [document, $("#dock-options").content]) {
    root.querySelectorAll("[data-fr]").forEach(el => { el.textContent = el.dataset.fr });
    root.querySelectorAll("[data-fr-label]").forEach(el => el.setAttribute("aria-label", el.dataset.frLabel));
    root.querySelectorAll("[data-fr-placeholder]").forEach(el => { el.placeholder = el.dataset.frPlaceholder });
  }
  Object.assign($("#language"), { lang: "en", hreflang: "en", href: "?lang=en", textContent: "EN" });
}

const panel = $("#panel"), body = $("#body"), dock = $(".dock"), hint = $("#hint");
const popover = $("#topbar-popover"), popoverBody = $("#popover-body");
const initialHint = hint.textContent;
const icons = [...dock.querySelectorAll("button")];

if (fr) {
  $("#language").setAttribute("aria-label", "English");
  document.querySelectorAll("[data-fr-alt]").forEach(el => { el.alt = el.dataset.frAlt });
}
const desktop = $("#desktop"), intro = $(".intro"), reduced = matchMedia("(prefers-reduced-motion: reduce)");
const defaultZoom = 1.52;
const states = {
  smoked: false,
  zoom: defaultZoom,
  night: false,
  autoUpdate: true,
  speeds: { general: 3, windows: 0, dock: 0, panels: 0, alttab: 0 },
};
const panelTitles = {
  hardware: () => t("Hardware activity", "Activité matérielle"),
  calendar: () => t("Clock & calendar", "Horloge et calendrier"),
  photo: () => "Coast.jpg",
};
const labelOf = id => panelTitles[id]?.() || document.querySelector('[data-open="' + id + '"][aria-label]')?.getAttribute("aria-label") || "";
let active, opener, cleanup, tourIndex, transition, exampleValue;
let popKind, popTab, popOpener, popCleanup, popHwHandle, popTransition;
const animate = (el, frames, duration, delay = 0) => {
  if (!reduced.matches) return el.animate(frames, { duration, delay, easing: "cubic-bezier(.18,.79,.27,1)" });
};
function element(parent, tag, content, className) {
  const node = document.createElement(tag);
  if (content !== undefined) node.textContent = content;
  if (className) node.className = className;
  parent.append(node);
  return node;
}

function choices(labels, choose, initial) {
  const row = element(body, "div", undefined, "chips");
  function mark(index) {
    [...row.children].forEach((el, i) => el.setAttribute("aria-pressed", i === index));
  }
  labels.forEach((text, index) => {
    const button = element(row, "button", text);
    button.type = "button";
    button.onclick = () => {
      if (initial !== undefined) mark(index);
      choose(index);
    };
  });
  if (initial !== undefined) mark(initial);
}

// A small browser example, with no access to the visitor's Windows index.
function calculation(query) {
  const match = /^=?\s*(-?\d+(?:[.,]\d+)?)\s*([+\-*/×÷])\s*(-?\d+(?:[.,]\d+)?)\s*(%)?$/.exec(query);
  if (!match) return;
  const a = Number(match[1].replace(",", "."));
  const op = match[2];
  let b = Number(match[3].replace(",", "."));
  if (match[4]) b *= ("+-".includes(op) ? a : 1) / 100;
  const result = op === "+" ? a + b : op === "-" ? a - b : "/÷".includes(op) ? a / b : a * b;
  if (Number.isFinite(result)) return result.toLocaleString(fr ? "fr" : "en", { maximumFractionDigits: 8, useGrouping: false });
}

// The preview uses local examples. Choosing an item opens another demo.
function search(start, query) {
  const input = element(body, "input", undefined, "find");
  input.type = "search";
  input.maxLength = 100;
  input.autocomplete = "off";
  input.placeholder = t("Search apps and files", "Applications et fichiers");
  input.setAttribute("aria-label", input.placeholder);
  const examples = start ? ["Photos", "Taskless", "Coast"] : ["Photos", t("> sound", "> son"), "200 - 10%"];
  choices(examples, index => { input.value = examples[index]; update(); input.focus(); input.select() });
  const results = element(body, "div");
  results.setAttribute("aria-live", "polite");
  const apps = [
    ["Photos", "photo", "switch"],
    [t("Music", "Musique"), "sound", "sound"],
    ["Taskless", "settings", "settings"],
    [t("Displays", "Écrans"), "displays", "displays"],
    [t("Calculator", "Calculatrice"), "calc", "search"],
    [t("Connections", "Connexions"), "control", "control"],
  ];
  const commands = [
    [t("Sound settings", "Paramètres audio"), "sound", "sound", "sound son audio volume"],
    [t("Taskless settings", "Réglages de Taskless"), "settings", "settings", "taskless settings dock"],
    [t("Wi-Fi networks", "Réseaux Wi-Fi"), "control", "control", "wifi wi-fi bluetooth"],
    [t("Display settings", "Paramètres d’affichage"), "displays", "displays", "display screen ecran écran"],
  ];
  let selected = 0;
  function select(index) {
    const rows = [...results.children];
    if (!rows.length || !rows[0].matches("button")) return;
    selected = (index + rows.length) % rows.length;
    rows.forEach((row, i) => row.classList.toggle("current", i === selected));
    rows[selected].scrollIntoView({ block: "nearest", behavior: "instant" });
  }
  function update() {
    const q = input.value.toLocaleLowerCase().trim();
    const answer = !start && calculation(q);
    let list;
    if (!start && q.startsWith(">")) {
      list = commands.filter(([name, , , keys]) => (name.toLowerCase() + " " + keys).includes(q.slice(1).trim()))
        .map(([name, id, icon]) => [name, id, icon, t("Command", "Commande")]);
    } else if (answer) {
      list = [[answer, "answer", "search", t("Use result", "Utiliser le résultat")]];
    } else {
      const files = q.length < 2 ? [] : [["Coast.jpg", "photo", "start", t("File", "Fichier")], ["Photos", "photo", "start", t("Folder", "Dossier")]];
      list = [...apps, ...files].filter(([name]) => name.toLowerCase().includes(q));
    }
    selected = 0;
    results.replaceChildren();
    results.classList.toggle("list-grid", start && !q);
    if (!list.length) element(results, "p", t("No sample matches. Try an example above.", "Aucun résultat. Essayez un exemple ci-dessus."), "detail");
    list.forEach(([name, mode, icon, kind], i) => {
      const row = element(results, "button", undefined, "line result");
      row.type = "button";
      if (!i && !(start && !q)) row.classList.add("current");
      row.innerHTML = '<svg aria-hidden="true"><use href="dock.svg#' + icon + '"/></svg>';
      element(row, "strong", name);
      element(row, "span", kind || "Application");
      row.onclick = () => {
        if (mode === "answer") {
          results.replaceChildren();
          element(results, "p", input.value + " = " + answer, "detail");
          input.value = answer;
          input.focus();
          input.setSelectionRange(answer.length, answer.length);
        } else if (mode === "calc") {
          if (start) return openPanel("search", "200 - 10%");
          input.value = "200 - 10%";
          update(); input.focus(); input.select();
        } else openPanel(mode);
      };
      animate(row, [{ opacity: 0, transform: "translateY(4px)" }, { opacity: 1, transform: "none" }], 135);
    });
  }
  input.oninput = update;
  input.onkeydown = e => {
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault(); select(selected + (e.key === "ArrowDown" ? 1 : -1));
    } else if (e.key === "Enter") results.querySelectorAll("button")[selected]?.click();
  };
  input.value = query ?? (start ? "" : "Photos");
  update();
  if (tourIndex === undefined && !matchMedia("(pointer:coarse)").matches) {
    input.focus({ preventScroll: true }); input.select();
  }
}

function theme(night) {
  states.night = night;
  desktop.classList.toggle("night", night);
  $("#theme").setAttribute("aria-pressed", night);
  $("#theme use").setAttribute("href", night ? "#sun" : "#moon");
  const toggle = $("#night-option");
  if (toggle) toggle.checked = night;
}
$("#theme").onclick = () => theme(!states.night);
for (let i = 1; i <= 86; i++) {
  const star = element($(".stars"), "i");
  star.style.cssText = "top:" + (i * i * 73 % 475) / 10 + "%;left:" + (i * 833 % 999) / 10 + "%;opacity:" + (.2 + i % 8 / 10);
}
document.addEventListener("taskless:brightness", e => {
  $(".sky").style.setProperty("--light", .35 + e.detail * .0087);
});

function settings() {
  body.append($("#dock-options").content.cloneNode(true));
  const preview = $(".preview-dock");
  const items = icons.map(icon => {
    const item = element(preview, "span");
    item.append(icon.querySelector("svg").cloneNode(true));
    return item;
  });
  const middle = (items.length - 1) / 2;
  const range = $("#zoom-level"), amount = $(".zoom-label output");
  const less = $(".zoom-track button:first-child"), more = $(".zoom-track button:last-child");
  const glass = $("#smoke-option"), night = $("#night-option");
  const reset = $(".reset-dock");
  const searchInput = $("#settings-search");
  const searchResults = $("#set-results");
  const tabsBar = $(".set-tabs");
  const tabBtns = [...tabsBar.querySelectorAll("[role=tab]")];
  const pages = [...body.querySelectorAll(".set-page")];
  const pagesWrap = $(".set-pages");
  const sectionOrder = ["dock", "animations", "updates"];
  let currentTab = "dock";

  const format = new Intl.NumberFormat(fr ? "fr" : "en", { minimumFractionDigits: 2, maximumFractionDigits: 2 });
  const show = center => spreadIcons(preview, items, center, states.zoom - 1);
  function setZoom(value) {
    range.value = value;
    states.zoom = range.valueAsNumber;
    range.style.setProperty("--fill", 100 * (states.zoom - range.min) / (range.max - range.min) + "%");
    amount.value = format.format(states.zoom) + "×";
    range.setAttribute("aria-valuetext", amount.value);
    less.disabled = states.zoom <= +range.min;
    more.disabled = states.zoom >= +range.max;
    show(middle);
  }
  function setGlass(smoked) {
    states.smoked = glass.checked = smoked;
    for (const shelf of [dock, preview]) shelf.classList.toggle("smoked", smoked);
  }
  function changeZoom(value) {
    setZoom(value);
    magnify(middle);
    resetZoom(520);
  }
  setGlass(states.smoked);
  setZoom(states.zoom);
  night.checked = states.night;
  glass.onchange = () => setGlass(glass.checked);
  night.onchange = () => theme(night.checked);
  range.oninput = () => changeZoom(range.value);
  less.onclick = () => changeZoom(states.zoom - .1);
  more.onclick = () => changeZoom(states.zoom + .1);
  preview.onpointermove = event => {
    if (reduced.matches) return;
    const rect = preview.getBoundingClientRect();
    show(Math.max(0, Math.min(items.length - 1, (event.clientX - rect.left) / rect.width * items.length - .5)));
  };
  preview.onpointerleave = () => show(middle);

  // Per-animation speed controls matching Taskless's [animations] sliders.
  const generalSteps = [
    { label: t("Off", "Désactivées"), factor: 0 },
    { label: "0.5×", factor: 0.5 },
    { label: "0.75×", factor: 0.75 },
    { label: "1×", factor: 1 },
    { label: "1.5×", factor: 1.5 },
    { label: "2×", factor: 2 },
  ];
  const kindSteps = [
    { label: "Auto", factor: null },
    { label: "0.5×", factor: 0.5 },
    { label: "0.75×", factor: 0.75 },
    { label: "1×", factor: 1 },
    { label: "1.5×", factor: 1.5 },
    { label: "2×", factor: 2 },
  ];
  const animRows = [
    { key: "general", label: t("General speed", "Vitesse générale"), steps: generalSteps },
    { key: "windows", label: t("Windows (minimize & restore)", "Fenêtres (réduction et retour)"), steps: kindSteps },
    { key: "dock", label: "Dock", steps: kindSteps },
    { key: "panels", label: t("Panels & settings", "Panneaux et réglages"), steps: kindSteps },
    { key: "alttab", label: "Alt + Tab", steps: kindSteps },
  ];
  const animList = $("#anim-list");
  const animChip = $(".anim-chip");
  const animTrack = $(".anim-track");
  let chipAnim;

  function activeFactor(key) {
    const gen = generalSteps[states.speeds.general].factor;
    if (key === "general") return gen;
    const own = kindSteps[states.speeds[key]].factor;
    return own === null ? gen : own;
  }

  function playSpeedDemo(key = "panels") {
    chipAnim?.cancel();
    const factor = activeFactor(key);
    const travel = Math.max(40, (animTrack?.clientWidth || 220) - 44);
    if (reduced.matches || factor === 0) {
      animChip.style.transform = `translateX(${travel}px)`;
      setTimeout(() => { if (animChip.isConnected) animChip.style.transform = "none"; }, 220);
      return;
    }
    const ms = Math.round(420 / factor);
    chipAnim = animChip.animate(
      [{ transform: "translateX(0)" }, { transform: `translateX(${travel}px)` }, { transform: "translateX(0)" }],
      { duration: ms * 2, easing: "cubic-bezier(.2,.8,.25,1)" }
    );
  }
  $(".anim-play").onclick = () => playSpeedDemo("general");

  const speedControls = [];
  function renderSpeeds() {
    animList.replaceChildren();
    speedControls.length = 0;
    for (const item of animRows) {
      const row = element(animList, "div", undefined, "anim-row");
      const id = "speed-" + item.key;
      const lbl = element(row, "label", item.label);
      lbl.htmlFor = id;
      const out = element(row, "output");
      out.htmlFor = id;
      const input = element(row, "input");
      input.id = id;
      input.type = "range";
      input.min = "0";
      input.max = String(item.steps.length - 1);
      input.step = "1";
      input.value = String(states.speeds[item.key]);
      const sync = () => {
        const idx = input.valueAsNumber;
        states.speeds[item.key] = idx;
        const step = item.steps[idx];
        const text = item.key !== "general" && step.factor === null
          ? `${step.label} (${generalSteps[states.speeds.general].label})`
          : fr ? step.label.replace(".", ",") : step.label;
        out.value = text;
        input.setAttribute("aria-valuetext", text);
      };
      input.oninput = () => {
        sync();
        if (item.key === "general") speedControls.forEach(fn => fn());
        playSpeedDemo(item.key);
      };
      sync();
      speedControls.push(sync);
    }
  }
  renderSpeeds();

  // Built-in GitHub Releases update checker interactive preview.
  const updAuto = $("#upd-auto");
  const updBtn = $("#upd-check");
  const updStatus = $("#upd-status");
  let updTimer, updStep = 0;
  updAuto.checked = states.autoUpdate;
  updAuto.onchange = () => { states.autoUpdate = updAuto.checked };
  updBtn.onclick = () => {
    clearTimeout(updTimer);
    updBtn.disabled = true;
    updStatus.hidden = false;
    updStatus.textContent = t("Checking GitHub Releases…", "Vérification sur GitHub Releases…");
    updTimer = setTimeout(() => {
      updBtn.disabled = false;
      updStep += 1;
      if (updStep % 2 === 1) {
        updStatus.textContent = t(
          "Taskless 0.2.1 is the latest published release (browser demo).",
          "Taskless 0.2.1 est la dernière version publiée (démo navigateur)."
        );
      } else {
        updStatus.innerHTML = t(
          'Example update notice: when a newer version publishes on <a href="https://github.com/raph559/Taskless/releases" target="_blank" rel="noopener">GitHub Releases</a>, Settings links directly to the signed-off release and installer.',
          'Exemple de notification : dès qu’une nouvelle version est publiée sur <a href="https://github.com/raph559/Taskless/releases" target="_blank" rel="noopener">GitHub Releases</a>, les réglages affichent un lien direct vers les notes et l’installateur.'
        );
      }
    }, reduced.matches ? 0 : 420);
  };

  function switchTab(next, animateSlide = true, focusTab = false) {
    if (!sectionOrder.includes(next)) return;
    const prevIdx = sectionOrder.indexOf(currentTab);
    const nextIdx = sectionOrder.indexOf(next);
    const dir = nextIdx >= prevIdx ? 1 : -1;
    currentTab = next;
    tabsBar.style.setProperty("--set-tab", nextIdx);
    tabBtns.forEach((btn, i) => {
      const sel = i === nextIdx;
      btn.setAttribute("aria-selected", sel);
      btn.tabIndex = sel ? 0 : -1;
    });
    pages.forEach(p => { p.hidden = p.dataset.setPage !== next });
    const activePage = pages[nextIdx];
    if (animateSlide && prevIdx !== nextIdx) {
      animate(activePage, [
        { opacity: 0, transform: `translateY(${dir * 12}px)` },
        { opacity: 1, transform: "none" },
      ], 210);
    }
    if (focusTab) tabBtns[nextIdx].focus({ preventScroll: true });
  }

  tabBtns.forEach(btn => {
    btn.onclick = () => {
      if (searchInput.value) {
        searchInput.value = "";
        updateSearch();
      }
      switchTab(btn.dataset.setTab, true);
    };
    btn.onkeydown = e => {
      const idx = sectionOrder.indexOf(currentTab);
      if (e.key === "ArrowRight" || e.key === "ArrowLeft") {
        e.preventDefault();
        const next = sectionOrder[(idx + (e.key === "ArrowRight" ? 1 : -1) + sectionOrder.length) % sectionOrder.length];
        switchTab(next, true, true);
      }
    };
  });

  const searchIndex = [
    { tab: "dock", focus: "#zoom-level", title: t("Magnification", "Agrandissement"), desc: t("Dock icon hover zoom curve", "Courbe de zoom des icônes du dock"), keys: "zoom magnification agrandissement dock icons" },
    { tab: "dock", focus: "#smoke-option", title: t("Smoked glass", "Verre fumé"), desc: t("Darker translucent dock finish", "Finition verre sombre translucide"), keys: "glass smoked frosted verre fume" },
    { tab: "dock", focus: "#night-option", title: t("Night on the coast", "Nuit sur la côte"), desc: t("Switch demo lighting between day and night", "Basculer l’éclairage jour ou nuit"), keys: "night dark theme nuit sombre" },
    { tab: "animations", focus: "#speed-general", title: t("General animation speed", "Vitesse générale des animations"), desc: t("Off or 0.5× to 2× across Taskless", "Désactivées ou de 0,5× à 2×"), keys: "speed animation vitesse general off" },
    { tab: "animations", focus: "#speed-windows", title: t("Window minimize & restore speed", "Vitesse des fenêtres"), desc: t("Independent speed for Genie and Scale", "Vitesse propre pour Génie et Échelle"), keys: "minimize window genie scale fenetre reduction" },
    { tab: "animations", focus: "#speed-alttab", title: t("Alt + Tab speed", "Vitesse Alt + Tab"), desc: t("Independent speed for Cards, Icons and Stage", "Vitesse propre pour Cartes, Icônes et Scène"), keys: "alt tab stage switcher scene vitesse" },
    { tab: "updates", focus: "#upd-check", title: t("Check for updates", "Vérifier les mises à jour"), desc: t("Quiet GitHub Releases check with installer link", "Vérification GitHub Releases avec lien installateur"), keys: "update release github installer version mise a jour" },
  ];

  function updateSearch() {
    const q = searchInput.value.trim().toLowerCase();
    if (!q) {
      searchResults.hidden = true;
      searchResults.replaceChildren();
      pagesWrap.hidden = false;
      return;
    }
    pagesWrap.hidden = true;
    searchResults.hidden = false;
    searchResults.replaceChildren();
    const hits = searchIndex.filter(item =>
      (item.title + " " + item.desc + " " + item.keys).toLowerCase().includes(q)
    );
    if (!hits.length) {
      element(searchResults, "p", t("No matching settings. Try \"speed\", \"glass\" or \"update\".", "Aucun réglage trouvé. Essayez « vitesse », « verre » ou « mise à jour »."), "detail");
      return;
    }
    const sectionNames = {
      dock: "Dock",
      animations: "Animations",
      updates: t("Updates", "Mises à jour"),
    };
    for (const hit of hits) {
      const btn = element(searchResults, "button", undefined, "set-hit");
      btn.type = "button";
      const copy = element(btn, "span");
      element(copy, "strong", hit.title);
      element(copy, "small", hit.desc);
      element(btn, "em", sectionNames[hit.tab]);
      btn.onclick = () => {
        searchInput.value = "";
        updateSearch();
        switchTab(hit.tab, true);
        body.querySelector(hit.focus)?.focus({ preventScroll: true });
      };
    }
  }
  searchInput.oninput = updateSearch;
  searchInput.onkeydown = e => {
    if (e.key === "Escape" && searchInput.value) {
      e.preventDefault();
      e.stopPropagation();
      searchInput.value = "";
      updateSearch();
    }
  };

  reset.onclick = () => {
    changeZoom(defaultZoom);
    setGlass(false);
    theme(false);
    states.speeds = { general: 3, windows: 0, dock: 0, panels: 0, alttab: 0 };
    states.autoUpdate = true;
    updAuto.checked = true;
    updStatus.hidden = true;
    renderSpeeds();
  };

  return () => {
    clearTimeout(updTimer);
    chipAnim?.cancel();
    reset.onclick = null;
  };
}

// Move neighbouring icons out of the way, without reflowing the shelf.
let resetTimer, waveTimers = [];
function magnify(center) {
  clearTimeout(resetTimer);
  const size = icons[0].offsetWidth;
  const room = Math.max(0, desktop.clientWidth - dock.offsetWidth - 14);
  const lift = reduced.matches ? 0 : Math.min(states.zoom - 1, room / (size * 2.4));
  spreadIcons(dock, icons, center, lift);
}
function spreadIcons(shelf, items, center, lift) {
  const widths = items.map((item, i) => center == null ? 0 : lift * Math.exp(-1.1 * (i - center) ** 2));
  const spread = widths.reduce((a, b) => a + b, 0) / 2;
  let x = -spread;
  shelf.style.setProperty("--spread", "calc(var(--icon) * " + spread + ")");
  items.forEach((icon, i) => {
    const extra = widths[i];
    icon.style.setProperty("--scale", 1 + widths[i]);
    icon.style.setProperty("--offset", (x + extra / 2) * 100 + "%");
    x += extra;
  });
}
function resetZoom(delay) {
  clearTimeout(resetTimer);
  resetTimer = setTimeout(() => magnify(null), delay);
}
function cancelWave() {
  waveTimers.forEach(clearTimeout);
  waveTimers = [];
}
icons.forEach((icon, i) => {
  icon.onpointerenter = e => {
    if (e.pointerType === "touch") return;
    cancelWave(); magnify(i);
  };
  icon.onfocus = () => { if (icon.matches(":focus-visible")) magnify(i) };
  icon.onblur = () => resetZoom(0);
});
dock.onpointerleave = () => resetZoom(60);
if (!reduced.matches && matchMedia("(hover:hover)").matches) {
  waveTimers = icons.map((_, i) => setTimeout(() => magnify(i), 850 + i * 135));
  waveTimers.push(setTimeout(() => magnify(null), 850 + icons.length * 135));
}

// Anchored frosted-glass top-bar popovers (Hardware detail panels & Clock/Calendar).
function markPopoverTrigger(triggerEl) {
  for (const btn of desktop.querySelectorAll("[data-popover]")) {
    btn.setAttribute("aria-expanded", String(btn === triggerEl));
  }
}

function positionPopover(anchorEl) {
  if (!popKind || popover.hidden) return;
  const deskRect = desktop.getBoundingClientRect();
  const headerRect = $("header").getBoundingClientRect();
  const popW = popover.offsetWidth || Math.min(344, desktop.clientWidth - 24);
  const top = Math.max(54, Math.round(headerRect.bottom - deskRect.top + 8));

  let left = Math.round((desktop.clientWidth - popW) / 2);
  if (anchorEl && desktop.contains(anchorEl)) {
    const r = anchorEl.getBoundingClientRect();
    if (r.width > 0 && r.height > 0) {
      const center = (r.left + r.width / 2) - deskRect.left;
      left = Math.round(center - popW / 2);
    }
  }
  const margin = 12;
  left = Math.max(margin, Math.min(desktop.clientWidth - popW - margin, left));
  popover.style.top = top + "px";
  popover.style.left = left + "px";
}

function closePopover(restoreFocus = true) {
  if (!popKind) return;
  const prevOpener = popOpener;
  popTransition?.cancel();
  popCleanup?.();
  popCleanup = undefined;
  popHwHandle = undefined;
  popKind = undefined;
  popTab = undefined;
  popOpener = null;
  markPopoverTrigger(null);
  popover.inert = true;
  const finish = () => {
    popover.hidden = true;
    popoverBody.replaceChildren();
  };
  popTransition = animate(popover, [
    { opacity: 1, transform: "none" },
    { opacity: 0, transform: "translateY(-8px) scale(.97)" },
  ], 150);
  if (popTransition) popTransition.onfinish = finish;
  else finish();
  if (restoreFocus && prevOpener?.isConnected) prevOpener.focus({ preventScroll: true });
}

function openPopover(kind, opts = {}) {
  const { hwTab = "cpu", trigger = null } = opts;
  if (active) closePanel();

  const headerTrigger = trigger && desktop.contains(trigger)
    ? trigger
    : kind === "calendar"
      ? $("#clock-btn")
      : desktop.querySelector(`.stat-pill[data-hw-tab="${hwTab}"]`) || $(".stat-cpu");

  // Toggle closed when clicking the same active header button.
  if (popKind === kind && trigger && trigger === popOpener && (kind !== "hardware" || popTab === hwTab)) {
    return closePopover(true);
  }

  // Smoothly switch tab & re-anchor when clicking another hardware pill while open.
  if (popKind === "hardware" && kind === "hardware" && popHwHandle) {
    popTab = hwTab;
    popOpener = trigger || headerTrigger;
    markPopoverTrigger(headerTrigger);
    popHwHandle.setTab(hwTab);
    positionPopover(headerTrigger);
    return;
  }

  popTransition?.cancel();
  popCleanup?.();
  popCleanup = undefined;
  popHwHandle = undefined;
  popKind = kind;
  popTab = kind === "hardware" ? hwTab : undefined;
  popOpener = trigger || headerTrigger;
  markPopoverTrigger(headerTrigger);

  popover.dataset.popoverKind = kind;
  popover.setAttribute("aria-label", kind === "hardware"
    ? t("Hardware detail panel", "Panneau matériel détaillé")
    : t("Clock and calendar", "Horloge et calendrier"));
  popover.hidden = false;
  popover.inert = false;
  popoverBody.replaceChildren();

  if (kind === "hardware") {
    popHwHandle = TasklessHardware.render(popoverBody, t, hwTab);
    popCleanup = popHwHandle.cleanup;
  } else {
    popCleanup = renderCalendarDemo(popoverBody, t);
  }

  positionPopover(headerTrigger);
  popover.scrollTop = 0;
  popover.focus({ preventScroll: true });
  popTransition = animate(popover, [
    { opacity: 0, transform: "translateY(-10px) scale(.96)" },
    { opacity: 1, transform: "none" },
  ], 195);
}

document.querySelectorAll("[data-popover]").forEach(btn => {
  btn.onclick = () => {
    const kind = btn.dataset.popover;
    const hwTab = btn.dataset.hwTab || "cpu";
    if (!desktop.contains(btn)) desktop.scrollIntoView({ block: "start", behavior: "instant" });
    openPopover(kind, { hwTab, trigger: btn });
  };
});

document.addEventListener("pointerdown", e => {
  if (!popKind) return;
  if (popover.contains(e.target)) return;
  if (e.target.closest?.("[data-popover]")) return;
  closePopover(false);
});

window.addEventListener("resize", () => {
  magnify(null);
  if (popKind) positionPopover(desktop.contains(popOpener) ? popOpener : null);
});

// Guided steps cover the core panels, including Hardware and Clock/Calendar.
const tour = [
  ["search", t("Change the calculation or try a command.", "Modifiez le calcul ou essayez une commande.")],
  ["hardware", t("Switch CPU, GPU, RAM and Network tabs or scrub the 60 s chart.", "Changez d’onglet CPU, GPU, RAM ou Réseau, ou survolez le graphique.")],
  ["calendar", t("Browse months, ISO week numbers and World Clocks.", "Parcourez les mois, les semaines ISO et les horloges mondiales.")],
  ["switch", t("Move the pointer past Stage edges, click a window or use the arrows.", "Déplacez le pointeur sur les bords de Scène, cliquez ou utilisez les flèches.")],
  ["sound", t("Skip a track or mute an app.", "Changez de morceau ou coupez le son d’une appli.")],
  ["control", t("Adjust the brightness of the coast.", "Modifiez la luminosité de la côte.")],
  ["displays", t("Disconnect display 2, then reconnect it.", "Débranchez l’écran 2, puis rebranchez-le.")],
  ["settings", t("Search settings, tune animation speeds or restyle the dock.", "Cherchez un réglage, ajustez les vitesses ou personnalisez le dock.")],
];
function guideStep(index) {
  if (index === tour.length) return closePanel();
  const [id, text] = tour[index];
  $("#back").disabled = index === 0;
  $("#step").textContent = (index + 1) + "/" + tour.length + " · " + text;
  $("#next").textContent = index === tour.length - 1 ? t("Finish", "Terminer") : t("Next", "Suivant");
  openPanel(id, index === 0 ? "200 - 10%" : undefined, index);
}
$("#tour-start").onclick = e => { opener = e.currentTarget; guideStep(0) };
$("#next").onclick = () => guideStep(tourIndex + 1);
$("#back").onclick = () => guideStep(tourIndex - 1);

function markActive(id) {
  active = id;
  for (const button of desktop.querySelectorAll("[data-open]")) {
    button.setAttribute("aria-expanded", button.dataset.open === id);
    if (icons.includes(button)) button.setAttribute("aria-pressed", button.dataset.open === id);
  }
  hint.textContent = id ? t("Interactive preview · Sample data", "Démo interactive · Données d’exemple") : initialHint;
}
function origin(id) {
  const target = $('.dock [data-open="' + id + '"]')
    || (id === "hardware" ? $(".stat-cpu") : id === "calendar" ? $("#clock-btn") : icons[0]);
  const rect = panel.getBoundingClientRect(), icon = target.getBoundingClientRect();
  if (!icon.width) return "scale(.94)";
  const dx = icon.left + icon.width / 2 - rect.left - rect.width / 2;
  const dy = icon.top + icon.height / 2 - rect.top - rect.height / 2;
  return "translate(" + dx + "px," + dy + "px) scale(.14,.08)";
}
function closePanel() {
  if (!active) return;
  const end = origin(active);
  transition?.cancel();
  cleanup?.(); cleanup = undefined;
  tourIndex = undefined;
  markActive(undefined);
  intro.hidden = false;
  panel.inert = true;
  const finish = () => { panel.hidden = true; body.replaceChildren() };
  transition = animate(panel, [{ opacity: 1, transform: "none" }, { opacity: 0, transform: end }], 240);
  transition?.effect.updateTiming({ easing: "cubic-bezier(.44,0,.7,.3)" });
  if (transition) transition.onfinish = finish;
  else finish();
  animate(intro, [{ opacity: 0, scale: ".97" }, { opacity: 1, scale: "1" }], 255);
  if (opener?.isConnected) opener.focus({ preventScroll: true });
  opener = null;
}
function openPanel(id, query, step) {
  if (popKind) closePopover(false);
  cancelWave();
  resetZoom(0);
  const previous = active;
  const old = panel.getBoundingClientRect();
  transition?.cancel();
  cleanup?.(); cleanup = undefined;
  tourIndex = step;
  markActive(id);
  intro.hidden = true;
  panel.hidden = false; panel.inert = false;
  panel.dataset.mode = id;
  $("#panel-title").textContent = labelOf(id);
  $("#tour").hidden = step === undefined;
  body.replaceChildren();
  panel.scrollTop = 0;
  panel.focus({ preventScroll: true });
  switch (id) {
    case "start": case "search": search(id === "start", query); break;
    case "switch": cleanup = renderSwitcher(body, t); break;
    case "control": case "sound": cleanup = renderAudioDemo(body, t, id); break;
    case "displays": cleanup = renderDisplays(body, t); break;
    case "settings": cleanup = settings(); break;
    case "hardware": cleanup = TasklessHardware.render(body, t, "cpu").cleanup; break;
    case "calendar": cleanup = renderCalendarDemo(body, t); break;
    case "photo":
      Object.assign(element(body, "img", undefined, "photo"), { src: "coast.jpg", alt: t("The coast and lighthouse", "La côte et le phare") });
      break;
  }
  const rect = panel.getBoundingClientRect();
  const start = previous ? "scale(" + old.width / rect.width + "," + old.height / rect.height + ")" : origin(id);
  transition = animate(panel, [{ opacity: previous ? .7 : 0, transform: start }, { opacity: 1, transform: "none" }], previous ? 225 : 355);
  if (previous) animate(body, [{ opacity: 0 }, { opacity: 1 }], 220);
  const icon = $('.dock [data-open="' + id + '"] svg');
  if (icon) animate(icon, [{ transform: "none" }, { transform: "translateY(-21%)", offset: .37 }, { transform: "none" }], 420);
}
document.querySelectorAll("[data-open]").forEach(button => button.onclick = () => {
  const id = button.dataset.open;
  if (id === active && desktop.contains(button)) return closePanel();
  if (!desktop.contains(button)) desktop.scrollIntoView({ block: "start", behavior: "instant" });
  opener = button;
  openPanel(id, button.matches(".try") ? exampleValue : undefined);
});
$("#close").onclick = closePanel;
$(".brand").onclick = () => { closePopover(false); closePanel(); };
document.addEventListener("keydown", event => {
  if (event.key === "Escape") {
    if (popKind) return closePopover(true);
    if (active) return closePanel();
  }
  if (event.altKey && event.code === "Space" && !event.repeat && !event.ctrlKey && !event.metaKey) {
    event.preventDefault();
    desktop.scrollIntoView({ block: "start", behavior: "instant" });
    $('.dock [data-open="search"]').click();
  }
});

// Typing is a short illustration of the three query types, with no keyboard capture.
const prompt = $("#example"), idleText = prompt.textContent;
let typing;
function stopTyping() {
  clearTimeout(typing);
  prompt.textContent = idleText;
  exampleValue = undefined;
}
if (!reduced.matches) {
  const strings = ["Photos", t("> sound", "> son"), "200 - 10%"];
  function type(i, n) {
    if (document.hidden || active || popKind || reduced.matches || i === strings.length) return stopTyping();
    const text = strings[i];
    exampleValue = text;
    prompt.textContent = text.slice(0, n);
    typing = n < text.length ? setTimeout(() => type(i, n + 1), 95) : setTimeout(() => type(i + 1, 0), 1650);
  }
  typing = setTimeout(() => type(0, 0), 1650);
}
reduced.addEventListener("change", () => { stopTyping(); cancelWave(); magnify(null) });

const clockFormat = new Intl.DateTimeFormat(fr ? "fr-FR" : "en-GB", { hour: "2-digit", minute: "2-digit" });
let tick, visible = true;
function paintTopbarStats(snap) {
  $("#cpu").textContent = snap.cpu + "%";
  $("#gpu").textContent = snap.gpu + "%";
  $("#vram").textContent = TasklessHardware.formatBytes(snap.vramBytes, fr);
  $("#ram").textContent = snap.ram + "%";
  $("#net").textContent = "↓ " + TasklessHardware.formatRate(snap.rx, fr);
  $("#graph").setAttribute("points", snap.sparkline.map((v, i) =>
    (i * (42 / 9)).toFixed(1) + "," + (15 - v * 0.13).toFixed(1)
  ).join(" "));
}
paintTopbarStats(TasklessHardware.summary());

function refresh() {
  clearTimeout(tick);
  if (!visible || document.hidden) return;
  $("#clock").textContent = clockFormat.format(new Date());
  if (!reduced.matches) {
    const snap = TasklessHardware.tick();
    paintTopbarStats(snap);
    if (popKind === "hardware" || active === "hardware") {
      document.dispatchEvent(new Event("taskless:sample"));
    }
  }
  tick = setTimeout(refresh, reduced.matches ? 10000 : 1800);
}
document.addEventListener("visibilitychange", refresh);
new IntersectionObserver(([entry]) => { visible = entry.isIntersecting; refresh() }).observe(desktop);
refresh();

// Introduce the real product views as the desktop scrolls out of sight.
const reveal = new IntersectionObserver(entries => {
  for (const entry of entries) {
    if (!entry.isIntersecting) continue;
    reveal.unobserve(entry.target);
    animate(entry.target, [{ opacity: .2, transform: "translateY(25px)" }, { opacity: 1, transform: "none" }], 550);
  }
}, { threshold: .1 });
for (const el of document.querySelectorAll(".gallery-window,.highlights,.shortcuts,.release-inner")) reveal.observe(el);

const captions = [
  [$("#caption").textContent, $("#gallery-try").textContent, "settings"],
  [t(
    "Pick a layout, move the pointer past Stage edges to auto-turn, or use the arrows. On Windows, Alt+Tab captures HDR windows in FP16.",
    "Choisissez une disposition, déplacez le pointeur vers les bords de Scène pour tourner automatiquement, ou utilisez les flèches. Sous Windows, Alt + Tab capture les fenêtres HDR en FP16."
  )],
  [t(
    "Choose your output, adjust each app and skip tracks. The preview uses sample data.",
    "Changez de sortie, réglez chaque application et passez au morceau suivant. L’aperçu utilise des données d’exemple."
  ), t("Open the mixer", "Ouvrir le mixeur"), "sound"],
];
const gallery = [...document.querySelectorAll("[data-gallery]")];
const galleryFrames = [...$("#gallery-window").children];
let clearSwitcher;
gallery.forEach((button, i) => {
  button.onclick = () => {
    const frame = galleryFrames[i];
    if (!frame.hidden) return;
    clearSwitcher?.();
    clearSwitcher = undefined;
    button.parentElement.style.setProperty("--tab", i);
    gallery.forEach((b, j) => b.setAttribute("aria-pressed", i === j));
    galleryFrames.forEach((el, j) => { el.hidden = i !== j });
    if (button.dataset.gallery === "switch") clearSwitcher = renderSwitcher(frame, t);
    animate(frame, [{ opacity: .25 }, { opacity: 1 }], 300);
    const [caption, label, mode] = captions[i];
    $("#caption").textContent = caption;
    $("#gallery-try").hidden = !mode;
    if (mode) {
      $("#gallery-try").textContent = label;
      $("#gallery-try").dataset.open = mode;
    }
  };
});
gallery.find(button => button.dataset.gallery === params.get("gallery"))?.click();

// A shared link can open any dock preview or top-bar popover.
const demoParam = params.get("demo");
if (demoParam === "hardware" || demoParam === "stats") {
  openPopover("hardware", { hwTab: params.get("tab") || "cpu" });
} else if (demoParam === "calendar") {
  openPopover("calendar");
} else {
  icons.find(icon => icon.dataset.open === demoParam)?.click();
}
