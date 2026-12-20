"use strict";

// Frosted-glass Clock & Calendar panel matching Taskless's native calendar flyout.
// Features live local clock, locale-aware monthly calendar (Monday in FR, Sunday in EN),
// ISO-8601 week numbers, prev/next month navigation, Today jump, and DST-aware World Clocks.
window.renderCalendarDemo = (host, t) => {
  const fr = t("en", "fr") === "fr";
  const locale = fr ? "fr-FR" : "en-US";
  const weekStartsMonday = fr;
  const reduced = matchMedia("(prefers-reduced-motion: reduce)");

  const now0 = new Date();
  let viewYear = now0.getFullYear();
  let viewMonth = now0.getMonth();
  let selectedDate = null;
  let feedbackText = "";
  let tickTimer;

  const capitalize = str => str ? str.charAt(0).toUpperCase() + str.slice(1) : str;

  function sameDay(a, b) {
    return a && b && a.getFullYear() === b.getFullYear() && a.getMonth() === b.getMonth() && a.getDate() === b.getDate();
  }

  // Exact ISO-8601 week number (Monday-based, week 1 contains Jan 4 / first Thursday).
  function isoWeekNumber(year, month, day) {
    const d = new Date(Date.UTC(year, month, day));
    const dayNum = d.getUTCDay() || 7;
    d.setUTCDate(d.getUTCDate() + 4 - dayNum);
    const yearStart = new Date(Date.UTC(d.getUTCFullYear(), 0, 1));
    return Math.ceil((((d - yearStart) / 86400000) + 1) / 7);
  }

  function localTzLabel(date) {
    const tz = Intl.DateTimeFormat().resolvedOptions().timeZone || "";
    const offsetMin = -date.getTimezoneOffset();
    const sign = offsetMin >= 0 ? "+" : "-";
    const abs = Math.abs(offsetMin);
    const hh = Math.floor(abs / 60);
    const mm = abs % 60;
    const utc = `UTC${sign}${hh}${mm ? ":" + String(mm).padStart(2, "0") : ""}`;
    if (!tz) return utc;
    const city = tz.split("/").pop().replace(/_/g, " ");
    return `${city} · ${utc}`;
  }

  function worldClockMetrics(date, timeZone) {
    const timeFmt = new Intl.DateTimeFormat(fr ? "fr-FR" : "en-GB", {
      timeZone,
      hour: "2-digit",
      minute: "2-digit",
      hour12: false,
    });
    const partsFmt = new Intl.DateTimeFormat("en-CA", {
      timeZone,
      year: "numeric",
      month: "2-digit",
      day: "2-digit",
      hour: "2-digit",
      minute: "2-digit",
      hour12: false,
    });
    const parts = Object.fromEntries(partsFmt.formatToParts(date).map(p => [p.type, Number(p.value)]));
    const remoteAsUtc = Date.UTC(parts.year, parts.month - 1, parts.day, parts.hour % 24, parts.minute);
    const localAsUtc = Date.UTC(
      date.getFullYear(),
      date.getMonth(),
      date.getDate(),
      date.getHours(),
      date.getMinutes()
    );
    const diffMin = Math.round((remoteAsUtc - localAsUtc) / 60000);
    const diffHours = diffMin / 60;

    const remoteDay = Date.UTC(parts.year, parts.month - 1, parts.day);
    const localDay = Date.UTC(date.getFullYear(), date.getMonth(), date.getDate());
    const dayDiff = Math.round((remoteDay - localDay) / 86400000);

    const dayWord = dayDiff < 0
      ? t("Yesterday", "Hier")
      : dayDiff > 0
        ? t("Tomorrow", "Demain")
        : t("Today", "Aujourd’hui");

    let offsetStr;
    if (diffMin === 0) {
      offsetStr = fr ? "+0 h" : "+0h";
    } else {
      const sign = diffMin > 0 ? "+" : "-";
      const absH = Math.abs(diffHours);
      const formatted = Number.isInteger(absH)
        ? String(absH)
        : absH.toFixed(1).replace(".", fr ? "," : ".");
      offsetStr = fr ? `${sign}${formatted} h` : `${sign}${formatted}h`;
    }

    return {
      time: timeFmt.format(date),
      delta: `${dayWord}, ${offsetStr}`,
    };
  }

  function pickWorldClocks() {
    const localZone = Intl.DateTimeFormat().resolvedOptions().timeZone || "";
    const candidates = [
      { tz: "America/New_York", label: "New York" },
      { tz: "Europe/London", label: t("London", "Londres") },
      { tz: "Asia/Tokyo", label: "Tokyo" },
      { tz: "Europe/Paris", label: "Paris" },
      { tz: "Australia/Sydney", label: "Sydney" },
    ];
    const picked = [];
    for (const c of candidates) {
      if (c.tz === localZone) continue;
      picked.push(c);
      if (picked.length === 3) break;
    }
    return picked;
  }

  const worldClocks = pickWorldClocks();
  const weekdays = weekStartsMonday
    ? [
        ["L", "Lundi"], ["M", "Mardi"], ["M", "Mercredi"], ["J", "Jeudi"],
        ["V", "Vendredi"], ["S", "Samedi"], ["D", "Dimanche"],
      ]
    : [
        ["S", "Sunday"], ["M", "Monday"], ["T", "Tuesday"], ["W", "Wednesday"],
        ["T", "Thursday"], ["F", "Friday"], ["S", "Saturday"],
      ];

  const root = document.createElement("div");
  root.className = "tcl-demo";
  root.innerHTML = `
    <div class="tcl-hero">
      <div class="tcl-time-row">
        <time class="tcl-time"></time>
        <span class="tcl-tz"></span>
      </div>
      <div class="tcl-date"></div>
    </div>
    <div class="tcl-card tcl-cal">
      <div class="tcl-cal-head">
        <strong class="tcl-month" aria-live="polite"></strong>
        <button type="button" class="tcl-today-btn">${t("Today", "Aujourd’hui")}</button>
        <button type="button" class="tcl-nav tcl-prev" aria-label="${t("Previous month", "Mois précédent")}">
          <svg aria-hidden="true" viewBox="0 0 24 24"><path d="m15 6-6 6 6 6"/></svg>
        </button>
        <button type="button" class="tcl-nav tcl-next" aria-label="${t("Next month", "Mois suivant")}">
          <svg aria-hidden="true" viewBox="0 0 24 24"><path d="m9 6 6 6-6 6"/></svg>
        </button>
      </div>
      <div class="tcl-weekdays" aria-hidden="true">
        <span class="tcl-wk-head" title="${t("ISO week number", "Numéro de semaine ISO")}">${fr ? "S" : "W"}</span>
        ${weekdays.map(([short, full]) => `<span title="${full}">${short}</span>`).join("")}
      </div>
      <div class="tcl-grid" role="grid" aria-label="${t("Monthly calendar", "Calendrier mensuel")}"></div>
      <p class="tcl-selection" aria-live="polite" hidden></p>
    </div>
    <div class="tcl-card tcl-world">
      <div class="tcl-world-title">${t("World Clocks", "Horloges mondiales")}</div>
      <div class="tcl-world-list"></div>
    </div>
    <div class="tcl-footer">
      <div class="tcl-actions">
        <button type="button" class="tcl-action" data-cal-action="notif">Notifications</button>
        <button type="button" class="tcl-action" data-cal-action="settings">${t("Date & time", "Date et heure")}</button>
      </div>
      <p class="tcl-feedback" role="status" hidden></p>
    </div>`;
  host.replaceChildren(root);

  const timeEl = root.querySelector(".tcl-time");
  const tzEl = root.querySelector(".tcl-tz");
  const dateEl = root.querySelector(".tcl-date");
  const monthEl = root.querySelector(".tcl-month");
  const todayBtn = root.querySelector(".tcl-today-btn");
  const prevBtn = root.querySelector(".tcl-prev");
  const nextBtn = root.querySelector(".tcl-next");
  const calCard = root.querySelector(".tcl-cal");
  const gridEl = root.querySelector(".tcl-grid");
  const selectionEl = root.querySelector(".tcl-selection");
  const worldListEl = root.querySelector(".tcl-world-list");
  const feedbackEl = root.querySelector(".tcl-feedback");

  const monthFmt = new Intl.DateTimeFormat(locale, { month: "long", year: "numeric" });
  const fullDateFmt = new Intl.DateTimeFormat(locale, {
    weekday: "long",
    day: "numeric",
    month: "long",
    year: "numeric",
  });
  const dayAriaFmt = new Intl.DateTimeFormat(locale, {
    weekday: "long",
    day: "numeric",
    month: "long",
    year: "numeric",
  });

  function updateClock() {
    clearTimeout(tickTimer);
    const now = new Date();
    const showSeconds = !reduced.matches;
    const clockFmt = new Intl.DateTimeFormat(fr ? "fr-FR" : "en-GB", {
      hour: "2-digit",
      minute: "2-digit",
      second: showSeconds ? "2-digit" : undefined,
      hour12: false,
    });
    timeEl.textContent = clockFmt.format(now);
    timeEl.dateTime = now.toISOString();
    tzEl.textContent = localTzLabel(now);
    dateEl.textContent = capitalize(fullDateFmt.format(now));

    worldListEl.innerHTML = worldClocks.map(c => {
      const m = worldClockMetrics(now, c.tz);
      return `
        <div class="tcl-world-row">
          <div class="tcl-world-city">
            <strong>${c.label}</strong>
            <small>${m.delta}</small>
          </div>
          <span class="tcl-world-time">${m.time}</span>
        </div>`;
    }).join("");

    if (!document.hidden && host.isConnected) {
      const delay = showSeconds ? (1000 - now.getMilliseconds() + 20) : (60000 - now.getSeconds() * 1000);
      tickTimer = setTimeout(updateClock, delay);
    }
  }

  function renderMonth() {
    const today = new Date();
    const isCurrentMonth = viewYear === today.getFullYear() && viewMonth === today.getMonth();
    monthEl.textContent = capitalize(monthFmt.format(new Date(viewYear, viewMonth, 1)));
    todayBtn.dataset.current = String(isCurrentMonth && !selectedDate);

    const firstOfMonth = new Date(viewYear, viewMonth, 1);
    const firstDow = firstOfMonth.getDay(); // 0=Sun..6=Sat
    const lead = weekStartsMonday ? (firstDow + 6) % 7 : firstDow;
    const startDate = new Date(viewYear, viewMonth, 1 - lead);

    gridEl.replaceChildren();
    for (let row = 0; row < 6; row++) {
      const rowEl = document.createElement("div");
      rowEl.className = "tcl-week-row";
      rowEl.setAttribute("role", "row");

      // Compute ISO week number from the Thursday of this displayed row (or first day if Monday-first).
      const rowAnchor = new Date(startDate.getFullYear(), startDate.getMonth(), startDate.getDate() + row * 7 + (weekStartsMonday ? 3 : 4));
      const wk = isoWeekNumber(rowAnchor.getFullYear(), rowAnchor.getMonth(), rowAnchor.getDate());
      const wkEl = document.createElement("span");
      wkEl.className = "tcl-wk";
      wkEl.textContent = String(wk);
      wkEl.setAttribute("aria-label", `${t("Week", "Semaine")} ${wk}`);
      rowEl.append(wkEl);

      for (let col = 0; col < 7; col++) {
        const cellDate = new Date(startDate.getFullYear(), startDate.getMonth(), startDate.getDate() + row * 7 + col);
        const outside = cellDate.getMonth() !== viewMonth;
        const isToday = sameDay(cellDate, today);
        const isSelected = sameDay(cellDate, selectedDate);

        const btn = document.createElement("button");
        btn.type = "button";
        btn.className = "tcl-day" + (outside ? " is-outside" : "") + (isToday ? " is-today" : "") + (isSelected && !isToday ? " is-selected" : "");
        btn.textContent = String(cellDate.getDate());
        btn.setAttribute("aria-label", capitalize(dayAriaFmt.format(cellDate)));
        if (isToday) btn.setAttribute("aria-current", "date");
        if (isSelected) btn.setAttribute("aria-pressed", "true");
        btn.onclick = () => {
          selectedDate = cellDate;
          viewYear = cellDate.getFullYear();
          viewMonth = cellDate.getMonth();
          renderMonth();
        };
        rowEl.append(btn);
      }
      gridEl.append(rowEl);
    }

    if (selectedDate) {
      const wk = isoWeekNumber(selectedDate.getFullYear(), selectedDate.getMonth(), selectedDate.getDate());
      selectionEl.textContent = `${capitalize(fullDateFmt.format(selectedDate))} · ${t("Week", "Semaine")} ${wk}`;
      selectionEl.hidden = false;
    } else {
      selectionEl.hidden = true;
    }
  }

  function stepMonth(delta) {
    const next = new Date(viewYear, viewMonth + delta, 1);
    viewYear = next.getFullYear();
    viewMonth = next.getMonth();
    renderMonth();
  }

  function jumpToday() {
    const now = new Date();
    viewYear = now.getFullYear();
    viewMonth = now.getMonth();
    selectedDate = null;
    renderMonth();
  }

  prevBtn.onclick = () => stepMonth(-1);
  nextBtn.onclick = () => stepMonth(1);
  todayBtn.onclick = jumpToday;

  let wheelLock = 0;
  calCard.addEventListener("wheel", e => {
    if (Math.abs(e.deltaY) < 6 && Math.abs(e.deltaX) < 6) return;
    e.preventDefault();
    const now = performance.now();
    if (now - wheelLock < 180) return;
    wheelLock = now;
    const dir = (Math.abs(e.deltaY) >= Math.abs(e.deltaX) ? e.deltaY : e.deltaX) > 0 ? 1 : -1;
    stepMonth(dir);
  }, { passive: false });

  root.addEventListener("keydown", e => {
    if (e.altKey || e.ctrlKey || e.metaKey) return;
    if (e.key === "PageUp" || (e.key === "ArrowLeft" && !e.target.matches(".tcl-action"))) {
      e.preventDefault();
      stepMonth(-1);
    } else if (e.key === "PageDown" || (e.key === "ArrowRight" && !e.target.matches(".tcl-action"))) {
      e.preventDefault();
      stepMonth(1);
    } else if (e.key === "Home" || e.key === "t" || e.key === "T") {
      e.preventDefault();
      jumpToday();
    }
  });

  root.querySelectorAll("[data-cal-action]").forEach(btn => {
    btn.onclick = () => {
      feedbackText = btn.dataset.calAction === "notif"
        ? t("On Windows, opens Notification Center (Win + N).", "Dans Windows, ouvre le centre de notifications (Win + N).")
        : t("On Windows, opens Windows Date & time settings.", "Dans Windows, ouvre les paramètres Date et heure de Windows.");
      feedbackEl.textContent = feedbackText;
      feedbackEl.hidden = false;
    };
  });

  const onVisibility = () => updateClock();
  document.addEventListener("visibilitychange", onVisibility);

  updateClock();
  renderMonth();

  return () => {
    clearTimeout(tickTimer);
    document.removeEventListener("visibilitychange", onVisibility);
  };
};
