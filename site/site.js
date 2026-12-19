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
  }
  Object.assign($("#language"), { lang: "en", hreflang: "en", href: "?lang=en", textContent: "EN" });
}

const panel = $("#panel"), body = $("#body"), dock = $(".dock"), hint = $("#hint");
const initialHint = hint.textContent;
const icons = [...dock.querySelectorAll("button")];

if (fr) {
  $("#language").setAttribute("aria-label", "English");
  document.querySelectorAll("[data-fr-alt]").forEach(el => { el.alt = el.dataset.frAlt });
}
const desktop = $("#desktop"), intro = $(".intro"), reduced = matchMedia("(prefers-reduced-motion: reduce)");
const defaultZoom = 1.52;
const states = { smoked: false, zoom: defaultZoom, night: false };
const labelOf = id => document.querySelector('[data-open="' + id + '"][aria-label]')?.getAttribute("aria-label");
let active, opener, cleanup, tourIndex, transition, exampleValue, cpuSample = 8;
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
  results.setAttribute("aria-live","polite");
  const apps = [
    ["Photos", "photo", "switch"],
    [t("Music","Musique"), "sound", "sound"],
    ["Taskless", "settings", "settings"],
    [t("Displays", "Écrans"), "displays","displays"],
    [t("Calculator", "Calculatrice"), "calc", "search"],
    [t("Connections","Connexions"), "control","control"]
  ];
  const commands = [
    [t("Sound settings","Paramètres audio"), "sound", "sound", "sound son audio volume"],
    [t("Taskless settings","Réglages de Taskless"), "settings", "settings", "taskless settings dock"],
    [t("Wi-Fi networks","Réseaux Wi-Fi"), "control", "control", "wifi wi-fi bluetooth"],
    [t("Display settings","Paramètres d’affichage"), "displays", "displays", "display screen ecran écran"]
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
      list = commands.filter(([name,,,keys]) => (name.toLowerCase() + " " + keys).includes(q.slice(1).trim()))
        .map(([name,id,icon]) => [name,id,icon,t("Command","Commande")]);
    } else if (answer) {
      list = [[answer,"answer","search",t("Use result","Utiliser le résultat")]];
    } else {
      const files = q.length < 2 ? [] : [["Coast.jpg","photo","start",t("File","Fichier")],["Photos","photo","start",t("Folder","Dossier")]];
      list = [...apps,...files].filter(([name]) => name.toLowerCase().includes(q));
    }
    selected = 0;
    results.replaceChildren();
    results.classList.toggle("list-grid",start && !q);
    if (!list.length) element(results,"p",t("No sample matches. Try an example above.","Aucun résultat. Essayez un exemple ci-dessus."),"detail");
    list.forEach(([name,mode,icon,kind],i) => {
      const row = element(results,"button",undefined,"line result");
      if (!i && !(start && !q)) row.classList.add("current");
      row.innerHTML = '<svg aria-hidden="true"><use href="dock.svg#' + icon + '"/></svg>';
      element(row,"strong",name);
      element(row,"span",kind || "Application");
      row.onclick = () => {
        if (mode === "answer") {
          results.replaceChildren();
          element(results,"p",input.value + " = " + answer,"detail");
          input.value = answer;
          input.focus();
          input.setSelectionRange(answer.length, answer.length);
        } else if (mode === "calc") {
          if (start) return openPanel("search","200 - 10%");
          input.value = "200 - 10%";
          update(); input.focus(); input.select();
        } else openPanel(mode);
      };
      animate(row,[{ opacity: 0, transform: "translateY(4px)" },{ opacity: 1, transform: "none" }],135);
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
    input.focus({preventScroll:true}); input.select();
  }
}

function theme(night) {
  states.night = night;
  desktop.classList.toggle("night",night);
  $("#theme").setAttribute("aria-pressed",night);
  $("#theme use").setAttribute("href",night ? "#sun" : "#moon");
  const toggle = $("#night-option");
  if (toggle) toggle.checked = night;
}
$("#theme").onclick = () => theme(!states.night);
for (let i=1;i<=86;i++) {
  const star = element($(".stars"),"i");
  star.style.cssText = "top:" + (i*i*73 % 475)/10 + "%;left:" + (i*833 % 999)/10 + "%;opacity:"+(.2+i%8/10);
}
document.addEventListener("taskless:brightness",e => {
  $(".sky").style.setProperty("--light",.35 + e.detail * .0087);
});

function settings() {
  body.append($("#dock-options").content.cloneNode(true));
  const preview = $(".preview-dock");
  const items = icons.map(icon => {
    const item = element(preview,"span");
    item.append(icon.querySelector("svg").cloneNode(true));
    return item;
  });
  const middle = (items.length - 1) / 2;
  const range = $("#zoom-level"), amount = $(".zoom-label output");
  const less = $(".zoom-track button:first-child"), more = $(".zoom-track button:last-child");
  const glass = $("#smoke-option"), night = $("#night-option");
  const reset = $(".reset-dock");
  const format = new Intl.NumberFormat(fr ? "fr" : "en", { minimumFractionDigits: 2, maximumFractionDigits: 2 });
  const show = center => spreadIcons(preview,items,center,states.zoom - 1);
  function setZoom(value) {
    range.value = value;
    states.zoom = range.valueAsNumber;
    range.style.setProperty("--fill",100 * (states.zoom - range.min) / (range.max - range.min) + "%");
    amount.value = format.format(states.zoom) + "×";
    range.setAttribute("aria-valuetext",amount.value);
    less.disabled = states.zoom <= +range.min;
    more.disabled = states.zoom >= +range.max;
    show(middle);
  }
  function setGlass(smoked) {
    states.smoked = glass.checked = smoked;
    for (const shelf of [dock,preview]) shelf.classList.toggle("smoked",smoked);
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
  reset.onclick = () => { changeZoom(defaultZoom); setGlass(false); theme(false) };
  preview.onpointermove = event => {
    if (reduced.matches) return;
    const rect = preview.getBoundingClientRect();
    show(Math.max(0, Math.min(items.length-1, (event.clientX - rect.left) / rect.width * items.length - .5)));
  };
  preview.onpointerleave = () => show(middle);
  return () => { reset.onclick = null };
}

// Move neighbouring icons out of the way, without reflowing the shelf.
let resetTimer, waveTimers = [];
function magnify(center) {
  clearTimeout(resetTimer);
  const size = icons[0].offsetWidth;
  const room = Math.max(0,desktop.clientWidth - dock.offsetWidth - 14);
  const lift = reduced.matches ? 0 : Math.min(states.zoom-1,room / (size * 2.4));
  spreadIcons(dock,icons,center,lift);
}
function spreadIcons(shelf,items,center,lift) {
  const widths = items.map((item,i) => center == null ? 0 : lift * Math.exp(-1.1*(i-center)**2));
  const spread = widths.reduce((a,b) => a+b,0)/2;
  let x = -spread;
  shelf.style.setProperty("--spread","calc(var(--icon) * " + spread + ")");
  items.forEach((icon,i) => {
    const extra = widths[i];
    icon.style.setProperty("--scale",1+widths[i]);
    icon.style.setProperty("--offset",(x+extra/2)*100+"%");
    x += extra;
  });
}
function resetZoom(delay) {
  clearTimeout(resetTimer);
  resetTimer = setTimeout(() => magnify(null),delay);
}
function cancelWave() {
  waveTimers.forEach(clearTimeout);
  waveTimers = [];
}
icons.forEach((icon,i) => {
  icon.onpointerenter = e => {
    if (e.pointerType === "touch") return;
    cancelWave(); magnify(i);
  };
  icon.onfocus = () => { if (icon.matches(":focus-visible")) magnify(i) };
  icon.onblur = () => resetZoom(0);
});
dock.onpointerleave = () => resetZoom(60);
if (!reduced.matches && matchMedia("(hover:hover)").matches) {
  waveTimers = icons.map((_,i) => setTimeout(() => magnify(i), 850+i*135));
  waveTimers.push(setTimeout(() => magnify(null), 850+icons.length*135));
}
window.addEventListener("resize",() => magnify(null));

// Guided steps use the same panels as the dock.
const tour = [
  ["search", t("Change the calculation.", "Modifiez le calcul.")],
  ["switch", t("Select a window or use the arrows.", "Choisissez une fenêtre ou utilisez les flèches.")],
  ["sound", t("Skip a track or mute an app.", "Changez de morceau ou coupez le son d’une appli.")],
  ["control", t("Adjust the brightness of the coast.", "Modifiez la luminosité de la côte.")],
  ["displays", t("Disconnect display 2, then reconnect it.", "Débranchez l’écran 2, puis rebranchez-le.")],
  ["settings", t("Change the dock or switch to night.", "Réglez le dock ou passez en mode nuit.")]
];
function guideStep(index) {
  if (index === tour.length) return closePanel();
  const [id, text] = tour[index];
  $("#back").disabled = index === 0;
  $("#step").textContent = (index+1) + "/" + tour.length + " · " + text;
  $("#next").textContent = index === tour.length-1 ? t("Finish","Terminer") : t("Next","Suivant");
  openPanel(id, index === 0 ? "200 - 10%" : undefined, index);
}
$("#tour-start").onclick = e => { opener = e.currentTarget; guideStep(0) };
$("#next").onclick = () => guideStep(tourIndex+1);
$("#back").onclick = () => guideStep(tourIndex-1);

function stats() {
  const meter = (key,n) => {
    const row = element(body,"div",undefined,"line");
    element(row,"strong",key);
    const bar = element(element(row,"div",undefined,"meter"),"i");
    bar.style.width = n+"%";
    const text = element(row,"output",n+"%");
    return value => { bar.style.width = value+"%"; text.value = value+"%" };
  };
  const cpu = meter(t("Processor","Processeur"),cpuSample);
  const gpu = meter(t("Graphics","Graphiques"),12);
  meter(t("Memory","Mémoire"),34);
  element(body,"p",t("Sample readings. On Windows, click a reading in the top bar to open Task Manager.",
    "Données d’exemple. Dans Windows, cliquez sur une mesure de la barre pour ouvrir le Gestionnaire des tâches."),"detail");
  const change = () => { cpu(cpuSample); gpu(10+cpuSample%9) };
  document.addEventListener("taskless:sample",change);
  return () => document.removeEventListener("taskless:sample",change);
}

function markActive(id) {
  active = id;
  for (const button of desktop.querySelectorAll("[data-open]")) {
    button.setAttribute("aria-expanded",button.dataset.open===id);
    if (icons.includes(button)) button.setAttribute("aria-pressed",button.dataset.open===id);
  }
  hint.textContent = id ? t("Interactive preview · Sample data","Démo interactive · Données d’exemple") : initialHint;
}
function origin(id) {
  const target = $('.dock [data-open="' + id + '"]') || (id === "stats" ? $(".stats") : icons[0]);
  const rect = panel.getBoundingClientRect(), icon = target.getBoundingClientRect();
  const dx = icon.left+icon.width/2-rect.left-rect.width/2;
  const dy = icon.top+icon.height/2-rect.top-rect.height/2;
  return "translate("+dx+"px,"+dy+"px) scale(.14,.08)";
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
  transition = animate(panel,[{opacity:1,transform:"none"},{opacity:0,transform:end}],240);
  transition?.effect.updateTiming({easing:"cubic-bezier(.44,0,.7,.3)"});
  if (transition) transition.onfinish = finish;
  else finish();
  animate(intro,[{opacity:0,scale:".97"},{opacity:1,scale:"1"}],255);
  if (opener?.isConnected) opener.focus({preventScroll:true});
  opener = null;
}
function openPanel(id, query, step) {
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
  $("#panel-title").textContent = id === "photo" ? "Coast.jpg" : labelOf(id);
  $("#tour").hidden = step === undefined;
  body.replaceChildren();
  panel.scrollTop = 0;
  panel.focus({preventScroll:true});
  switch (id) {
    case "start": case "search": search(id==="start",query); break;
    case "switch": cleanup = renderSwitcher(body,t); break;
    case "control": case "sound": cleanup = renderAudioDemo(body,t,id); break;
    case "displays": cleanup = renderDisplays(body,t); break;
    case "settings": cleanup = settings(); break;
    case "stats": cleanup = stats(); break;
    case "photo":
      Object.assign(element(body,"img",undefined,"photo"),{src:"coast.jpg",alt:t("The coast and lighthouse","La côte et le phare")});
      break;
  }
  const rect = panel.getBoundingClientRect();
  const start = previous ? "scale("+old.width/rect.width+","+old.height/rect.height+")" : origin(id);
  transition = animate(panel,[{opacity:previous ? .7 : 0,transform:start},{opacity:1,transform:"none"}],previous ? 225 : 355);
  if (previous) animate(body,[{opacity:0},{opacity:1}],220);
  const icon = $('.dock [data-open="'+id+'"] svg');
  if (icon) animate(icon,[{transform:"none"},{transform:"translateY(-21%)",offset:.37},{transform:"none"}],420);
}
document.querySelectorAll("[data-open]").forEach(button => button.onclick = () => {
  const id = button.dataset.open;
  if (id===active && desktop.contains(button)) return closePanel();
  if (!desktop.contains(button)) desktop.scrollIntoView({block:"start",behavior:"instant"});
  opener = button;
  openPanel(id, button.matches(".try") ? exampleValue : undefined);
});
$("#close").onclick = closePanel;
$(".brand").onclick = closePanel;
document.addEventListener("keydown",event => {
  if (event.key === "Escape" && active) closePanel();
  if (event.altKey && event.code === "Space" && !event.repeat && !event.ctrlKey && !event.metaKey) {
    event.preventDefault();
    desktop.scrollIntoView({block:"start",behavior:"instant"});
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
  const strings = ["Photos",t("> sound","> son"),"200 - 10%"];
  function type(i, n) {
    if (document.hidden || active || reduced.matches || i === strings.length) return stopTyping();
    const text = strings[i];
    exampleValue = text;
    prompt.textContent = text.slice(0,n);
    typing = n < text.length ? setTimeout(() => type(i,n+1),95) : setTimeout(() => type(i+1,0),1650);
  }
  typing = setTimeout(() => type(0,0),1650);
}
reduced.addEventListener("change",() => { stopTyping(); cancelWave(); magnify(null) });

const clockFormat = new Intl.DateTimeFormat(fr ? "fr-FR" : "en-GB",{hour:"2-digit",minute:"2-digit"});
const samples = [8,12,9,24,10,14,32,12,19,10,8,7,10,12,24,21,11,9,16,19,6,8];
let tick, sample = 0, visible = true;
function refresh() {
  clearTimeout(tick);
  if (!visible || document.hidden) return;
  $("#clock").textContent = clockFormat.format(new Date());
  if (!reduced.matches) {
    sample = (sample+1)%samples.length;
    cpuSample = samples[sample];
    $("#cpu").textContent = cpuSample+"%";
    $("#graph").setAttribute("points",Array.from({length:10},(_,i) =>
      (6*i)+","+(17-samples[(sample+i+samples.length-9)%samples.length]*.45)).join(" "));
    if (active==="stats") document.dispatchEvent(new Event("taskless:sample"));
  }
  tick = setTimeout(refresh,reduced.matches ? 10000 : 1800);
}
document.addEventListener("visibilitychange",refresh);
new IntersectionObserver(([entry]) => { visible = entry.isIntersecting; refresh() }).observe(desktop);
refresh();

// Introduce the real product views as the desktop scrolls out of sight.
const reveal = new IntersectionObserver(entries => {
  for (const entry of entries) {
    if (!entry.isIntersecting) continue;
    reveal.unobserve(entry.target);
    animate(entry.target,[{opacity:.2,transform:"translateY(25px)"},{opacity:1,transform:"none"}],550);
  }
}, {threshold:.1});
for (const el of document.querySelectorAll(".gallery-window,.shortcuts,.release-inner")) reveal.observe(el);

const captions = [
  [$("#caption").textContent,$("#gallery-try").textContent,"settings"],
  [t("Pick a layout, then click a window or use the arrows to switch apps.","Choisissez une vue, puis cliquez sur une fenêtre ou utilisez les flèches pour changer d’application.")],
  [t("Choose your output, adjust each app and skip tracks. The preview uses sample data.","Changez de sortie, réglez chaque application et passez au morceau suivant. L’aperçu utilise des données d’exemple."),t("Open the mixer","Ouvrir le mixeur"),"sound"]
];
const gallery = [...document.querySelectorAll("[data-gallery]")];
const galleryFrames = [...$("#gallery-window").children];
let clearSwitcher;
gallery.forEach((button,i) => {
  button.onclick = () => {
    const frame = galleryFrames[i];
    if (!frame.hidden) return;
    clearSwitcher?.();
    clearSwitcher = undefined;
    button.parentElement.style.setProperty("--tab", i);
    gallery.forEach((b,j) => b.setAttribute("aria-pressed",i===j));
    galleryFrames.forEach((el,j) => { el.hidden = i!==j });
    if (button.dataset.gallery === "switch") clearSwitcher = renderSwitcher(frame, t);
    animate(frame,[{opacity:.25},{opacity:1}],300);
    const [caption,label,mode] = captions[i];
    $("#caption").textContent = caption;
    $("#gallery-try").hidden = !mode;
    if (mode) {
      $("#gallery-try").textContent = label;
      $("#gallery-try").dataset.open = mode;
    }
  };
});
gallery.find(button => button.dataset.gallery === params.get("gallery"))?.click();

// A shared link can open any of the seven dock previews.
icons.find(icon => icon.dataset.open === params.get("demo"))?.click();
