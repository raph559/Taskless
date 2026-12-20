<picture>
  <source media="(prefers-reduced-motion: no-preference)" srcset="screenshots/taskless.webp">
  <img src="screenshots/taskless-still.webp" width="100%" alt="Taskless pour Windows 11. La barre du haut affiche l’application active et les statistiques du PC. Le dock agrandit l’icône survolée.">
</picture>

<p align="center">
  <a href="https://raph559.github.io/Taskless/?lang=fr"><strong>Démo interactive</strong></a> &nbsp;·&nbsp;
  <a href="https://github.com/raph559/Taskless/releases"><strong>Versions</strong></a> &nbsp;·&nbsp;
  <a href="GUIDE.md">Guide</a> &nbsp;·&nbsp;
  <a href="../README.md">English</a>
</p>

**Taskless** remplace la barre des tâches de Windows 11 par une barre translucide en haut et un dock flottant en bas des écrans de votre choix. Le dock s’efface dès qu’une fenêtre le recouvre. Pour le faire revenir, placez le pointeur sur le petit trait en bas de l’écran.

## Installation

Téléchargez **[l’installateur pour Windows 11 x64](https://github.com/raph559/Taskless/releases/download/v0.3.0/Taskless-Setup-0.3.0-x64.exe)** et lancez `Taskless-Setup-0.3.0-x64.exe`. L’installateur est non signé. L’installation se fait pour votre compte, sans droits administrateur. Ouvrez Taskless à la fin de l’installation ou depuis le menu Démarrer.

Dans **Votre bureau**, choisissez où afficher Taskless et si vous souhaitez masquer la barre des tâches Windows. Le masquage s’applique à tous les écrans, même si vous affichez Taskless sur l’écran principal uniquement.

Cliquez sur **Voir le récapitulatif** pour passer directement à la confirmation. Dans **Personnaliser**, essayez le dock, la barre du haut, Démarrer, la recherche, Alt + Tab, le centre de contrôle, le son et les animations. L’onglet **Recherche** permet de choisir ce qu’ouvre **Alt + Espace**, la recherche Taskless ou le menu de la fenêtre Windows. Dans le récapitulatif, vous pouvez activer le lancement à l’ouverture de session avant de cliquer sur **Lancer Taskless**.

Si vous annulez, le bureau reste intact. Les mises à jour conservent vos préférences. Pour les modifier, faites un clic droit sur **Démarrer** dans la barre ou le dock, puis choisissez **Réglages…**.

<details>
<summary>Essayer le Centre de contrôle sans modifier la barre des tâches</summary>

Après l’installation, lancez cette commande dans PowerShell. L’aperçu se ferme au bout de dix secondes et ne modifie pas les réglages de démarrage.

```powershell
& "$env:LOCALAPPDATA\Programs\Taskless\taskless.exe" --control-preview 10
```

</details>

[Rétablir la barre](#retrouver-la-barre-des-tâches) · [Intégration à Windows](GUIDE.md#what-taskless-changes-in-windows)

## Dock et raccourcis

- **Dock** — Déplacez librement les applications ouvertes et épinglées. Pour garder une application après sa fermeture, faites un clic droit sur son icône puis choisissez **Garder dans le Dock**.
- **Barre du haut** — Suivez le processeur, le GPU, la mémoire et le réseau. Cliquez sur une mesure pour ouvrir le Gestionnaire des tâches.
- **Démarrer** — Appuyez sur <kbd>Win</kbd> et tapez le nom d’une application. Dès le deuxième caractère, la recherche inclut les fichiers et dossiers indexés.
- **[Taskless Search](GUIDE.md#taskless-search)** — Appuyez sur <kbd>Alt</kbd> + <kbd>Espace</kbd> pour chercher une application ou un fichier sur l’écran du pointeur. Tapez `>` pour les commandes, ou saisissez un calcul comme `200 - 10%`. Pour rendre le raccourci au menu des fenêtres Windows, désactivez **Taskless Search** dans **Démarrer et Alt+Tab**.
- **Sélecteur de fenêtres** — Pour <kbd>Alt</kbd> + <kbd>Tab</kbd>, choisissez [Cartes, Icônes ou Scène](GUIDE.md#start-and-alttab), ou gardez le sélecteur de Windows.

### Plusieurs écrans

Choisissez les écrans du dock dans **Dock → Écrans** et ceux de la barre dans **Barre du haut → Écrans**. Cliquez sur un écran numéroté pour le sélectionner, puis sur d’autres pour les ajouter ou les retirer. Si tous les écrans choisis sont débranchés, Taskless utilise provisoirement l’écran principal.

Pour déplacer Discord, ouvrez l’application, faites un clic droit sur son icône dans le dock et choisissez **Déplacer vers l’écran 2**. Pour que les prochaines fenêtres s’ouvrent aussi sur cet écran, refaites un clic droit et choisissez **Toujours ouvrir sur l’écran 2**. Pour annuler ce choix, sélectionnez **Oublier l’écran préféré**.

Quand vous rebranchez un écran, Taskless essaie de remettre les fenêtres ouvertes à leur place. Si vous déplacez une fenêtre entre-temps, elle reste où vous l’avez mise.

Pour regrouper les fenêtres, faites un clic droit sur **Démarrer** et choisissez **Tout ramener sur l’écran principal**. Le raccourci **Ctrl+Alt+Maj+Début** apparaît dans le menu lorsqu’il est disponible. [Guide des écrans en anglais](GUIDE.md#multiple-displays)

### Centre de contrôle

Cliquez sur le haut-parleur pour ouvrir le mélangeur, puis sur la sortie audio actuelle pour en choisir une autre. Faites glisser le curseur d’une application pour régler son volume ou cliquez sur son icône pour couper le son. La partie claire de chaque curseur indique le niveau sonore en temps réel.

Cliquez sur **Wi-Fi** ou **Bluetooth** pour voir les réseaux enregistrés et les appareils associés au-dessus des nouvelles connexions disponibles.

Au premier lancement, **Personnaliser → Son** présente le mélangeur avec trois applications et un morceau de démonstration. Sur la ligne **Indicateur de volume**, cliquez sur **Taskless** ou **Windows** pour voir l’indicateur pendant 1,5 seconde. Le volume de votre PC reste inchangé.

![Aperçu du Centre de contrôle et du mélangeur. À gauche, les connexions, la luminosité et la lecture audio. À droite, les sorties et le volume par application.](screenshots/mixer.webp)

*Aperçu avec des données fictives. Le réglage de la luminosité nécessite un écran compatible DDC/CI.*

## Retrouver la barre des tâches

Faites un clic droit sur **Démarrer** puis choisissez **Quitter Taskless**. Windows retrouve sa barre des tâches et son réglage de masquage automatique. Si vous avez activé **Lancer Taskless avec Windows**, désactivez cette option dans **Général** avant de quitter pour que Taskless reste fermé à la prochaine connexion.

Si la barre des tâches reste masquée, exécutez cette commande dans PowerShell.

```powershell
& "$env:LOCALAPPDATA\Programs\Taskless\taskless.exe" --restore-taskbar
```

Si Taskless n’a pas enregistré l’état précédent, la commande active le masquage automatique. Placez le pointeur en bas de l’écran et vérifiez les paramètres de la barre des tâches dans Windows. [Instructions de désinstallation](GUIDE.md#uninstall)

## Compilation

Taskless est écrit en Rust et utilise Win32, Direct2D, DirectWrite et Windows.UI.Composition. Sous Windows 11 x64, utilisez la chaîne d’outils `stable-x86_64-pc-windows-gnu`.

```powershell
cargo build --release --locked
cargo test --workspace --locked
```

L’exécutable se trouve dans `target\release\taskless.exe`. Le [guide de contribution](../CONTRIBUTING.md) présente le code source et les tests.

[Signaler un bug](../CONTRIBUTING.md#report-a-bug) · [Historique](../CHANGELOG.md) · [Architecture](DESIGN.md) · [GPL-3.0-or-later](../LICENSE) · [Licences des dépendances](../THIRD-PARTY-NOTICES.md)
