<picture>
  <source media="(prefers-reduced-motion: no-preference)" srcset="https://raph559.github.io/Taskless/taskless.webp">
  <img src="https://raph559.github.io/Taskless/taskless-still.webp" alt="Taskless on Windows 11 with the floating dock and live top bar" width="100%">
</picture>

Taskless 0.2.0 brings **Alt+Space search** and per-display controls to the floating dock and top bar on Windows 11 x64. [Try the interactive desktop in your browser](https://raph559.github.io/Taskless/).

## Search from any display

Press **Alt+Space** on the display under your pointer. Type an app name, find indexed files and folders, enter `200 - 10%` or use `> sound` to open an audio setting. Press **Esc** to return to your window.

**Shortcut change on upgrade** — Taskless uses Alt+Space by default, including for existing profiles. To keep the Windows window menu, turn off **Taskless Search** under **Start and Alt+Tab**. You can still right-click Start to search.

## Set up your desktop

- Try Search, the dock, the top bar, Start, Alt+Tab, Control Center, sound and animations during first run. Choose English or French and review your changes before applying them.
- Move open apps past pinned ones without changing their pin status. Taskless remembers the order.
- Pick screens for the dock and top bar independently. Right-click a running app to choose its display or remember a preferred one. Taskless can return windows to a reconnected display.

Choose **Cards**, **Icons** or **Stage** for Alt+Tab, or keep the Windows switcher.

![Alt+Tab previews in reading order, showing Cards, Icons, Stage and Windows](https://raph559.github.io/Taskless/alt-tab-styles.png)

## Control Center and sound

Find paired Bluetooth devices and saved Wi-Fi networks in their own sections. Taskless retries brightness discovery when a monitor is slow to respond. Click the speaker to change your output or adjust the volume of each app.

![Control Center and the expanded audio mixer with sample devices, apps and music](https://raph559.github.io/Taskless/mixer.webp)

## Install or upgrade

1. Quit Taskless from the Start button’s right-click menu if it is running.
2. Run **Taskless-Setup-0.2.0-x64.exe** from Assets. The installer is unsigned and installs for the current Windows user.
3. Launch Taskless. Existing profiles keep their settings and skip setup. New profiles can choose whether to hide the Windows taskbar and start at sign-in.

To restore the Windows taskbar, right-click **Start** and choose **Quit Taskless**. See [recovery and removal](https://github.com/raph559/Taskless/blob/v0.2.0/docs/GUIDE.md#quit-and-restore-the-windows-taskbar) if needed.
