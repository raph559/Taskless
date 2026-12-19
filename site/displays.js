"use strict";

// Keep the window's home separate from its temporary position while unplugged.
function renderDisplays(host, t) {
  let home = 2;
  let connected = true;
  const surfaces = [
    { key: "bar", name: t("Top bar", "Barre du haut"), enabled: [true, true] },
    { key: "dock", name: "Dock", enabled: [true, false] },
  ];

  const demo = document.createElement("div");
  demo.className = "tdp-demo";
  const icons = ["start", "search", "switch", "sound", "settings"]
    .map(icon => `<svg><use href="dock.svg#${icon}"/></svg>`).join("");
  function monitor(number) {
    return `
      <div class="tdp-monitor">
        <div class="tdp-wall">
          <div class="tdp-bar"></div>
          <div class="tdp-dock">${icons}</div>
        </div>
        <span class="tdp-number">${number}</span>
      </div>`;
  }
  demo.innerHTML = `
    <div class="tdp-scene" aria-hidden="true">
      ${monitor(1)}${monitor(2)}
      <div class="tdp-track">
        <div class="tdp-photo">
          <span>Photos</span>
          <svg viewBox="0 0 160 80" preserveAspectRatio="none">
            <circle cx="92" cy="47" r="15" fill="#ffefa4"/>
            <path d="M0 29L28 46 43 41 73 57H0M160 28L138 38 122 39 104 56H160" fill="#9e4b7f"/>
            <path d="M77 58H104L94 60H73M85 62H108L101 64H81M76 67H95L90 69H71" fill="#ffcc92"/>
            <path d="M0 43L46 58 68 67 95 73 114 66 138 60 160 41V80H0" fill="#453365"/>
            <path d="M0 55L23 59 59 76 101 79 160 58V80H0" fill="#231c42"/>
          </svg>
        </div>
      </div>
    </div>
    <div class="tdp-options"></div>
    <div class="tdp-actions">
      <button class="tdp-move" type="button"></button>
      <button class="tdp-connect" type="button"></button>
    </div>
    <div class="tdp-status" role="status"></div>`;
  host.replaceChildren(demo);

  const scene = demo.querySelector(".tdp-scene");
  const monitors = scene.querySelectorAll(".tdp-monitor");
  const options = demo.querySelector(".tdp-options");
  const move = demo.querySelector(".tdp-move");
  const connect = demo.querySelector(".tdp-connect");
  const status = demo.querySelector(".tdp-status");

  for (const surface of surfaces) {
    surface.inputs = surface.enabled.map((_, i) => {
      const label = document.createElement("label");
      label.className = "tdp-choice";
      const input = document.createElement("input");
      input.type = "checkbox";
      input.setAttribute("aria-label", surface.name + t(" on display ", " sur l’écran ") + (i + 1));
      input.onchange = () => {
        if (!input.checked && !surface.enabled[1 - i]) {
          input.checked = true;
          status.textContent = t("Turn it on for the other display first.", "Activez cette option sur l’autre écran d’abord.");
          return;
        }
        surface.enabled[i] = input.checked;
        update();
      };
      label.append(surface.name, input);
      options.append(label);
      return input;
    });
  }

  function update() {
    const current = connected ? home : 1;
    scene.dataset.display = current;
    scene.classList.toggle("tdp-offline", !connected);
    for (const surface of surfaces) {
      surface.inputs.forEach((input, i) => {
        input.checked = connected ? surface.enabled[i] : i === 0;
        input.disabled = !connected;
        monitors[i].classList.toggle("tdp-with-" + surface.key, input.checked);
      });
    }
    connect.textContent = connected
      ? t("Disconnect display 2", "Débrancher l’écran 2")
      : t("Reconnect display 2", "Rebrancher l’écran 2");
    move.textContent = connected
      ? t("Move to display ", "Déplacer vers l’écran ") + (3 - current)
      : t("Keep Photos here", "Garder Photos ici");
    move.disabled = !connected && home === 1;
    status.textContent = !connected && home === 2
      ? t("Photos will return to display 2 when it reconnects.", "Photos reviendra sur l’écran 2 à la reconnexion.")
      : t("Photos is on display ", "Photos est sur l’écran ") + current + ".";
  }

  move.onclick = () => {
    home = connected ? 3 - home : 1;
    update();
  };
  connect.onclick = () => {
    connected = !connected;
    update();
  };
  update();
}
