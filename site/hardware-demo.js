"use strict";

// Shared live hardware telemetry model + frosted-glass Hardware Detail Panel demo.
// Mirrors Taskless's native src/hardware.rs layout, colors, and FR/EN formatting.
window.TasklessHardware = (() => {
  const GIB = 1024 ** 3;
  const MIB = 1024 ** 2;
  const HISTORY_LEN = 60;
  const TABS = ["cpu", "gpu", "ram", "net"];

  const clamp = (v, lo, hi) => Math.max(lo, Math.min(hi, v));

  function makeNumberFmt(fr, decimals) {
    return v => v.toFixed(decimals).replace(".", fr ? "," : ".");
  }

  function formatBytes(bytes, fr) {
    const u = b => fr ? b.replace("B", "o") : b;
    if (bytes >= 1024 ** 4) {
      const tb = bytes / 1024 ** 4;
      return makeNumberFmt(fr, tb < 100 ? 1 : 0)(tb) + " " + u("TB");
    }
    if (bytes >= GIB) {
      const gb = bytes / GIB;
      return makeNumberFmt(fr, gb < 100 ? 1 : 0)(gb) + " " + u("GB");
    }
    if (bytes >= MIB) {
      const mb = bytes / MIB;
      return makeNumberFmt(fr, mb < 10 ? 1 : 0)(mb) + " " + u("MB");
    }
    if (bytes >= 1024) {
      return Math.round(bytes / 1024) + " " + u("KB");
    }
    return Math.round(bytes) + " " + u("B");
  }

  function formatBytesPair(used, total, fr) {
    const u = b => fr ? b.replace("B", "o") : b;
    const uGb = used / GIB;
    const tGb = total / GIB;
    return `${makeNumberFmt(fr, uGb < 100 ? 1 : 0)(uGb)} / ${makeNumberFmt(fr, tGb < 100 ? 1 : 0)(tGb)} ${u("GB")}`;
  }

  function formatRate(bps, fr) {
    const u = b => fr ? b.replace("B", "o") : b;
    const kb = Math.max(0, bps) / 1000;
    if (kb < 1000) return `${Math.round(kb)} ${u("KB/s")}`;
    const mb = kb / 1000;
    return `${makeNumberFmt(fr, mb < 10 ? 1 : 0)(mb)} ${u("MB/s")}`;
  }

  function formatPct(v, fr, exact = false) {
    const val = clamp(v, 0, 100);
    const num = exact ? makeNumberFmt(fr, 1)(val) : String(Math.round(val));
    return fr ? `${num} %` : `${num}%`;
  }

  function formatFreqGhz(mhz, fr) {
    return `${makeNumberFmt(fr, 2)(mhz / 1000)} GHz`;
  }

  function formatLinkSpeed(bps, fr) {
    if (bps >= 1e9) {
      const g = bps / 1e9;
      const tenths = Math.round(g * 10);
      if (tenths % 10 === 0) return `${tenths / 10} Gbit/s`;
      return `${makeNumberFmt(fr, 1)(tenths / 10)} Gbit/s`;
    }
    return `${Math.round(bps / 1e6)} Mbit/s`;
  }

  function niceCeiling(peak, floor) {
    const baseFloor = Math.max(1, floor);
    if (!Number.isFinite(peak) || peak <= baseFloor) return baseFloor;
    const target = peak * 1.12;
    const exp = Math.floor(Math.log10(target));
    const base = 10 ** exp;
    const norm = target / base;
    const step = norm <= 1 ? 1 : norm <= 2 ? 2 : norm <= 2.5 ? 2.5 : norm <= 5 ? 5 : 10;
    return Math.max(step * base, baseFloor);
  }

  // Seed 60-sample realistic history matching Taskless's native demo_data.
  const state = {
    step: 0,
    cpuName: "AMD Ryzen 9 7950X",
    cpuFreqMhz: 4850,
    cpuHistory: Array.from({ length: HISTORY_LEN }, (_, i) => {
      const p = i / HISTORY_LEN;
      const wave = 24 + 14 * Math.sin(p * 9.5) + 8 * Math.cos(p * 21);
      const spike = (i === 42 || i === 43) ? 24 : 0;
      return clamp(wave + spike, 4, 94);
    }),
    perCore: [46, 22, 68, 19, 34, 52, 14, 28, 84, 31, 18, 41, 25, 12, 36, 29],
    gpus: [
      {
        id: "rtx",
        shortName: "RTX 4080",
        name: "NVIDIA GeForce RTX 4080",
        integrated: false,
        vramUsed: 6.2 * GIB,
        vramTotal: 16 * GIB,
        tempC: 58,
        powerW: 136,
        fanPct: 42,
        clockMhz: 2505,
        history: Array.from({ length: HISTORY_LEN }, (_, i) => {
          const p = i / HISTORY_LEN;
          return i === HISTORY_LEN - 1 ? 38 : clamp(36 + 17 * Math.sin(p * 7) + 7 * Math.cos(p * 17), 6, 94);
        }),
      },
      {
        id: "igpu",
        shortName: "Radeon Graphics",
        name: "AMD Radeon Graphics",
        integrated: true,
        vramUsed: 0.4 * GIB,
        vramTotal: 2 * GIB,
        tempC: null,
        powerW: null,
        fanPct: null,
        clockMhz: null,
        history: Array.from({ length: HISTORY_LEN }, (_, i) =>
          i === HISTORY_LEN - 1 ? 4 : clamp(3.5 + 2.4 * Math.sin(i * 0.28), 1, 12)
        ),
      },
    ],
    ramTotal: 32 * GIB,
    ramUsed: 14.8 * GIB,
    ramCached: 6.4 * GIB,
    ramCommitUsed: 18.6 * GIB,
    ramCommitTotal: 36.8 * GIB,
    ramHistory: Array.from({ length: HISTORY_LEN }, (_, i) =>
      i === HISTORY_LEN - 1 ? 46.25 : clamp(44.2 + i * 0.04 + 1.3 * Math.sin(i * 0.22), 14, 92)
    ),
    netInterface: "Ethernet",
    netLinkBps: 2_500_000_000,
    netTotalRx: 14.2 * GIB,
    netTotalTx: 2.8 * GIB,
    rxHistory: Array.from({ length: HISTORY_LEN }, (_, i) => {
      if (i === HISTORY_LEN - 1) return 8_400_000;
      const p = i / HISTORY_LEN;
      const burst = i === 48 ? 4_200_000 : i === 18 ? 2_500_000 : 0;
      return Math.max(250_000, 3_600_000 + 2_100_000 * Math.sin(p * 8) + 1_300_000 * Math.cos(p * 19) + burst);
    }),
    txHistory: Array.from({ length: HISTORY_LEN }, (_, i) => {
      if (i === HISTORY_LEN - 1) return 1_200_000;
      const p = i / HISTORY_LEN;
      const burst = (i === 15 || i === 46) ? 950_000 : 0;
      return Math.max(90_000, 650_000 + 360_000 * Math.cos(p * 11) + burst);
    }),
    selectedGpu: 0,
  };

  function tick() {
    state.step += 1;
    const s = state.step;
    const nextCpu = clamp(
      26 + 13 * Math.sin(s * 0.42) + 7 * Math.cos(s * 0.91) + (s % 13 === 0 ? 18 : 0),
      6, 92
    );
    state.cpuHistory.push(nextCpu);
    if (state.cpuHistory.length > HISTORY_LEN) state.cpuHistory.shift();
    state.cpuFreqMhz = 4620 + Math.round(nextCpu * 6.5 + 90 * Math.sin(s * 0.5));
    state.perCore = state.perCore.map((val, idx) =>
      clamp(Math.round(nextCpu * (0.55 + ((idx * 7 + s * 3) % 11) * 0.11) + 9 * Math.sin(s * 0.6 + idx)), 4, 96)
    );

    const g0 = state.gpus[0];
    const nextG0 = clamp(36 + 15 * Math.sin(s * 0.31) + 6 * Math.cos(s * 0.77), 10, 90);
    g0.history.push(nextG0);
    if (g0.history.length > HISTORY_LEN) g0.history.shift();
    g0.tempC = Math.round(54 + nextG0 * 0.14);
    g0.powerW = Math.round(92 + nextG0 * 1.25);
    g0.fanPct = Math.round(35 + nextG0 * 0.22);
    g0.clockMhz = Math.round(2370 + nextG0 * 4.2);

    const g1 = state.gpus[1];
    const nextG1 = clamp(3.5 + 2.4 * Math.sin(s * 0.35), 1, 11);
    g1.history.push(nextG1);
    if (g1.history.length > HISTORY_LEN) g1.history.shift();

    const nextRamPct = clamp(46 + 1.8 * Math.sin(s * 0.16) + 0.6 * Math.cos(s * 0.43), 38, 62);
    state.ramHistory.push(nextRamPct);
    if (state.ramHistory.length > HISTORY_LEN) state.ramHistory.shift();
    state.ramUsed = (nextRamPct / 100) * state.ramTotal;
    state.ramCached = (6.3 + 0.35 * Math.sin(s * 0.2)) * GIB;

    const nextRx = Math.max(
      280_000,
      4_900_000 + 2_900_000 * Math.sin(s * 0.38) + 1_400_000 * Math.cos(s * 0.85) + (s % 11 === 0 ? 3_800_000 : 0)
    );
    const nextTx = Math.max(
      110_000,
      860_000 + 440_000 * Math.cos(s * 0.47) + (s % 9 === 0 ? 720_000 : 0)
    );
    state.rxHistory.push(nextRx);
    state.txHistory.push(nextTx);
    if (state.rxHistory.length > HISTORY_LEN) state.rxHistory.shift();
    if (state.txHistory.length > HISTORY_LEN) state.txHistory.shift();
    state.netTotalRx += nextRx * 1.8;
    state.netTotalTx += nextTx * 1.8;

    return summary();
  }

  function summary() {
    const cpu = Math.round(state.cpuHistory[state.cpuHistory.length - 1]);
    const gpu = Math.round(state.gpus[0].history[state.gpus[0].history.length - 1]);
    const ram = Math.round(state.ramHistory[state.ramHistory.length - 1]);
    const rx = state.rxHistory[state.rxHistory.length - 1];
    return {
      cpu,
      gpu,
      vramBytes: state.gpus[0].vramUsed,
      ram,
      rx,
      sparkline: state.cpuHistory.slice(-10),
    };
  }

  // Smooth monotone-clamped cubic Bezier SVG path for area charts.
  function smoothPath(points) {
    if (!points.length) return "";
    if (points.length === 1) return `M${points[0][0].toFixed(1)},${points[0][1].toFixed(1)}`;
    let d = `M${points[0][0].toFixed(1)},${points[0][1].toFixed(1)}`;
    for (let i = 0; i < points.length - 1; i++) {
      const p0 = points[Math.max(0, i - 1)];
      const p1 = points[i];
      const p2 = points[i + 1];
      const p3 = points[Math.min(points.length - 1, i + 2)];
      const c1x = p1[0] + (p2[0] - p0[0]) / 6;
      const c1y = clamp(p1[1] + (p2[1] - p0[1]) / 6, Math.min(p1[1], p2[1]), Math.max(p1[1], p2[1]));
      const c2x = p2[0] - (p3[0] - p1[0]) / 6;
      const c2y = clamp(p2[1] - (p3[1] - p1[1]) / 6, Math.min(p1[1], p2[1]), Math.max(p1[1], p2[1]));
      d += ` C${c1x.toFixed(1)},${c1y.toFixed(1)} ${c2x.toFixed(1)},${c2y.toFixed(1)} ${p2[0].toFixed(1)},${p2[1].toFixed(1)}`;
    }
    return d;
  }

  function areaPath(lineD, points, bottomY) {
    if (!points.length) return "";
    const first = points[0];
    const last = points[points.length - 1];
    return `${lineD} L${last[0].toFixed(1)},${bottomY.toFixed(1)} L${first[0].toFixed(1)},${bottomY.toFixed(1)} Z`;
  }

  const ICONS = {
    cpu: '<rect x="5" y="5" width="14" height="14" rx="2"/><rect x="9" y="9" width="6" height="6" rx="1"/><path d="M9 2v3M15 2v3M9 19v3M15 19v3M2 9h3M2 15h3M19 9h3M19 15h3"/>',
    gpu: '<rect x="2" y="5" width="20" height="14" rx="2.5"/><circle cx="9.5" cy="12" r="3.2"/><path d="M16 9h2.5M16 12h2.5M16 15h2.5"/>',
    ram: '<rect x="2" y="7" width="20" height="10" rx="2"/><path d="M6 17v2.5M10 17v2.5M14 17v2.5M18 17v2.5M6.5 10.5h3v3h-3zM14.5 10.5h3v3h-3z"/>',
    net: '<rect x="3" y="4" width="18" height="13" rx="2.5"/><path d="M8 20h8M12 17v3M8 10.5l4-3 4 3"/>',
    taskmgr: '<path d="M3 16l4-5 4 3 5-7 5 5"/><rect x="2" y="3" width="20" height="18" rx="3"/>',
  };

  let uidCounter = 0;

  function render(host, t, initialTab = "cpu") {
    const fr = t("en", "fr") === "fr";
    let activeTab = TABS.includes(initialTab) ? initialTab : "cpu";
    let scrubIndex = null;
    let hoveredCore = null;
    let taskmgrNote = false;
    const uid = ++uidCounter;

    const root = document.createElement("div");
    root.className = "thw-demo";
    root.innerHTML = `
      <div class="thw-tabs" role="tablist" aria-label="${t("Hardware monitors", "Moniteurs matériel")}">
        <button type="button" role="tab" data-tab="cpu" aria-selected="false">CPU</button>
        <button type="button" role="tab" data-tab="gpu" aria-selected="false">GPU</button>
        <button type="button" role="tab" data-tab="ram" aria-selected="false">RAM</button>
        <button type="button" role="tab" data-tab="net" aria-selected="false">${t("Network", "Réseau")}</button>
      </div>
      <div class="thw-body" role="tabpanel"></div>
    `;
    host.replaceChildren(root);

    const tabList = root.querySelector(".thw-tabs");
    const tabButtons = [...tabList.querySelectorAll("[role=tab]")];
    const body = root.querySelector(".thw-body");

    function setTab(next, focusTab = false) {
      if (!TABS.includes(next)) return;
      activeTab = next;
      scrubIndex = null;
      hoveredCore = null;
      taskmgrNote = false;
      const idx = TABS.indexOf(activeTab);
      tabList.style.setProperty("--tab", idx);
      tabButtons.forEach((btn, i) => {
        const selected = i === idx;
        btn.setAttribute("aria-selected", selected);
        btn.tabIndex = selected ? 0 : -1;
      });
      drawBody();
      if (focusTab) tabButtons[idx].focus({ preventScroll: true });
    }

    tabButtons.forEach(btn => {
      btn.onclick = () => setTab(btn.dataset.tab);
      btn.onkeydown = e => {
        const idx = TABS.indexOf(activeTab);
        if (e.key === "ArrowRight") {
          e.preventDefault();
          setTab(TABS[(idx + 1) % TABS.length], true);
        } else if (e.key === "ArrowLeft") {
          e.preventDefault();
          setTab(TABS[(idx + TABS.length - 1) % TABS.length], true);
        } else if (e.key === "Home") {
          e.preventDefault();
          setTab(TABS[0], true);
        } else if (e.key === "End") {
          e.preventDefault();
          setTab(TABS[TABS.length - 1], true);
        }
      };
    });

    function buildChart(seriesList, opts) {
      const W = 288;
      const H = opts.height || 76;
      const padT = 5;
      const padB = 3;
      const plotH = H - padT - padB;
      const ceil = opts.ceiling;
      const len = seriesList[0].values.length;

      const projected = seriesList.map(s =>
        s.values.map((v, i) => {
          const x = (i / Math.max(1, len - 1)) * W;
          const frac = clamp(v / ceil, 0, 1);
          const y = padT + plotH * (1 - frac);
          return [x, y];
        })
      );

      const gridLines = [0.25, 0.5, 0.75].map(f => {
        const y = (padT + plotH * f).toFixed(1);
        return `<line x1="0" y1="${y}" x2="${W}" y2="${y}" stroke="rgba(255,255,255,0.09)" stroke-width="1"/>`;
      }).join("");

      const defs = seriesList.map((s, si) => `
        <linearGradient id="thw-g-${uid}-${si}" x1="0" y1="0" x2="0" y2="1">
          <stop offset="0%" stop-color="${s.color}" stop-opacity="${s.fillTop || 0.36}"/>
          <stop offset="100%" stop-color="${s.color}" stop-opacity="0.02"/>
        </linearGradient>`).join("");

      const paths = seriesList.map((s, si) => {
        const pts = projected[si];
        const line = smoothPath(pts);
        const area = areaPath(line, pts, padT + plotH);
        return `
          <path d="${area}" fill="url(#thw-g-${uid}-${si})"/>
          <path d="${line}" fill="none" stroke="${s.color}" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>
        `;
      }).join("");

      const ageLabel = age => age === 0 ? t("Now", "Maintenant") : `-${age} s`;

      const card = document.createElement("div");
      card.className = "thw-card thw-chart-wrap";
      card.innerHTML = `
        <span class="thw-chart-ceil">${opts.ceilingLabel}</span>
        <div class="thw-callout" hidden></div>
        <svg class="thw-chart-svg ${opts.isNet ? "is-net" : ""}" viewBox="0 0 ${W} ${H}" preserveAspectRatio="none"
          tabindex="0" role="img" aria-label="${opts.ariaLabel}">
          <defs>${defs}</defs>
          ${gridLines}
          <line x1="0" y1="${padT + plotH}" x2="${W}" y2="${padT + plotH}" stroke="rgba(255,255,255,0.16)" stroke-width="1"/>
          ${paths}
          <g class="thw-scrub-layer"></g>
        </svg>
        <div class="thw-axis">
          <span>-60 s</span>
          <span>${t("Now", "Maintenant")}</span>
        </div>`;

      const svg = card.querySelector("svg");
      const ceilEl = card.querySelector(".thw-chart-ceil");
      const callout = card.querySelector(".thw-callout");
      const scrubLayer = card.querySelector(".thw-scrub-layer");

      function updateScrub() {
        if (scrubIndex === null || scrubIndex < 0 || scrubIndex >= len) {
          ceilEl.hidden = false;
          callout.hidden = true;
          scrubLayer.innerHTML = "";
          return;
        }
        ceilEl.hidden = true;
        const sx = projected[0][scrubIndex][0];
        const dots = seriesList.map((s, si) => {
          const [px, py] = projected[si][scrubIndex];
          return `
            <circle cx="${px.toFixed(1)}" cy="${py.toFixed(1)}" r="4.2" fill="#f5f8fc"/>
            <circle cx="${px.toFixed(1)}" cy="${py.toFixed(1)}" r="2.5" fill="${s.color}"/>`;
        }).join("");
        scrubLayer.innerHTML = `
          <line x1="${sx.toFixed(1)}" y1="${padT}" x2="${sx.toFixed(1)}" y2="${padT + plotH}" stroke="rgba(255,255,255,0.58)" stroke-width="1"/>
          ${dots}`;
        const age = len - 1 - scrubIndex;
        callout.innerHTML = opts.formatScrub(scrubIndex, ageLabel(age));
        callout.hidden = false;
        const wrapW = Math.max(1, card.clientWidth - 20);
        const cw = callout.offsetWidth;
        const ideal = 10 + (sx / W) * wrapW - cw / 2;
        callout.style.left = clamp(ideal, 8, Math.max(8, card.clientWidth - cw - 8)) + "px";
      }

      const scrubFromClientX = clientX => {
        const rect = svg.getBoundingClientRect();
        if (rect.width <= 0) return;
        const ratio = clamp((clientX - rect.left) / rect.width, 0, 1);
        const idx = Math.round(ratio * (len - 1));
        if (idx !== scrubIndex) {
          scrubIndex = idx;
          updateScrub();
        }
      };

      svg.onpointermove = e => scrubFromClientX(e.clientX);
      svg.onpointerdown = e => {
        scrubFromClientX(e.clientX);
      };
      svg.onpointerleave = () => {
        if (scrubIndex !== null) {
          scrubIndex = null;
          updateScrub();
        }
      };
      svg.onkeydown = e => {
        if (e.key === "ArrowLeft" || e.key === "ArrowRight") {
          e.preventDefault();
          const cur = scrubIndex === null ? len - 1 : scrubIndex;
          scrubIndex = clamp(cur + (e.key === "ArrowLeft" ? -3 : 3), 0, len - 1);
          updateScrub();
        } else if (e.key === "Home") {
          e.preventDefault();
          scrubIndex = 0;
          updateScrub();
        } else if (e.key === "End") {
          e.preventDefault();
          scrubIndex = null;
          updateScrub();
        }
      };

      updateScrub();
      return card;
    }

    function buildProcesses(title, rows, color) {
      const section = document.createElement("div");
      section.className = "thw-procs";
      section.innerHTML = `
        <div class="thw-procs-title">${title}</div>
        ${rows.map(r => `
          <div class="thw-proc">
            <span class="thw-proc-fill" style="width:${Math.round(clamp(r.share, 0.04, 1) * 100)}%;background:${color}"></span>
            <span class="thw-proc-name">${r.name}</span>
            <span class="thw-proc-val">${r.value}</span>
          </div>`).join("")}`;
      return section;
    }

    function buildFooter() {
      const footer = document.createElement("div");
      footer.className = "thw-footer";
      footer.innerHTML = `
        <button type="button" class="thw-taskmgr">
          <svg aria-hidden="true" viewBox="0 0 24 24">${ICONS.taskmgr}</svg>
          <span>${t("Open Task Manager", "Ouvrir le Gestionnaire des tâches")}</span>
        </button>
        ${taskmgrNote ? `<p class="thw-feedback" role="status">${t(
          "On Windows, opens Task Manager directly.",
          "Dans Windows, ouvre directement le Gestionnaire des tâches."
        )}</p>` : ""}`;
      footer.querySelector(".thw-taskmgr").onclick = () => {
        taskmgrNote = true;
        drawBody();
        body.querySelector(".thw-taskmgr")?.focus({ preventScroll: true });
      };
      return footer;
    }

    function drawBody() {
      body.replaceChildren();

      if (activeTab === "cpu") {
        const cpuNow = state.cpuHistory[state.cpuHistory.length - 1];
        const head = document.createElement("div");
        head.className = "thw-head";
        head.innerHTML = `
          <svg class="thw-head-icon" style="color:var(--thw-cpu)" aria-hidden="true" viewBox="0 0 24 24">${ICONS.cpu}</svg>
          <strong>${t("Processor", "Processeur")}</strong>
          <span class="thw-head-sub">${state.cpuName}</span>`;
        const hero = document.createElement("div");
        hero.className = "thw-hero";
        hero.innerHTML = `
          <span class="thw-hero-main">${formatPct(cpuNow, fr)}</span>
          <span class="thw-hero-sub">${formatFreqGhz(state.cpuFreqMhz, fr)}</span>`;

        const chart = buildChart(
          [{ values: state.cpuHistory, color: "#38bdf8", fillTop: 0.36 }],
          {
            ceiling: 100,
            ceilingLabel: formatPct(100, fr),
            ariaLabel: t("CPU usage over the last 60 seconds. Hover or press arrow keys to inspect.", "Utilisation CPU sur les 60 dernières secondes. Survolez ou utilisez les flèches pour inspecter."),
            formatScrub: (idx, age) => `${formatPct(state.cpuHistory[idx], fr, true)} · ${age}`,
          }
        );

        const cores = document.createElement("div");
        cores.className = "thw-card";
        const coreHint = hoveredCore !== null
          ? `${t("Core", "Cœur")} ${hoveredCore + 1} · ${formatPct(state.perCore[hoveredCore], fr)}`
          : `${state.perCore.length} ${t("logical cores", "cœurs logiques")}`;
        cores.innerHTML = `
          <div class="thw-cores-head">
            <span>${t("Cores", "Cœurs")}</span>
            <span class="thw-core-readout">${coreHint}</span>
          </div>
          <div class="thw-cores-grid">
            ${state.perCore.map((v, i) => `
              <span class="thw-core" data-core="${i}" title="${t("Core", "Cœur")} ${i + 1}: ${formatPct(v, fr)}">
                <i style="height:${clamp(v, 5, 100)}%"></i>
              </span>`).join("")}
          </div>`;
        const readout = cores.querySelector(".thw-core-readout");
        cores.querySelectorAll(".thw-core").forEach(el => {
          el.onpointerenter = () => {
            hoveredCore = Number(el.dataset.core);
            readout.textContent = `${t("Core", "Cœur")} ${hoveredCore + 1} · ${formatPct(state.perCore[hoveredCore], fr)}`;
          };
        });
        cores.onpointerleave = () => {
          hoveredCore = null;
          readout.textContent = `${state.perCore.length} ${t("logical cores", "cœurs logiques")}`;
        };

        const scale = cpuNow / 27;
        const procs = buildProcesses(t("Top processes", "Processus principaux"), [
          { name: "Code.exe", value: formatPct(11.4 * scale, fr, true), share: 0.72 },
          { name: "rustc.exe", value: formatPct(8.2 * scale, fr, true), share: 0.52 },
          { name: "msedge.exe", value: formatPct(4.6 * scale, fr, true), share: 0.30 },
          { name: "Discord.exe", value: formatPct(1.9 * scale, fr, true), share: 0.14 },
          { name: "dwm.exe", value: formatPct(1.1 * scale, fr, true), share: 0.08 },
        ], "#38bdf8");

        body.append(head, hero, chart, cores, procs, buildFooter());
        return;
      }

      if (activeTab === "gpu") {
        const card = state.gpus[state.selectedGpu];
        const gpuNow = card.history[card.history.length - 1];
        const head = document.createElement("div");
        head.className = "thw-head";
        head.innerHTML = `
          <svg class="thw-head-icon" style="color:var(--thw-gpu)" aria-hidden="true" viewBox="0 0 24 24">${ICONS.gpu}</svg>
          <strong>${t("Graphics", "Processeur graphique")}</strong>
          <span class="thw-head-sub">${card.name}</span>`;

        const pills = document.createElement("div");
        pills.className = "thw-gpu-pills";
        pills.setAttribute("role", "group");
        pills.setAttribute("aria-label", t("Graphics adapters", "Cartes graphiques"));
        pills.innerHTML = state.gpus.map((g, i) => `
          <button type="button" class="thw-gpu-pill" data-gpu="${i}" aria-pressed="${i === state.selectedGpu}">
            <span>${g.shortName}</span>
            <small>${g.integrated ? t("Integrated", "Intégré") : t("Discrete", "Dédié")}</small>
          </button>`).join("");
        pills.querySelectorAll("button").forEach(btn => {
          btn.onclick = () => {
            state.selectedGpu = Number(btn.dataset.gpu);
            scrubIndex = null;
            drawBody();
            body.querySelector(`[data-gpu="${state.selectedGpu}"]`)?.focus({ preventScroll: true });
          };
        });

        const hero = document.createElement("div");
        hero.className = "thw-hero";
        hero.innerHTML = `
          <span class="thw-hero-main">${formatPct(gpuNow, fr)}</span>
          <span class="thw-hero-sub">VRAM ${formatBytesPair(card.vramUsed, card.vramTotal, fr)}</span>`;

        const vramPct = clamp((card.vramUsed / card.vramTotal) * 100, 2, 100);
        const vramBar = document.createElement("div");
        vramBar.className = "thw-bar-block";
        vramBar.innerHTML = `<div class="thw-bar-track"><span class="thw-bar-fill is-gpu" style="width:${vramPct.toFixed(1)}%"></span></div>`;

        const chart = buildChart(
          [{ values: card.history, color: "#34d399", fillTop: 0.34 }],
          {
            ceiling: 100,
            ceilingLabel: formatPct(100, fr),
            ariaLabel: t("GPU usage over the last 60 seconds. Hover or press arrow keys to inspect.", "Utilisation GPU sur les 60 dernières secondes. Survolez ou utilisez les flèches pour inspecter."),
            formatScrub: (idx, age) => `${formatPct(card.history[idx], fr, true)} · ${age}`,
          }
        );

        let telemetryNode;
        if (card.tempC !== null) {
          telemetryNode = document.createElement("div");
          telemetryNode.className = "thw-card thw-rows";
          telemetryNode.innerHTML = `
            <div class="thw-row"><span>${t("Temperature", "Température")}</span><strong>${card.tempC} °C</strong></div>
            <div class="thw-row"><span>${t("Power", "Puissance")}</span><strong>${card.powerW} W</strong></div>
            <div class="thw-row"><span>${t("Fan", "Ventilateur")}</span><strong>${formatPct(card.fanPct, fr)}</strong></div>
            <div class="thw-row"><span>${t("Clock", "Horloge")}</span><strong>${card.clockMhz} MHz</strong></div>`;
        } else {
          telemetryNode = document.createElement("p");
          telemetryNode.className = "thw-note";
          telemetryNode.textContent = t(
            "Temperature, power, fan and clock sensors use NVML on NVIDIA GPUs.",
            "Les capteurs de température, puissance, ventilateur et horloge utilisent NVML sur les GPU NVIDIA."
          );
        }

        const gProcs = buildProcesses(t("GPU processes", "Processus GPU"), card.integrated ? [
          { name: "dwm.exe", value: formatPct(2.8, fr, true), share: 0.45 },
          { name: "msedge.exe", value: formatPct(1.1, fr, true), share: 0.22 },
        ] : [
          { name: "dwm.exe", value: formatPct(16.4, fr, true), share: 0.65 },
          { name: "msedge.exe", value: formatPct(9.8, fr, true), share: 0.40 },
          { name: "Code.exe", value: formatPct(4.2, fr, true), share: 0.18 },
        ], "#34d399");

        body.append(head, pills, hero, vramBar, chart, telemetryNode, gProcs, buildFooter());
        return;
      }

      if (activeTab === "ram") {
        const ramPct = state.ramHistory[state.ramHistory.length - 1];
        const available = Math.max(0, state.ramTotal - state.ramUsed);
        const usedPct = clamp((state.ramUsed / state.ramTotal) * 100, 0, 100);
        const cachePct = clamp((state.ramCached / state.ramTotal) * 100, 0, 100 - usedPct);

        const head = document.createElement("div");
        head.className = "thw-head";
        head.innerHTML = `
          <svg class="thw-head-icon" style="color:var(--thw-ram-text)" aria-hidden="true" viewBox="0 0 24 24">${ICONS.ram}</svg>
          <strong>${t("Memory", "Mémoire")}</strong>
          <span class="thw-head-sub">${formatBytes(state.ramTotal, fr)}</span>`;

        const hero = document.createElement("div");
        hero.className = "thw-hero";
        hero.innerHTML = `
          <span class="thw-hero-main">${formatBytes(state.ramUsed, fr)}</span>
          <span class="thw-hero-sub">${formatPct(ramPct, fr)}</span>`;

        const segBar = document.createElement("div");
        segBar.className = "thw-bar-block";
        segBar.innerHTML = `
          <div class="thw-bar-track">
            <span class="thw-bar-fill is-ram-used" style="width:${usedPct.toFixed(1)}%"></span>
            <span class="thw-bar-fill is-ram-cache" style="width:${cachePct.toFixed(1)}%"></span>
          </div>
          <div class="thw-legend">
            <span><i class="thw-swatch is-used" aria-hidden="true"></i>${t("Used", "Utilisée")} ${formatBytes(state.ramUsed, fr)}</span>
            <span><i class="thw-swatch is-cache" aria-hidden="true"></i>${t("Cached", "Cache")} ${formatBytes(state.ramCached, fr)}</span>
          </div>`;

        const chart = buildChart(
          [{ values: state.ramHistory, color: "#a78bfa", fillTop: 0.34 }],
          {
            ceiling: 100,
            ceilingLabel: formatPct(100, fr),
            ariaLabel: t("Memory usage over the last 60 seconds. Hover or press arrow keys to inspect.", "Utilisation mémoire sur les 60 dernières secondes. Survolez ou utilisez les flèches pour inspecter."),
            formatScrub: (idx, age) => `${formatPct(state.ramHistory[idx], fr, true)} · ${age}`,
          }
        );

        const details = document.createElement("div");
        details.className = "thw-card thw-rows";
        details.innerHTML = `
          <div class="thw-row"><span>${t("Available", "Disponible")}</span><strong>${formatBytes(available, fr)}</strong></div>
          <div class="thw-row"><span>${t("Committed", "Validée")}</span><strong>${formatBytesPair(state.ramCommitUsed, state.ramCommitTotal, fr)}</strong></div>
          <div class="thw-row"><span>${t("Cached", "Cache")}</span><strong>${formatBytes(state.ramCached, fr)}</strong></div>`;

        const procs = buildProcesses(t("Top processes", "Processus principaux"), [
          { name: "msedge.exe", value: formatBytes(3.4 * GIB, fr), share: 0.78 },
          { name: "Code.exe", value: formatBytes(2.1 * GIB, fr), share: 0.50 },
          { name: "rust-analyzer.exe", value: formatBytes(1.6 * GIB, fr), share: 0.38 },
          { name: "Discord.exe", value: formatBytes(780 * MIB, fr), share: 0.20 },
          { name: "explorer.exe", value: formatBytes(420 * MIB, fr), share: 0.12 },
        ], "#a78bfa");

        body.append(head, hero, segBar, chart, details, procs, buildFooter());
        return;
      }

      // Network tab
      const rxNow = state.rxHistory[state.rxHistory.length - 1];
      const txNow = state.txHistory[state.txHistory.length - 1];
      const peak = Math.max(...state.rxHistory, ...state.txHistory);
      const ceiling = niceCeiling(peak, 10_000);

      const head = document.createElement("div");
      head.className = "thw-head";
      head.innerHTML = `
        <svg class="thw-head-icon" style="color:var(--thw-rx-text)" aria-hidden="true" viewBox="0 0 24 24">${ICONS.net}</svg>
        <strong>${t("Network", "Réseau")}</strong>
        <span class="thw-head-sub">${state.netInterface} · ${t("Connected", "Connecté")}</span>`;

      const hero = document.createElement("div");
      hero.className = "thw-net-hero";
      hero.innerHTML = `
        <div class="thw-net-col">
          <span class="thw-net-label"><b class="thw-net-rx" aria-hidden="true">↓</b>${t("Download", "Réception")}</span>
          <span class="thw-net-val">${formatRate(rxNow, fr)}</span>
        </div>
        <div class="thw-net-divider" aria-hidden="true"></div>
        <div class="thw-net-col">
          <span class="thw-net-label"><b class="thw-net-tx" aria-hidden="true">↑</b>${t("Upload", "Envoi")}</span>
          <span class="thw-net-val">${formatRate(txNow, fr)}</span>
        </div>`;

      const chart = buildChart(
        [
          { values: state.rxHistory, color: "#38bdf8", fillTop: 0.34 },
          { values: state.txHistory, color: "#fb923c", fillTop: 0.28 },
        ],
        {
          height: 82,
          isNet: true,
          ceiling,
          ceilingLabel: formatRate(ceiling, fr),
          ariaLabel: t("Network download and upload traffic over the last 60 seconds. Hover or press arrow keys to inspect.", "Trafic réseau réception et envoi sur les 60 dernières secondes. Survolez ou utilisez les flèches pour inspecter."),
          formatScrub: (idx, age) =>
            `<span class="thw-net-rx">↓</span> ${formatRate(state.rxHistory[idx], fr)}  <span class="thw-net-tx">↑</span> ${formatRate(state.txHistory[idx], fr)} · ${age}`,
        }
      );

      const linkRow = document.createElement("div");
      linkRow.className = "thw-card thw-rows";
      linkRow.innerHTML = `<div class="thw-row"><span>${t("Link speed", "Vitesse de liaison")}</span><strong>${formatLinkSpeed(state.netLinkBps, fr)}</strong></div>`;

      const boot = document.createElement("div");
      boot.className = "thw-card thw-boot";
      boot.innerHTML = `
        <div class="thw-boot-title">${t("Since boot", "Depuis le démarrage")}</div>
        <div class="thw-boot-vals">
          <span><b class="thw-net-rx" aria-hidden="true">↓</b>${formatBytes(state.netTotalRx, fr)}</span>
          <span><b class="thw-net-tx" aria-hidden="true">↑</b>${formatBytes(state.netTotalTx, fr)}</span>
        </div>`;

      body.append(head, hero, chart, linkRow, boot, buildFooter());
    }

    setTab(activeTab);

    const onSample = () => {
      if (scrubIndex === null) drawBody();
    };
    document.addEventListener("taskless:sample", onSample);

    return {
      setTab: next => setTab(next),
      cleanup: () => document.removeEventListener("taskless:sample", onSample),
    };
  }

  return {
    tick,
    summary,
    formatBytes,
    formatRate,
    render,
  };
})();
