# Taskless user guide

[Install Taskless](../README.md#install-and-first-run) ·
[Top bar, hardware and calendar](#top-bar-and-tray) ·
[Multiple displays](#multiple-displays) ·
[Taskless Search](#taskless-search) ·
[Windows integration](#what-taskless-changes-in-windows) ·
[Configuration](#configuration-and-logs) ·
[Commands](#command-line) ·
[Restore the taskbar](#quit-and-restore-the-windows-taskbar) ·
[Uninstall](#uninstall) ·
[Français](#guide-utilisateur-français)

Right-click the Start button on the top bar or dock and choose **Settings…**. Under **General → Language**, choose English, French or the Windows language. You can also reset individual settings.

To find a setting, type anywhere in the window or press **Ctrl+F**. Results come from every section, by name, by choice or by what a setting does. Switching sections animates the page content and title smoothly, and options that do not apply stay hidden. Press **Esc** to clear the search.

If both Start buttons are hidden, run `& "$env:LOCALAPPDATA\Programs\Taskless\taskless.exe" --settings`
in PowerShell. This starts Taskless if it isn't already running.

### Updates

Taskless includes a quiet **GitHub Releases** update checker under **Settings → General**. When enabled, it checks `raph559/Taskless` once at startup (at most once every six hours, with no polling loops or persistent background threads). When a newer stable release is available, Settings shows a quiet notice with direct links to the release notes and the official GitHub installer download. You can also run a manual check at any time. Taskless never downloads or runs an installer without your action.

## Dock and windows

The dock initially uses your Windows taskbar pins. Drag open and pinned apps past each other in either direction. Taskless remembers the order across screens and restarts. An unpinned app leaves the row when it closes. Recent apps and the Recycle Bin stay separate.

Apps pinned from an updater or launcher shortcut (such as Squirrel apps) match their running windows automatically instead of showing a duplicate icon, and pinned entries follow app updates.

To keep an app after it closes, right-click it and select **Keep in Dock**. Pull a pin up and away to remove it. You can also pull a recent app up to forget it. Hover over a group to preview its windows and close them individually.

Dots mark running apps. The active app has a wider mark. The dock can also show recently closed apps, progress indicators, attention badges and the Recycle Bin.

- Under **Dock → Visibility**, choose **Moves away**, **Hidden** or **Always shown**. Point to the small line at the bottom of the screen to bring back a hidden dock.
- Set **Dock → Magnification** to **1×** to turn off zoom.
- Under **Animations**, choose **Genie** or **Scale** for supported windows as they launch, minimize and return. The foreground window can also fade on close. Turn off **Windows fly into the dock** to disable this effect, or set **General speed** to **Off** to stop all animations. Six independent sliders below give windows, the dock, its icons, the Start menu, panels and Alt+Tab a speed of their own. **Auto** follows the general speed. Windows does not let apps change the speed of its own minimize animation.
- Over full-screen and borderless full-screen windows, Taskless hides the top bar and dock automatically on that screen while keeping other displays active. Pressing **Win** over a full-screen app raises Start and that screen's dock together so you can click dock icons directly.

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

The bar shows the active app, optional hardware stats, tray icons, system controls and clock. By default it picks up the color of the window beneath it. On the desktop, the text and icons sit directly on the wallpaper. Drag an empty part of the bar to move the window touching it there. On the active window’s display, you can also drag its app name, even after moving the window away from the top edge.

![Top bar with CPU, GPU, memory and network readings, tray arrow, status icons and clock](screenshots/top-bar.png)

### Hardware detail panels

Choose which readings appear under **Top bar → Stats**. Clicking **CPU**, **GPU**, **VRAM**, **RAM** or **Network** in the top bar opens a native frosted-glass detail panel anchored directly beneath the clicked pill.

- **Segmented tabs and keyboard control**: Switch between **CPU**, **GPU**, **RAM** and **Network** (**Réseau** in French) by clicking tabs or pressing **Left** / **Right**, move focus with **Tab**, activate with **Enter** or **Space**, and dismiss with **Esc** or an outside click.
- **Interactive scrub charts**: Each tab plots the last 60 samples (scaled by `topbar.stats_interval_ms`). Move the pointer across any graph to inspect historical points and timestamps.
- **CPU**: Shows processor name, live usage, effective frequency, logical-core micro-bars and the top five CPU processes.
- **GPU and VRAM**: Supports multiple GPUs with clickable adapter pills, VRAM usage bar, top GPU processes and live temperature, power, fan and clock rows when available (NVIDIA NVML).
- **RAM**: Displays a segmented Used and Cached bar, available, committed and cached memory rows, and the top five memory processes.
- **Network**: Plots download and upload traffic together on an auto-scaled dual chart, alongside the active interface, link speed and since-boot RX/TX totals.
- **On-demand sampling and Task Manager**: Per-process sampling starts only when you open the panel and stops immediately when it closes, keeping idle cost flat. Use **Open Task Manager** at the bottom of any tab to jump to Windows Task Manager.

### Clock and calendar

Click the **clock** on the right side of the top bar to open a frosted-glass **Clock and calendar** panel.

- **Live clock and date**: Displays the local time (honoring `topbar.time_format`), localized full date and timezone label.
- **Monthly calendar**: Navigate months with the previous/next buttons, mouse wheel or keyboard (**Left** / **Right** / **PageUp** / **PageDown**). Press **Home**, **T** or click **Today** (**Aujourd’hui**) to jump back to the current month. Click the month's name to pick a month of its year, and the year to pick one of its decade. **Escape** goes back to the days. The month's days slide in from the side they come from. Subtle ISO week numbers run along the left margin, and the week starts on **Monday in French** and **Sunday in English**.
- **World Clocks**: Add cities or Windows timezone names under `[topbar] world_clocks` in `config.toml` (for example `["New York", "London", "Tokyo"]`) to show DST-aware local times with relative day and hour offsets.
- **Quick actions**: Footer buttons open Windows **Notifications** (**Win+N**) and **Date & time** settings.

### Tray icons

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

Click Start or press the Windows key on its own. Start has separate pins, recent apps and an alphabetical app list. Type to filter apps. The search field supports full caret movement, selection, **Ctrl+A**, copy, paste and mouse editing, matching Taskless Search. Press **Down** or **Tab** to move to the apps. After two characters, Taskless also searches file and folder names in your user profile through the Windows Search index.

Preview the switchers under **Start and Alt+Tab** or in the **Alt + Tab** tab during setup. The previews use illustrated windows so your documents stay private. The top row shows **Cards** (the default) and **Icons**. Below, **Stage** centers the selected window in a carousel and **Windows** restores the system switcher.

- **Stage pointer edge auto-turn**: In Stage mode, moving the pointer past the center window's left or right edge automatically steps the carousel toward that side. Moving back to the center, leaving the switcher or using keys, wheel or clicks pauses auto-turn immediately.
- **Full-screen game focus**: While Alt+Tab is open, Taskless takes foreground focus so full-screen games and raw-input apps stop reacting to mouse and keyboard input behind the overlay. Canceling with **Esc** or clicking outside restores focus to the previous window.
- **HDR window captures**: On HDR displays, Alt+Tab stills, dock previews, closing ghosts and genie flights capture in FP16 scaled to your display's SDR white level instead of clipping bright windows.

During setup, point at a window to stop the automatic tour. Click a window, scroll over the preview or press the left and right arrow keys to switch. In **Icons**, click File Explorer again to cycle through its two folders. The preview keeps your real windows in place.

![Settings previews of Cards, Icons, Stage and Windows in reading order](screenshots/alt-tab-styles.png)

## Control Center

Click the speaker to open the mixer. Choose an output, drag a slider to set an app's volume, or click the app's icon to mute it. The main output slider tracks pointer motion directly, and the bright fill shows live audio levels. When no media session is active, the playback card hides cleanly.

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

**Taskbar and tray.** If you choose **Hide**, Taskless hides Explorer's taskbars on every screen (including when Explorer places its taskbar in a higher shell z-order band after sign-in) and temporarily disables auto-hide so windows can use the bottom edge. The top bar reserves space to keep title bars reachable. A separate `taskless.exe --tray-host` process forwards tray messages to Explorer and automatically reclaims icon routing if Explorer drops back from a shell flyout band. Select **Top bar → App icons → None** to stop that process. Quitting restores the taskbars and releases the reserved space.

**Desktop icons.** Explorer keeps separate icon arrangements per screen grid, so reserving work areas or changing resolution can scatter desktop icons. Taskless records each icon's grid cell before reserving work areas and puts displaced icons back in place after startup, quit or resolution changes. Auto-arranged desktops are left untouched.

**Borderless full-screen apps.** Taskless inspects topmost windows on startup, rebuild and focus changes to detect borderless full-screen apps automatically, hiding the top bar and dock on that display while leaving other displays active.

**Start at sign-in.** This is off in first-run setup. Enabling it in a release build adds a `Taskless` value to `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`. Turn off **General → Start Taskless with Windows** to remove it.

**Update checks.** Automatic update checking sends a single HTTPS GET request to the public GitHub Releases API (`api.github.com/repos/raph559/Taskless/releases/latest`), or, when that API's hourly limit is reached, to the `releases/latest` page and the installer it names, at most once every six hours. No user data or telemetry is sent, and no files are downloaded automatically.

**Input hooks.** Taskless installs a low-level keyboard hook for the Windows key alone, Alt+Tab and the volume keys. Windows shortcuts such as Win+E still work. Taskless registers Alt+Space separately as a global shortcut for Search. It also watches Alt+F4 and left mouse button events to time window animations and dismiss panels. Quit Taskless to remove the keyboard and mouse hooks. You can give individual controls back to Windows while Taskless runs.

| Windows control | Taskless setting |
| --- | --- |
| Start button and Windows key | Under **Start and Alt+Tab**, turn off **Taskless's Start menu**. |
| Alt+Space | Under **Start and Alt+Tab**, turn off **Taskless Search**. |
| Alt+Tab | Under **Start and Alt+Tab**, select **Windows**. |
| Volume keys and flyout | Under **Control Center**, turn off **Taskless's volume indicator**. |
| Quick Settings from the top bar | Under **Control Center**, turn off **Taskless's Control Center**. |

**Window and screen capture.** Taskless captures still images of windows for previews and animations (in FP16 scaled to SDR white when HDR is enabled). Under **Appearance → Dock glass**, the optional **Refraction** effect uses live monitor capture to bend the image behind the dock and Taskless Search. It requires Windows 11 26H1 or later. Each surface pauses its own capture when the dock hides or Search closes. Select **Frosted**, the default, to turn off refraction.

**Administrator windows.** **General → Manage apps run as administrator** is off by default. It lets Taskless move, minimize, restore and close elevated windows. When you enable it, Windows asks for confirmation. Taskless installs an elevated helper at `%ProgramFiles%\Taskless\taskless-admin-helper.exe` and creates the scheduled task `Taskless\Admin helper` to start it on demand. Turn the option off to remove both. Quitting alone leaves them installed.

## Configuration and logs

| File | Contents |
| --- | --- |
| `%APPDATA%\Taskless\config.toml` | Settings and pins. Choose **Open the file** in Settings to edit fonts, colors, date formats and `world_clocks`. |
| `%LOCALAPPDATA%\Taskless\state.toml` | Dock order, recent apps, preferred displays for apps, taskbar recovery state, HDR color measurements and update check timestamps. |
| `%LOCALAPPDATA%\Taskless\taskless.log` | Current run. The previous run is `taskless.old.log` in the same folder. |

Setup opens in your Windows display language if it's French or English, and in English otherwise. Select **FR** or **EN** at any point to change it.

Taskless creates the configuration file when you choose **Start Taskless** on the last page of setup. Canceling leaves the file absent and setup opens again next time. Updates and reinstalls reuse an existing file. Most saved changes apply immediately. Changing the text and icon renderer takes effect at the next start. If the file fails to parse, Taskless logs the error and keeps the previous settings while running. At startup it falls back to defaults.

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

---

## Guide utilisateur (Français)

[Retour au début (English)](#taskless-user-guide) · [README en français](README.fr.md)

Faites un clic droit sur le bouton **Démarrer** de la barre du haut ou du dock puis choisissez **Réglages…**. Dans **Général → Langue**, choisissez le français, l’anglais ou la langue de Windows.

### Réglages recherchables, vitesses et mises à jour

- **Recherche instantanée** : tapez n’importe où dans les réglages (ou appuyez sur **Ctrl+F**) pour filtrer toutes les sections par nom, option ou description. Le changement de section anime le contenu et le titre en glissant. Appuyez sur **Échap** pour effacer la recherche.
- **Vitesses d’animation indépendantes** : dans **Animations**, réglez la **Vitesse générale** (ou **Désactivées**), puis ajustez séparément les fenêtres, le dock, ses icônes, le menu Démarrer, les panneaux et **Alt+Tab**. Le réglage **Auto** suit la vitesse générale.
- **Vérificateur de mises à jour intégré** : dans **Général**, Taskless interroge discrètement **GitHub Releases** (`raph559/Taskless`, ou la page des versions si la limite de l’API GitHub est atteinte, au maximum toutes les 6 heures, sans boucle d’interrogation) et affiche une notification discrète avec un lien direct vers les notes de version et l’installateur officiel dès qu’une nouvelle version stable est publiée.

### Panneaux matériel détaillés (CPU, GPU, RAM, Réseau)

Dans la barre du haut, cliquez sur **CPU**, **GPU**, **VRAM**, **RAM** ou le débit **Réseau** pour ouvrir un panneau en verre dépoli ancré directement sous la mesure cliquée.

- **Onglets et clavier** : passez de **CPU**, **GPU**, **RAM** à **Réseau** au clic ou avec **Flèche gauche / droite**, naviguez avec **Tab**, activez avec **Entrée / Espace** et fermez avec **Échap** ou un clic extérieur.
- **Graphiques interactifs** : survolez le graphique sur 60 mesures pour consulter les valeurs passées et leur horodatage.
- **CPU** : nom du processeur, utilisation, fréquence, barres par cœur logique et top 5 des processus.
- **GPU et VRAM** : sélection multi-GPU par carte, barre VRAM, capteurs NVML (température, puissance, ventilateur, horloge sur GPU NVIDIA) et processus GPU.
- **RAM** : barre segmentée Utilisée / Cache, mémoire disponible, validée et en cache, et top 5 des processus.
- **Réseau** : graphique double réception / envoi à échelle automatique, interface active, vitesse de liaison et totaux depuis le démarrage.
- **Collecte à la demande** : la liste des processus ne s’échantillonne que lorsque le panneau est ouvert et s’arrête immédiatement à sa fermeture. Le bouton en pied de panneau ouvre le **Gestionnaire des tâches**.

### Horloge et calendrier

Cliquez sur l’heure dans la barre du haut pour ouvrir le panneau **Horloge et calendrier** en verre dépoli.

- **Heure et date en direct** : heure locale tabulaire, date complète en français et fuseau horaire.
- **Calendrier mensuel** : navigation par boutons, molette ou clavier (**Gauche / Droite / Page précédente / Page suivante**), bouton **Aujourd’hui** (ou touche **Début** / **T**), clic sur le nom du mois pour choisir un mois de l’année, puis sur l’année pour choisir une année de la décennie (**Échap** revient aux jours), numéros de semaine ISO discrets et semaine commençant le **lundi** en français (**dimanche** en anglais).
- **Horloges mondiales** : configurez `[topbar] world_clocks` dans `config.toml` (par exemple `["New York", "Londres", "Tokyo"]`) pour afficher l’heure locale tenant compte de l’heure d’été et l’écart relatif.
- **Raccourcis rapides** : accès direct au centre de **Notifications** (**Win+N**) et aux paramètres **Date et heure** de Windows.

### Dock, Alt+Tab Scène, HDR et intégration Windows

- **Alt+Tab Scène et HDR** : en mode **Scène**, déplacez le pointeur au-delà des bords gauche ou droit de la fenêtre centrale pour faire tourner le carrousel automatiquement. Le sélecteur prend le focus au premier plan devant les jeux plein écran (et le rend en cas d’annulation) et capture les fenêtres HDR en FP16 calibré au niveau blanc SDR.
- **Plein écran sans bordure** : détecté automatiquement au démarrage et au changement de fenêtre active. Appuyer sur **Win** au-dessus d’une application plein écran permet de cliquer directement sur les icônes du dock.
- **Icônes du bureau préservées** : Taskless mémorise la grille de vos icônes avant de réserver l’espace de travail et remet les icônes déplacées en place au démarrage, à la fermeture ou après un changement de résolution.
- **Épingles d’applications Squirrel** : les applications épinglées via un raccourci de lanceur ou de mise à jour (type Squirrel) regroupent correctement leurs fenêtres ouvertes sans créer d’icône en double.
- **Quitter et restaurer** : clic droit sur **Démarrer → Quitter Taskless**, ou exécutez `.\taskless.exe --restore-taskbar` dans PowerShell depuis `%LOCALAPPDATA%\Programs\Taskless`.
