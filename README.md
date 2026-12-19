<picture>
  <source media="(prefers-reduced-motion: no-preference)" srcset="docs/screenshots/taskless.webp">
  <img src="docs/screenshots/taskless-still.webp" width="100%" alt="Taskless for Windows 11. The top bar shows the active app and hardware readings. A glass dock magnifies the app under the pointer.">
</picture>

<p align="center">
  <a href="https://raph559.github.io/Taskless/"><strong>Interactive tour</strong></a> &nbsp;·&nbsp;
  <a href="https://github.com/raph559/Taskless/releases"><strong>Releases</strong></a> &nbsp;·&nbsp;
  <a href="docs/GUIDE.md">Guide</a> &nbsp;·&nbsp;
  <a href="docs/README.fr.md">Français</a>
</p>

**Taskless** replaces the Windows 11 taskbar with a glass top bar and a floating dock on the screens you choose. The dock slides away when a window overlaps it. Point to the small line at the bottom of the screen to bring it back.

## Install and first run

Download **[Taskless Setup for Windows 11 x64](https://github.com/raph559/Taskless/releases/download/v0.2.0/Taskless-Setup-0.2.0-x64.exe)** and run `Taskless-Setup-0.2.0-x64.exe`. The installer is unsigned and installs for your account without administrator rights. Open Taskless from the installer or the Start menu.

On **Your desktop**, choose whether to hide the Windows taskbar and which screens show Taskless. Hiding the Windows taskbar affects every screen, even if you only show Taskless on the main one.

Select **Review settings** to go straight to the summary. Choose **Customize** to try the dock, top bar, Start, Search, Alt+Tab, Control Center, sound and animations. On the **Search** tab, choose whether **Alt+Space** opens Taskless Search or the Windows window menu. At the summary, you can enable launch at sign-in before selecting **Start Taskless**.

Canceling leaves the desktop unchanged. Updates keep your settings. To change them later, right-click **Start** on the bar or dock and choose **Settings…**.

<details>
<summary>Try the Control Center without changing your taskbar</summary>

After installation, run this in PowerShell. The preview closes after ten seconds and leaves your startup settings alone.

```powershell
& "$env:LOCALAPPDATA\Programs\Taskless\taskless.exe" --control-preview 10
```

</details>

[Restore the taskbar](#quit-and-restore-the-windows-taskbar) · [Windows integration](docs/GUIDE.md#what-taskless-changes-in-windows)

## Dock, top bar and shortcuts

- **Dock** — Drag open and pinned apps past each other. Right-click an open app and select **Keep in Dock** to keep it after closing.
- **Top bar** — Check CPU, GPU, memory and network activity. Click a reading to open Task Manager.
- **Start** — Press <kbd>Win</kbd> and type to find an app. After two characters, indexed files and folders appear too.
- **[Taskless Search](docs/GUIDE.md#taskless-search)** — Press <kbd>Alt</kbd> + <kbd>Space</kbd> to search apps and indexed files on the display under the pointer. Type `>` for commands or enter a calculation such as `200 - 10%`. You can turn the shortcut off under **Start and Alt+Tab**.
- **Window switcher** — Choose [Cards, Icons or Stage](docs/GUIDE.md#start-and-alttab) for <kbd>Alt</kbd> + <kbd>Tab</kbd>, or keep the Windows switcher.

### Multiple displays

Choose displays independently under **Dock → Screens** and **Top bar → Screens**. To move a running app, right-click its dock icon and choose **Move to display 2**. To open future windows there, right-click again and choose **Always open on display 2**.

When you reconnect a display, Taskless tries to put open windows back where they were. To bring windows together, right-click **Start** and choose **Gather windows on main display**. The menu shows **Ctrl+Alt+Shift+Home** when the shortcut is available. [More about multiple displays](docs/GUIDE.md#multiple-displays)

### Control Center

Click the speaker to open the mixer. Click the current output to switch audio devices. Drag a slider to set an app’s volume or click its icon to mute it. The bright part of each slider shows the live audio level.

Click **Wi-Fi** or **Bluetooth** to see saved networks and paired devices above nearby options.

![Control Center and the expanded mixer with sample data. The left view shows connections, brightness and playback. The right view shows outputs, per-app levels and a muted browser.](docs/screenshots/mixer.webp)

*Preview with sample data. Monitor brightness controls require DDC/CI support.*

## Quit and restore the Windows taskbar

Right-click **Start** and choose **Quit Taskless**. This restores the taskbar and its previous auto-hide setting. If you enabled **Start Taskless with Windows**, turn it off in **General** before quitting to keep Taskless from returning at sign-in.

If the taskbar stays hidden, run this in PowerShell.

```powershell
& "$env:LOCALAPPDATA\Programs\Taskless\taskless.exe" --restore-taskbar
```

If there's no saved taskbar state, recovery enables auto-hide. Move the pointer to the bottom edge and check **Taskbar behaviors** in Windows settings. [Uninstall Taskless](docs/GUIDE.md#uninstall)

## Build from source

Taskless is written in Rust and uses Win32, Direct2D, DirectWrite and Windows.UI.Composition. Use stable Rust on Windows 11 x64 with the `stable-x86_64-pc-windows-gnu` toolchain.

```powershell
cargo build --release --locked
cargo test --workspace --locked
```

The executable is `target\release\taskless.exe`. See [Contributing](CONTRIBUTING.md) for the source layout and test instructions.

[Report a bug](CONTRIBUTING.md#report-a-bug) · [Changelog](CHANGELOG.md) · [Design notes](docs/DESIGN.md) · [GPL-3.0-or-later](LICENSE) · [Third-party notices](THIRD-PARTY-NOTICES.md)
