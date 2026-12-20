"use strict";

// Illustrated windows, like the native first-run preview. The browser never
// needs to inspect the visitor's open apps or take a screen capture.
function renderSwitcher(host, t) {
  const gallery = host.closest("#gallery-window");
  const icon = id => `<svg viewBox="0 0 64 64"><use href="dock.svg#${id}"/></svg>`;
  const apps = [
    {
      name: "Documents", title: t("Documents – File Explorer", "Documents – Explorateur"),
      icon: icon("start"), background: "#fff", chrome: "#eaf2fe",
      content: `<path fill="#f3f6fa" d="M0 22H64V135H0Z"/>
        <rect x="4" y="46" width="56" height="14" rx="4" fill="#d5e7ff"/>
        ${["#19aeed", "#1476e2", "#976adb", "#f7b50c", "#1994c6"].map((color, i) =>
          `<g transform="translate(9 ${33 + i * 18})"><rect width="8" height="6" rx="1" fill="${color}"/>
            <path d="M13 3H40" stroke="#96a9bc" stroke-width="3" stroke-linecap="round"/></g>`
        ).join("")}
        ${[0, 1, 2, 3, 4, 5].map(i =>
          `<g transform="translate(${78 + (i % 3) * 55} ${32 + Math.floor(i / 3) * 48})">
            <use href="dock.svg#start" width="32" height="32"/>
            <rect x="3" y="35" width="26" height="3" rx="1.5" fill="#a8b7c8"/></g>`
        ).join("")}`
    },
    {
      name: "Taskless", title: t("Taskless – Browser", "Taskless – Navigateur"),
      icon: '<img alt="" src="taskless.svg">', chrome: "#eaf2fe",
      background: 'url("coast.jpg") center bottom / cover',
      content: `<rect y="20" width="240" height="19" fill="#fff"/>
        <path d="M12 26L9 29L12 32M22 26L25 29L22 32" stroke="#5b6d84" fill="none" stroke-width="1.5"/>
        <rect x="35" y="23" width="198" height="12" rx="6" fill="#edf1f7"/>
        <text x="44" y="32" font-size="8" fill="#597087">Taskless</text>
        <g transform="translate(0 ${gallery ? -9 : 0})">
          <text x="120" y="89" text-anchor="middle" fill="white" font-size="31" font-weight="700" letter-spacing="-1">Taskless</text>
          <rect x="88" y="108" width="64" height="17" rx="5" fill="#112d5f" fill-opacity=".72"/>
          ${["start", "search", "sound", "settings"].map((id, i) =>
            `<use href="dock.svg#${id}" x="${91 + 15 * i}" y="110" width="13" height="13"/>`
          ).join("")}
        </g>`
    },
    {
      name: "Terminal", title: "PowerShell – Terminal", chrome: "#303848", background: "#101727",
      icon: `<svg viewBox="0 0 64 64"><rect x="2" y="6" width="60" height="52" rx="10" fill="#202631" stroke="#717784" stroke-width="2"/>
        <path d="M14 20L26 32L14 44M32 44H48" stroke="white" stroke-width="4" stroke-linecap="round" fill="none"/></svg>`,
      content: `<g font-family="Consolas,monospace" font-size="12">
          <text x="10" y="40" fill="#79ecc0">PS &gt; <tspan fill="white">ls</tspan></text>
          <text x="18" y="60" fill="#fddd89">Documents</text>
          <text x="18" y="76" fill="#fddd89">Images</text>
          <text x="18" y="92" fill="#fddd89">Taskless</text>
          <text x="10" y="115" fill="#79ecc0">PS &gt;</text><path d="M49 105V117" stroke="#fff" stroke-width="2"/>
        </g>`
    },
    {
      name: "Photos", title: t("Dusk.jpg – Photos", "Crépuscule.jpg – Photos"), chrome: "#21293b",
      icon: icon("switch"), background: "linear-gradient(#282267 12%,#cc63a5 47%,#ffb363 64%,#974fb4)",
      content: `<circle cx="128" cy="72" r="20" fill="#fff2a1"/>
        <path fill="#ffdb9c" d="M107 95H147V97H107ZM116 101H138V103H116ZM119 108H130V109H119Z"/>
        <path fill="#643878" d="M0 55L50 75L72 68L118 96L0 92ZM240 53L191 81L178 74L138 93L240 94Z"/>
        <path fill="#222048" d="M0 73L42 85L86 108L112 107L160 128L212 93L240 83V135H0Z"/>`
    },
    {
      name: t("Settings", "Paramètres"), title: t("Settings", "Paramètres"),
      icon: icon("settings"), chrome: "#e5edf6", background: "#edf3fb",
      content: `<text x="18" y="43" fill="#25364a" font-size="12" font-weight="600">Bluetooth</text>
        ${["Wi-Fi", "Bluetooth", t("Airplane mode", "Mode avion")].map((name, i) =>
          `<g transform="translate(13 ${49 + 26 * i})"><rect width="214" height="22" rx="4" fill="white"/>
            <text x="10" y="15" font-size="10" fill="#22364d">${name}</text>
            <rect x="180" y="5" width="24" height="12" rx="6" fill="${i === 2 ? "#b3c0d0" : "#0972c5"}"/>
            <circle cx="${i === 2 ? 186 : 198}" cy="11" r="4" fill="white"/></g>`
        ).join("")}`
    }
  ];

  function thumbnail(app) {
    const color = app.chrome.startsWith("#e") ? "#2a384c" : "#fff";
    return `<svg class="tsw-shot" viewBox="0 0 240 135" style='background:${app.background}'>
      <rect width="240" height="22" fill="${app.chrome}"/><circle cx="12" cy="11" r="4" fill="#348bff"/>
      <text x="22" y="15" font-size="10" fill="${color}">${app.name}</text>
      <path d="M182 11h7M202 8h6v6h-6zM223 8l6 6m-6 0l6-6" fill="none" stroke="${color}" opacity=".72"/>
      ${app.content}</svg>`;
  }

  const modes = new Map([
    ["cards", t("Cards", "Cartes")], ["icons", t("Icons", "Icônes")],
    ["stage", t("Stage", "Scène")], ["windows", "Windows"]
  ]);
  const root = document.createElement("div");
  root.className = "tsw-demo";
  root.innerHTML = `
    <div class="tsw-modes" role="group" aria-label="${t("Layout", "Disposition")}">
      ${Array.from(modes, ([key, label]) => `<button type="button" data-style="${key}">${label}</button>`).join("")}
    </div>
    <div class="tsw-scene" role="group" aria-label="${t("Windows", "Fenêtres")}"></div>
    <div class="tsw-controls">
      <button type="button" class="tsw-prev" aria-label="${t("Previous window", "Fenêtre précédente")}"></button>
      <span class="tsw-status" role="status"></span>
      <button type="button" class="tsw-next" aria-label="${t("Next window", "Fenêtre suivante")}"></button>
    </div>`;
  host.append(root);
  const scene = root.querySelector(".tsw-scene");
  const buttons = [...root.querySelectorAll(".tsw-modes button")];
  const status = root.querySelector(".tsw-status");
  const downloads = t("Downloads", "Téléchargements");
  let style, windows, selected = 1, secondFolder = false;

  function select(index, second = false) {
    selected = index;
    secondFolder = second;
    const title = second ? downloads : apps[index].title;
    scene.style.setProperty("--i", index);
    scene.style.setProperty("--col", index % 2);
    scene.style.setProperty("--row", Math.floor(index / 2));
    windows.forEach((button, i) => {
      const current = i === index;
      button.setAttribute("aria-pressed", current);
      button.tabIndex = current ? 0 : -1;
      if (style !== "stage") return;
      // Five slots wrap around the centre. The far card crosses behind the
      // others without sliding across the selected window on its way back.
      const d = (i - index + 7) % 5 - 2;
      button.classList.toggle("tsw-wrap", Math.abs(d - Number(button.dataset.slot)) > 2);
      button.dataset.slot = d;
      button.style.setProperty("--d", d);
      button.style.setProperty("--turn", -Math.sign(d) * 32 + "deg");
      button.style.zIndex = 3 - Math.abs(d);
    });
    if (style === "icons") {
      windows[0].dataset.folder = second ? "2" : "1";
      windows[0].setAttribute("aria-label", second ? downloads : apps[0].title);
    }
    const caption = scene.querySelector(".tsw-caption");
    if (caption) caption.textContent = title;
    if (gallery) {
      // Icons groups two Explorer windows into the first button.
      const grouped = style === "icons";
      const position = index + 1 + Number(grouped && (index > 0 || second));
      status.textContent = `${position} / ${windows.length + Number(grouped)}`;
    } else {
      status.textContent = style === "windows" ? title
        : style === "icons" && index === 0 ? t("Click the folder again", "Recliquez sur le dossier")
        : style === "stage" ? t("Move pointer past edges or use arrows", "Déplacez le pointeur sur les bords ou utilisez les flèches")
        : t("Switch windows", "Changer de fenêtre");
    }
    status.setAttribute("aria-label", title);
  }

  function step(direction) {
    if (style === "icons" && !selected && secondFolder === (direction < 0)) {
      select(0, !secondFolder);
    } else {
      const next = (selected + direction + windows.length) % windows.length;
      select(next, style === "icons" && !next && direction < 0);
    }
  }

  const motion = matchMedia("(prefers-reduced-motion: reduce)");
  let tour, autoTimer, autoDir = 0, autoDelay = 480;
  function stopAutoTurn() {
    clearTimeout(autoTimer);
    autoTimer = undefined;
    autoDir = 0;
    delete scene.dataset.edge;
  }

  function layout(next) {
    if (style === next) return;
    stopAutoTurn();
    style = root.dataset.mode = next;
    buttons.forEach((button, i) => {
      button.setAttribute("aria-pressed", button.dataset.style === style);
      if (button.dataset.style === style) root.style.setProperty("--mode", i);
    });
    const row = style === "cards" || style === "windows";
    const items = row ? apps.slice(0, 4) : apps;
    scene.innerHTML = `<div class="tsw-tray"><div class="tsw-track">
      ${items.map(app => `<button type="button" class="tsw-window" aria-label="${app.title}">
        <span class="tsw-art" aria-hidden="true">
          ${style === "stage" ? `<span class="tsw-title">${app.title}</span>` : ""}
          ${style === "windows" ? `<span class="tsw-name">${app.icon}${app.name}</span>` : ""}
          ${style !== "icons" ? thumbnail(app) : ""}
          ${style !== "windows" ? `<span class="tsw-icon">${app.icon}</span>` : ""}
        </span></button>`).join("")}
      ${style === "stage" ? "" : '<span class="tsw-ring"></span>'}
    </div></div>
    ${style === "icons" || style === "cards" ? '<span class="tsw-caption"></span>' : ""}`;
    windows = [...scene.querySelectorAll(".tsw-window")];
    windows.forEach((button, i) => {
      button.onclick = () => select(i, style === "icons" && !i && !selected && !secondFolder);
    });
    select(selected % windows.length);
  }

  layout("stage");
  for (const button of buttons) button.onclick = () => layout(button.dataset.style);
  root.querySelector(".tsw-prev").onclick = () => step(-1);
  root.querySelector(".tsw-next").onclick = () => step(1);

  // Only the compact dock preview plays a short automatic demonstration.
  // The full-size gallery keeps the window the visitor chose in front.
  function scheduleAutoTurn(dir, delay) {
    autoDelay = delay;
    if (autoDir === dir && autoTimer) return;
    clearTimeout(autoTimer);
    autoDir = dir;
    scene.dataset.edge = dir < 0 ? "left" : "right";
    const run = () => {
      if (style !== "stage" || motion.matches || !autoDir || !host.isConnected) return stopAutoTurn();
      const next = selected + autoDir;
      if (next < 0 || next >= windows.length) return stopAutoTurn();
      select(next);
      autoTimer = setTimeout(run, autoDelay);
    };
    autoTimer = setTimeout(run, Math.min(delay, 260));
  }
  function stop() {
    clearTimeout(tour);
    stopAutoTurn();
  }
  if (!gallery && !motion.matches && !root.matches(":hover")) {
    tour = setTimeout(() => {
      step(1);
      tour = setTimeout(() => step(-1), 1450);
    }, 1450);
  }
  const controller = new AbortController();
  const { signal } = controller;
  motion.addEventListener("change", stop, { signal });
  for (const event of ["pointerdown", "focusin", "click"]) {
    root.addEventListener(event, stop, { signal });
  }
  root.addEventListener("pointerenter", () => clearTimeout(tour), { signal });
  scene.addEventListener("pointermove", event => {
    if (style !== "stage" || event.pointerType !== "mouse" || motion.matches) return;
    clearTimeout(tour);
    const rect = scene.getBoundingClientRect();
    if (rect.width <= 0) return;
    const u = (event.clientX - rect.left) / rect.width;
    if (u < 0.28) {
      const intensity = Math.min(1, (0.28 - u) / 0.28);
      scheduleAutoTurn(-1, Math.round(480 - intensity * 270));
    } else if (u > 0.72) {
      const intensity = Math.min(1, (u - 0.72) / 0.28);
      scheduleAutoTurn(1, Math.round(480 - intensity * 270));
    } else {
      stopAutoTurn();
    }
  }, { signal });
  scene.addEventListener("pointerleave", stopAutoTurn, { signal });
  if (!gallery) {
    let wheelLock = 0;
    scene.addEventListener("wheel", event => {
      const delta = Math.abs(event.deltaX) > Math.abs(event.deltaY) ? event.deltaX : event.deltaY;
      if (Math.abs(delta) < 6) return;
      event.preventDefault();
      stop();
      const now = performance.now();
      if (now - wheelLock < 160) return;
      wheelLock = now;
      step(delta > 0 ? 1 : -1);
    }, { passive: false, signal });
  }
  // Each instance listens on its own surface. The two previews can be
  // mounted at the same time, with the dock panel focused on opening.
  const surface = gallery ? host : host.closest("#panel") || host;
  surface.addEventListener("keydown", event => {
    if (event.defaultPrevented || event.ctrlKey || event.metaKey || event.altKey || !host.isConnected) return;
    if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
    event.preventDefault();
    stop();
    step(event.key === "ArrowRight" ? 1 : -1);
    if (scene.contains(event.target)) windows[selected].focus({ preventScroll: true });
  }, { signal });
  let origin, swiped;
  scene.onpointerdown = event => {
    swiped = false;
    origin = event.isPrimary && event.button === 0 ? event : null;
  };
  scene.onpointercancel = () => { origin = null; };
  scene.onpointerup = event => {
    if (event.pointerId !== origin?.pointerId) return;
    const dx = event.clientX - origin.clientX;
    const dy = event.clientY - origin.clientY;
    origin = null;
    if (Math.abs(dx) < 26 || Math.abs(dx) < Math.abs(dy)) return;
    swiped = true;
    step(dx < 0 ? 1 : -1);
  };
  scene.addEventListener("click", event => {
    if (swiped && event.detail) event.stopPropagation();
  }, { capture: true, signal });
  return () => {
    stop();
    controller.abort();
    // The dock panel keeps its contents until its closing animation ends.
    if (gallery) root.remove();
  };
}
