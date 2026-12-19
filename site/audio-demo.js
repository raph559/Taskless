"use strict";

// Local examples shared by the two panels, as in the first-run window.
window.renderAudioDemo = (() => {
  const tracks = [
    { title: "Solstice", artist: "June Bay", duration: 180, art: "sunset" },
    { title: "Night Ferry", artist: "Olivine", duration: 203, art: "ferry" },
    { title: "North Shore", artist: "June Bay", duration: 227, art: "shore" },
  ];
  const player = { track: 0, elapsed: 45, started: null };
  const channels = [64, 24, 78, 50].map(level => ({ level, muted: false }));
  const radios = ["wifi", "bluetooth"].map(name => ({
    name, enabled: true, connected: 0, known: new Set([0, 1]),
  }));
  let brightness = 75;
  let output = 0;

  const icons = {
    volume: "M3 9h4l5-4v14l-5-4H3z M16 8a6 6 0 0 1 0 8 M19 5a10 10 0 0 1 0 14",
    mute: "M3 9h4l5-4v14l-5-4H3z M16 9l6 6m0-6-6 6",
    sun: "M17 12a5 5 0 1 1-10 0 5 5 0 0 1 10 0 M12 2v2m0 16v2M2 12h2m16 0h2M5 5l1.5 1.5m11 11L19 19M5 19l1.5-1.5m11-11L19 5",
    browser: "M22 12a10 10 0 1 1-20 0 10 10 0 1 1 20 0 M2 12h20 M12 2q-9 10 0 20 9-10 0-20Z",
    note: "M9 17V6l10-2v11M9 10l10-2M9 17a3 2.5 0 1 1-6 0 3 2.5 0 1 1 6 0 M19 15a3 2.5 0 1 1-6 0 3 2.5 0 1 1 6 0",
    speaker: "M5 3h14v18H5z M16 14a4 4 0 1 1-8 0 4 4 0 0 1 8 0M12 6v1",
    headphones: "M3 15v-4a9 9 0 0 1 18 0v4M3 12h5v8H5a2 2 0 0 1-2-2zM21 12h-5v8h3a2 2 0 0 0 2-2z",
    wifi: "M2 9a15 15 0 0 1 20 0M5 12a10.5 10.5 0 0 1 14 0M8 15a6 6 0 0 1 8 0M11 18a1.5 1.5 0 0 1 2 0l-1 1Z",
    bluetooth: "M6 6l12 11-6 5V2l6 5L6 18",
    chevron: "M6 9l6 6 6-6",
    check: "M4 13l5 5L20 6",
    play: "M6 4Q6 2 8 3l13 8q2 1 0 2L8 21q-2 1-2-1z",
    pause: "M6 4h4v16H6z M14 4h4v16h-4z",
    prev: "M4 4v16M20 4 7 12l13 8z",
    next: "M20 4v16M4 4l13 8-13 8z",
  };
  const icon = key => `<svg class="tad-icon" aria-hidden="true" viewBox="0 0 24 24"><path d="${icons[key]}"/></svg>`;
  const range = label => `<input type="range" min="0" max="100" aria-label="${label}">`;

  function setRange(input, value) {
    input.value = value;
    input.parentElement.style.setProperty("--tad-amount", value / input.max);
    input.setAttribute("aria-valuetext", value + "%");
  }

  function renderSound(root, t, expanded) {
    const devices = [t("Headphones", "Casque"), t("Speakers", "Haut-parleurs")];
    const names = ["Volume", t("Browser", "Navigateur"), t("Music", "Musique"), t("System", "Système")];
    const symbols = ["volume", "browser", "note", "speaker"];
    root.innerHTML = `
      <div class="tad-heading">
        <strong>${expanded ? names[0] : t("Sound", "Son")}</strong><output></output>
        <label class="tad-device">
          <span></span>
          <select class="tad-output" aria-label="${t("Audio output", "Sortie audio")}">
            ${devices.map(name => `<option>${name}</option>`).join("")}
          </select>
          ${icon("chevron")}
        </label>
      </div>
      <div class="tad-channel tad-level">
        <button class="tad-mute" type="button"></button>${range(names[0])}
      </div>
      ${expanded ? `<div class="tad-apps">${names.slice(1).map(name => `
        <div class="tad-channel tad-app">
          <button type="button" class="tad-mute"><span></span>${name}</button>
          ${range(name)}
        </div>`).join("")}</div>` : ""}`;

    const picker = root.querySelector(".tad-output");
    picker.selectedIndex = output;
    picker.onchange = () => {
      output = picker.selectedIndex;
      picker.previousElementSibling.innerHTML = icon(output ? "speaker" : "headphones") + devices[output];
    };
    picker.onchange();
    root.querySelectorAll(".tad-channel").forEach((row, i) => {
      const channel = channels[i];
      const input = row.querySelector("input");
      const mute = row.querySelector(".tad-mute");
      const symbol = mute.querySelector("span") || mute;
      mute.setAttribute("aria-label", i
        ? t("Mute ", "Couper le son de ") + names[i]
        : t("Mute all audio", "Couper le son"));
      function update() {
        const level = channel.muted ? 0 : channel.level;
        const muted = level === 0;
        setRange(input, level);
        mute.setAttribute("aria-pressed", muted);
        if (symbol.dataset.muted !== String(muted)) {
          symbol.dataset.muted = muted;
          symbol.innerHTML = icon(muted ? "mute" : symbols[i]);
        }
        if (!i) root.querySelector("output").textContent = level + "%";
      }
      mute.onclick = () => {
        channel.muted = !channel.muted;
        update();
      };
      input.oninput = () => {
        channel.muted = !input.valueAsNumber;
        if (!channel.muted) channel.level = input.valueAsNumber;
        update();
      };
      update();
    });
  }

  function renderControl(root, t) {
    const titles = ["Wi-Fi", "Bluetooth"];
    const devices = [[t("Home", "Maison"), "Studio 5G", "Café"], ["Buds", "Mini Speaker", "Arc Mini"]];
    const heading = t("Brightness", "Luminosité");
    root.innerHTML = `
      <div class="tad-radios">
        ${radios.map((radio, i) => `
          <div class="tad-${radio.name}">
            <button type="button" class="tad-toggle" aria-label="${titles[i]}">${icon(radio.name)}</button>
            <button type="button" class="tad-expand" aria-expanded="false">
              <span><strong>${titles[i]}</strong><small></small></span>${icon("chevron")}
            </button>
          </div>`).join("")}
      </div>
      <div class="tad-connections" hidden></div>
      <div class="tad-brightness">
        <div class="tad-heading"><strong>${heading}</strong><output></output></div>
        <div class="tad-level">${icon("sun")}${range(heading)}</div>
      </div>`;
    const light = root.querySelector("input");
    function updateLight() {
      setRange(light, brightness);
      root.querySelector("output").textContent = brightness + "%";
    }
    light.oninput = () => {
      brightness = light.valueAsNumber;
      updateLight();
      document.dispatchEvent(new CustomEvent("taskless:brightness", { detail: brightness }));
    };
    updateLight();

    const list = root.querySelector(".tad-connections");
    let open = -1;
    function update() {
      radios.forEach((radio, i) => {
        const row = root.querySelector(".tad-" + radio.name);
        row.querySelector(".tad-toggle").setAttribute("aria-pressed", radio.enabled);
        const expand = row.querySelector(".tad-expand");
        expand.setAttribute("aria-expanded", open === i);
        expand.disabled = !radio.enabled;
        row.querySelector("small").textContent = radio.enabled
          ? devices[i][radio.connected] || t("On", "Activé")
          : t("Off", "Désactivé");
      });
      list.hidden = open < 0;
      list.replaceChildren();
      if (list.hidden) return;
      const radio = radios[open];
      const groups = [
        open ? t("Paired devices", "Appareils associés") : t("Saved networks", "Réseaux enregistrés"),
        t("Nearby", "À proximité"),
      ];
      const entries = [...devices[open].keys()].sort((a, b) => (b === radio.connected) - (a === radio.connected));
      groups.forEach((name, group) => {
        const ids = entries.filter(id => radio.known.has(id) === (group === 0));
        if (!ids.length) return;
        const header = document.createElement("small");
        header.textContent = name;
        list.append(header);
        for (const id of ids) {
          const button = document.createElement("button");
          button.type = "button";
          const active = id === radio.connected;
          button.setAttribute("aria-pressed", active);
          button.innerHTML = icon(radio.name) + devices[open][id] + (active ? icon("check") : "");
          button.onclick = () => {
            radio.known.add(id);
            radio.connected = active ? -1 : id;
            const opener = root.querySelector(".tad-" + radio.name + " .tad-expand");
            open = -1;
            update();
            opener.focus({ preventScroll: true });
          };
          list.append(button);
        }
      });
    }
    radios.forEach((radio, i) => {
      const row = root.querySelector(".tad-" + radio.name);
      row.querySelector(".tad-toggle").onclick = () => {
        radio.enabled = !radio.enabled;
        if (!radio.enabled && open === i) open = -1;
        update();
      };
      row.querySelector(".tad-expand").onclick = () => {
        open = open === i ? -1 : i;
        update();
      };
    });
    update();
  }

  // Keep the controls still while the artwork and its two lines of type crossfade.
  function renderPlayer(root, t) {
    const transport = (name, label) =>
      `<button type="button" class="tad-${name}" aria-label="${label}">${icon(name)}</button>`;
    root.innerHTML = `
      <div class="tad-records" aria-live="polite">
        ${tracks.map(track => `
          <div class="tad-record tad-${track.art}">
            <div class="tad-song">
              <div class="tad-cover" aria-hidden="true"><i></i></div>
              <div><strong>${track.title}</strong><span>${track.artist}</span>
                <small>${t("Music · Demo", "Musique · Démo")}</small>
              </div>
            </div>
          </div>`).join("")}
      </div>
      <div class="tad-pulse" aria-hidden="true"><i></i><i></i><i></i><i></i><i></i></div>
      <div class="tad-scrub">${range(t("Track position", "Position dans le morceau"))}
        <span></span><span></span>
      </div>
      <div class="tad-transport">
        ${transport("prev", t("Previous track", "Morceau précédent"))}
        ${transport("play", t("Play", "Lecture"))}
        ${transport("next", t("Next track", "Morceau suivant"))}
      </div>`;
    const seek = root.querySelector("input");
    const [elapsed, left] = root.querySelectorAll(".tad-scrub span");
    const play = root.querySelector(".tad-play");
    const records = root.querySelectorAll(".tad-record");
    const time = s => Math.floor(s / 60) + ":" + String(s % 60).padStart(2, "0");
    let timer;
    let visibleTrack;
    function select(step) {
      player.track = (player.track + step + tracks.length) % tracks.length;
      player.elapsed = 0;
      if (player.started !== null) player.started = performance.now();
      refresh();
    }
    function refresh() {
      clearTimeout(timer);
      const duration = tracks[player.track].duration;
      const playing = player.started !== null;
      if (playing) {
        // Account for time spent in other demos without leaving a timer running.
        const seconds = Math.floor((performance.now() - player.started) / 1000);
        player.started += seconds * 1000;
        player.elapsed += seconds;
        if (player.elapsed >= duration) {
          player.elapsed %= tracks.reduce((sum, track) => sum + track.duration, 0);
          while (player.elapsed >= tracks[player.track].duration) {
            player.elapsed -= tracks[player.track].duration;
            player.track = (player.track + 1) % tracks.length;
          }
        }
        if (!document.hidden) timer = setTimeout(refresh, 1000 - (performance.now() - player.started));
      }
      if (visibleTrack !== player.track) {
        visibleTrack = player.track;
        records.forEach((record, i) => record.setAttribute("aria-hidden", i !== player.track));
        seek.max = tracks[player.track].duration;
      }
      if (play.dataset.playing !== String(playing)) {
        play.dataset.playing = playing;
        play.innerHTML = icon(playing ? "pause" : "play");
        play.setAttribute("aria-label", playing ? "Pause" : t("Play", "Lecture"));
      }
      setRange(seek, player.elapsed);
      elapsed.textContent = time(player.elapsed);
      left.textContent = "−" + time(seek.max - player.elapsed);
      seek.setAttribute("aria-valuetext", elapsed.textContent + " / " + time(seek.max));
    }
    play.onclick = () => {
      player.started = player.started === null ? performance.now() : null;
      refresh();
    };
    root.querySelector(".tad-prev").onclick = () => select(-1);
    root.querySelector(".tad-next").onclick = () => select(1);
    seek.oninput = () => {
      player.elapsed = seek.valueAsNumber;
      if (player.started !== null) player.started = performance.now();
      refresh();
    };
    document.addEventListener("visibilitychange", refresh);
    refresh();
    return () => {
      clearTimeout(timer);
      document.removeEventListener("visibilitychange", refresh);
    };
  }

  return (host, t, mode) => {
    const control = mode === "control";
    host.innerHTML = `<div class="tad-demo">
      ${control ? '<div class="tad-control"></div>' : ""}
      <div class="tad-sound"></div><div class="tad-player"></div>
    </div>`;
    if (control) renderControl(host.querySelector(".tad-control"), t);
    renderSound(host.querySelector(".tad-sound"), t, !control);
    return renderPlayer(host.querySelector(".tad-player"), t);
  };
})();
