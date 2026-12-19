Taskless is a native taskbar replacement for **Windows 11 x64**, written in Rust.
Version 0.1.0 is the first public release of this personal project.

## Highlights

- Glass top bars with live hardware readings and a system tray on the main screen.
- A floating dock with draggable pins, grouped window previews and optional animations.
- A Start panel that searches apps and indexed files, plus three Alt+Tab layouts.
- A Control Center with per-app volume, live meters, Now Playing and brightness
  controls for DDC/CI monitors.
- A per-user installer and a three-step setup in English and French.

## Download and run

1. Download **Taskless-Setup-0.1.0-x64.exe** under **Assets** and run it.
   The installer is unsigned and installs for your account without administrator rights.
2. Open Taskless at the end of installation or from the Start menu. Choose
   whether to keep the Windows taskbar, where to put the dock and top bar,
   and how Start and Alt+Tab should work.
3. Review your choices and click **Start Taskless**. Launch at sign-in is
   optional and off initially. Existing profiles keep their settings and skip setup.

## Go back to the Windows taskbar

In **General**, turn off **Start Taskless with Windows**. If you enabled
**Manage apps run as administrator**, turn it off to remove the helper and its
scheduled task. Then right-click Start and choose **Quit Taskless**.

If the taskbar stays hidden, run this in PowerShell and check the Windows
auto-hide setting afterward.

```powershell
& "$env:LOCALAPPDATA\Programs\Taskless\taskless.exe" --restore-taskbar
```

To uninstall, open **Windows Settings → Apps → Installed apps → Taskless**.
Your preferences and pins are kept for a future installation.

[Report an issue or leave feedback](https://github.com/raph559/Taskless/issues).
Include your Windows build, steps to reproduce and the relevant lines from
`%LOCALAPPDATA%\Taskless\taskless.log`. Remove personal details before posting.
