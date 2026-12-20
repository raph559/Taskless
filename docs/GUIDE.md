# Taskless user guide

[Install Taskless](../README.md#install-and-first-run) ·
[Multiple displays](#multiple-displays) ·
[Taskless Search](#taskless-search) ·
[Windows integration](#what-taskless-changes-in-windows) ·
[Configuration](#configuration-and-logs) ·
[Commands](#command-line) ·
[Restore the taskbar](#quit-and-restore-the-windows-taskbar) ·
[Uninstall](#uninstall)

Right-click the Start button on the top bar or dock and choose **Settings…**. Under **General → Language**, choose English, French or the Windows language. You can also reset individual settings.
To find a setting, type anywhere in the window or press **Ctrl+F**. Results come from every section, by name, by choice or by what a setting does. Press **Esc** to clear the search.

If both Start buttons are hidden, run `& "$env:LOCALAPPDATA\Programs\Taskless\taskless.exe" --settings`
in PowerShell. This starts Taskless if it isn't already running.

## Dock and windows

The dock initially uses your Windows taskbar pins. Drag open and pinned apps past each other in either direction. Taskless remembers the order across screens and restarts. An unpinned app leaves the row when it closes. Recent apps and the Recycle Bin stay separate.

To keep an app after it closes, right-click it and select **Keep in Dock**. Pull a pin up and away to remove it. You can also pull a recent app up to forget it. Hover over a group to preview its windows and close them individually.

Dots mark running apps. The active app has a wider mark. The dock can also show recently closed apps, progress indicators, attention badges and the Recycle Bin.

- Under **Dock → Visibility**, choose **Moves away**, **Hidden** or **Always shown**. Point to the small line at the bottom of the screen to bring back a hidden dock.
- Set **Dock → Magnification** to **1×** to turn off zoom.
- Under **Animations**, choose **Genie** or **Scale** for supported windows as they launch, minimize and return. The foreground window can also fade on close. Turn off **Windows fly into the dock** to disable this effect, or set **General speed** to **Off** to stop all animations. The sliders below give windows, the dock, its icons, the Start menu, panels and Alt+Tab a speed of their own. **Auto** follows the general speed. Windows does not let apps change the speed of its own minimize animation.

## Multiple displays

Use **Dock → Screens** and **Top bar → Screens** to choose displays independently. **All** includes newly connected displays. **Main** follows whichever display you set as primary in Windows.

To pick specific displays, click a numbered display, then click others to add or remove them. If all selected displays disconnect, Taskless temporarily uses the main display. Each section has its own on/off switch.

To keep an app such as Discord on display 2, open the app and follow these steps.

1. Right-click its dock icon and choose **Move to display 2**. If the app has several windows, activate the one you want first and choose **Move last active window to display 2**.
2. Once the window is on display 2, right-click the icon again and choose **Always open on display 2**. New windows of that app will use this display when available. Choose **Forget preferred display** to remove the preference.

If a display disconnects while Taskless is running, Taskless remembers where its open windows were. When you reconnect it, Taskless tries to put them back. Moving a window yourself cancels its return.

With two or more displays connected, right-click **Start** on the dock or top bar and choose **Gather windows on main display**. You can also press **Ctrl+Alt+Shift+Home** when the shortcut appears in the menu. Your preferred displays stay the same.

Minimized windows move when you restore them.

## Top bar and tray

The bar shows the active app and clock. By default it picks up the color of the window beneath it. On the desktop, the text and icons sit directly on the wallpaper. Drag an empty part of the bar to move the window touching it there. On the active window’s display, you can also drag its app name, even after moving the window away from the top edge.

![Top bar with CPU, GPU, memory and network readings, tray arrow, status icons and clock](screenshots/top-bar.png)

Choose readings under **Top bar → Stats**. Click any reading to open Task Manager. GPU temperature and power require NVIDIA's NVML.

Tray icons appear on the main display’s top bar. If you only show the bar on other displays, the first of those bars hosts the tray. Click the arrow to see hidden icons in a grid. Under **Top bar → App icons**, choose **Like Windows**, **All** or **None**.

During setup, open **Customize → Top bar** to compare those options with your own notification icons. Click the arrow in the preview to see the hidden icons. Press Escape to close the grid.

## Taskless Search

Press **Alt+Space** or right-click **Start** in the dock or top bar and choose **Taskless Search**. The panel stays centered on the display under your pointer as the results change. Press **Esc** or **Alt+Space** to go back to your app.

| What you want | What to type or press |
|---|---|
| Launch an app | Type a name or initials such as `vsc` for Visual Studio Code. Use the arrow keys or **Tab** and **Shift+Tab** to select a result, then press **Enter**. |
| Find a file or folder | Type at least two characters. Results come from the Windows Search index in your user profile. **Enter** opens the item and **Ctrl+Enter** selects it in File Explorer. |
| Calculate | Type `200 - 10%` to get `180`. **Enter** copies the answer. Both decimal points and commas work. Use `=` before a date-like expression to force arithmetic. |
| Open a system control | Type `>` for the list, or narrow it down with `> wifi`, `> sound` or `> taskless`. The built-in commands accept English and French names. |

**Alt+Space** takes the place of the Windows window menu shortcut by default, including on upgrade. On first run, open **Customize → Search** to try sample results and choose which menu to use. To restore the Windows shortcut later, turn off **Taskless Search** under **Start and Alt+Tab**. The right-click command remains available even if another program has already registered the shortcut.

## Start and Alt+Tab

Click Start or press the Windows key on its own. Start has separate pins, recent apps and an alphabetical app list. Type to filter apps. The search works like any text field, with selection, copy and paste. Press **Down** or **Tab** to move to the apps. After two characters, Taskless also searches file and folder names in your user profile through the Windows Search index.

Preview the switchers under **Start and Alt+Tab** or in the **Alt + Tab** tab during setup. The previews use illustrated windows so your documents stay private. The top row shows **Cards** (the default) and **Icons**. Below, **Stage** centers the selected window in a carousel and **Windows** restores the system switcher.

During setup, point at a window to stop the automatic tour. Click a window, scroll over the preview or press the left and right arrow keys to switch. In **Icons**, click File Explorer again to cycle through its two folders. The preview keeps your real windows in place.

![Settings previews of Cards, Icons, Stage and Windows in reading order](screenshots/alt-tab-styles.png)

## Control Center

Click the speaker to open the mixer. Choose an output, drag a slider to set an app's volume, or click the app's icon to mute it. The bright fill shows live audio levels.

During setup, click the Control Center icon in the preview bar or open **Customize → Control Center** to compare glass tiles, a single panel and Windows Quick Settings. In the Taskless views, click a round icon to toggle Wi-Fi or Bluetooth, click its label to explore sample connections, or drag either display’s brightness slider.

Click **Sound** in the preview or open **Customize → Sound** to try the mixer. Change the output, mute a sample app, drag its volume slider or try the player. The two tabs share the demo track and master volume. Select either **Volume indicator** option to try it. The indicator disappears after 1.5 seconds of inactivity. These demos leave your connections, displays and audio unchanged.

Click the Control Center button to manage playback, Wi-Fi and Bluetooth, or adjust brightness on compatible DDC/CI monitors.

Click **Wi-Fi** or **Bluetooth** beside its round button to expand the list. Connected items appear first with a check mark. Taskless groups saved networks and paired devices separately from nearby choices. The settings shortcut sits below the divider.

Click a saved network to join it. Right-click it to forget its Windows profile. For a new network, Windows handles the password. Opening the Bluetooth list starts a search for up to ten seconds. Close and reopen the list to search again. For a new device, choose it in the Windows pairing dialog and confirm there.

<details>
<summary>Preview the Control Center and expanded mixer</summary>

Choose **Control Center → Look** to switch between separate glass tiles and a single panel. The example below shows the controls and the expanded mixer with sample data.

![Control Center with brightness and playback controls next to the expanded mixer with audio outputs and per-app sliders](screenshots/mixer.webp)

</details>

## What Taskless changes in Windows

**Taskbar and tray.** If you choose **Hide**, Taskless hides Explorer's taskbars on every screen and temporarily disables
auto-hide so windows can use the bottom edge. The top bar reserves space to keep
title bars reachable. A separate `taskless.exe --tray-host` process forwards tray
messages to Explorer. Select **Top bar → App icons → None** to stop that process.
Quitting restores the taskbars and releases the reserved space.

**Start at sign-in.** This is off in first-run setup. Enabling it in a release build adds a `Taskless` value to
`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.
Turn off **General → Start Taskless with Windows** to remove it.

**Input hooks.** Taskless installs a low-level keyboard hook for the Windows key
alone, Alt+Tab and the volume keys. Windows shortcuts such as Win+E still work.
Taskless registers Alt+Space separately as a global shortcut for Search.
It also watches Alt+F4 and left mouse button events to time window animations
and dismiss panels. Quit Taskless to remove the keyboard and mouse hooks.
You can give individual controls back to Windows while Taskless runs.

| Windows control | Taskless setting |
| --- | --- |
| Start button and Windows key | Under **Start and Alt+Tab**, turn off **Taskless's Start menu**. |
| Alt+Space | Under **Start and Alt+Tab**, turn off **Taskless Search**. |
| Alt+Tab | Under **Start and Alt+Tab**, select **Windows**. |
| Volume keys and flyout | Under **Control Center**, turn off **Taskless's volume indicator**. |
| Quick Settings from the top bar | Under **Control Center**, turn off **Taskless's Control Center**. |

**Window and screen capture.** Taskless captures still images of windows for
previews and animations. Under **Appearance → Dock glass**, the optional
**Refraction** effect uses live monitor capture to bend the image behind the dock
and Taskless Search. It requires Windows 11 26H1 or later. Each surface pauses
its own capture when the dock hides or Search closes.
Select **Frosted**, the default, to turn off refraction.

**Administrator windows.** **General → Manage apps run as administrator** is off
by default. It lets Taskless move, minimize, restore and close elevated windows.
When you enable it, Windows asks for confirmation. Taskless installs an elevated
helper at `%ProgramFiles%\Taskless\taskless-admin-helper.exe` and creates the
scheduled task `Taskless\Admin helper` to start it on demand. Turn the option off
to remove both. Quitting alone leaves them installed.

## Configuration and logs

| File | Contents |
| --- | --- |
| `%APPDATA%\Taskless\config.toml` | Settings and pins. Choose **Open the file** in Settings to edit fonts, colors and date formats. |
| `%LOCALAPPDATA%\Taskless\state.toml` | Dock order, recent apps, preferred displays for apps, taskbar recovery state and HDR color measurements. |
| `%LOCALAPPDATA%\Taskless\taskless.log` | Current run. The previous run is `taskless.old.log` in the same folder. |

Setup opens in your Windows display language if it's French or English, and in English otherwise. Select **FR** or **EN** at any point to change it.

Taskless creates the configuration file when you choose **Start Taskless** on the last page of setup. Canceling leaves the file absent and setup opens again next time. Updates and reinstalls reuse an existing file. Most saved changes apply immediately. Changing the text and icon renderer takes
effect at the next start. If the file fails to parse, Taskless logs the error and
keeps the previous settings while running. At startup it falls back to defaults.

### Command line

Open PowerShell in the installation folder with
`Set-Location "$env:LOCALAPPDATA\Programs\Taskless"`, then run
`.\taskless.exe` with one of these options.

| Option | Action |
| --- | --- |
| `--settings` | Open Settings in the running instance. If Taskless is stopped, this starts it. |
| `--welcome-preview` | Try first-run setup again. The release build leaves your settings and desktop unchanged. Close the preview on the review page or press Escape. |
| `--quit`, `--restart` | Quit or restart Taskless. |
| `--restore-taskbar` | Quit and recover a hidden Windows taskbar. |
| `--diagnose` | Append details about pins, windows and app matching to the log. |
| `--sound-report`, `--brightness-report`, `--bluetooth-report` | Print audio, monitor or Bluetooth device information. |
| `--find-files "query"`, `--context-report "path"` | Print indexed file search results or an item's shell menu. |
| `--glass-preview`, `--bar-preview`, `--control-preview`, `--switch-preview`, `--osd-preview`, `--menu-preview` | Show a preview. An optional number of seconds follows the flag. The default is five. |

The options that print text need a pipe in PowerShell, for example
`.\taskless.exe --sound-report | Out-Host`. They change nothing and can run
beside a running Taskless.

## Quit and restore the Windows taskbar

Right-click either Taskless Start button and choose **Quit Taskless**, or run
`.\taskless.exe --quit` in PowerShell from the installation folder. A normal exit
brings back the Windows taskbar and restores the previous auto-hide setting.

If the taskbar stays hidden, run this from the same folder.

```powershell
.\taskless.exe --restore-taskbar
```

This also asks any running instance to quit. If Taskless has no record of hiding
the taskbar, the recovery command enables auto-hide. Move the pointer to the bottom
edge and check **Taskbar behaviors** in Windows taskbar settings. Recovery leaves
your Taskless preferences and sign-in entry in place.

## Uninstall

1. If you enabled **Manage apps run as administrator**, turn it off in
   **Settings… → General** to remove the optional helper and scheduled task.
2. Quit Taskless and check that the Windows taskbar is back. Use
   [the recovery command](#quit-and-restore-the-windows-taskbar) if needed.
3. In Windows, open **Settings → Apps → Installed apps → Taskless → Uninstall**.
   This removes the installed files, Start menu shortcut and the sign-in entry
   for that copy. Preferences, pins, history and logs are kept. To erase them,
   delete `%APPDATA%\Taskless` and `%LOCALAPPDATA%\Taskless`.
