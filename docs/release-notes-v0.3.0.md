Taskless 0.3.0 adds hardware and calendar panels to the top bar, checks for updates, and fixes full-screen games on Windows 11 x64. [Try the interactive desktop in your browser](https://raph559.github.io/Taskless/).

## Top bar panels

![The CPU, GPU, memory and network panels with sample data](https://raph559.github.io/Taskless/hardware-panels.png)

- **Hardware** — Click CPU, GPU, VRAM, RAM or the network rate for a glass panel: a 60-second graph you can scrub, per-core load, GPU temperature, power and clocks, link speed and totals, and the busiest processes. Processes are read only while a panel is open.
- **Clock and calendar** — Click the clock for the date, your time zone in your language, optional world clocks (`topbar.world_clocks`) and shortcuts to notifications and date settings. Months slide in from their side; click the month's name to pick a month, then a year.

![The calendar panel with world clocks, and its month picker](https://raph559.github.io/Taskless/calendar.png)

## Updates

- **Update checks** — Taskless checks GitHub at most every six hours and shows a new version under **Settings → General**, with a download button. Turn it off with `general.check_updates`.

## Full-screen games

- **Exclusive full screen** — A game switching display mode no longer minimizes itself a second after you bring it back.
- **Borderless full screen** — A borderless game already running when Taskless starts, or after a display change, hides the bar and dock on its screen.
- **Recent apps** — Pulling a recent app off the dock over a full-screen app no longer leaves it stuck.

## Look

- The adaptive top bar no longer streaks over illustrated title bars and wide active tabs.
- The Control Center's Wi-Fi and Bluetooth buttons no longer flash blue as it opens.

## Install or upgrade

1. Quit Taskless from the Start button's right-click menu if it is running.
2. Run **Taskless-Setup-0.3.0-x64.exe** from Assets. The installer is unsigned and installs for the current Windows user.
3. Launch Taskless. Existing profiles keep their settings and skip setup.

To restore the Windows taskbar, right-click **Start** and choose **Quit Taskless**. See [recovery and removal](https://github.com/raph559/Taskless/blob/v0.3.0/docs/GUIDE.md#quit-and-restore-the-windows-taskbar) if needed.
