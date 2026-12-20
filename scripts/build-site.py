"""Stage only the files intended for the public Taskless site."""
from hashlib import sha256
from pathlib import Path
from shutil import copyfile

root = Path(__file__).resolve().parents[1]
output = root / "target" / "pages"
sources = (
    "site/index.html",
    "site/site.css",
    "site/site.js",
    "site/audio-demo.js",
    "site/audio-demo.css",
    "site/switcher.js",
    "site/switcher.css",
    "site/displays.js",
    "site/displays.css",
    "site/hardware-demo.js",
    "site/hardware-demo.css",
    "site/calendar-demo.js",
    "site/calendar-demo.css",
    "site/dock.svg",
    "assets/taskless.svg",
    "assets/coast.jpg",
    "docs/screenshots/alt-tab-styles.png",
    "docs/screenshots/taskless.webp",
    "docs/screenshots/taskless-still.webp",
    "docs/screenshots/mixer.webp",
    "docs/screenshots/hardware-panels.png",
    "docs/screenshots/calendar.png",
)

output.mkdir(parents=True, exist_ok=True)
names = {Path(path).name for path in sources}
if output.is_symlink() or getattr(output, "is_junction", lambda: False)() or any(
    p.name not in names or p.is_symlink() or not p.is_file() for p in output.iterdir()
):
    raise SystemExit("Unexpected content in target/pages. Use a clean build directory.")
# A new HTML document can arrive while a visitor still has the previous
# scripts and styles in cache. Give each revision its own URL while keeping
# the filenames used by old pages and the release notes available.
index = (root / "site/index.html").read_text(encoding="utf-8")
for source in sources:
    asset = root / source
    if asset.name == "index.html":
        continue
    if asset.suffix in {".js", ".css"}:
        # Stage identical bytes on Windows and the Linux Pages runner.
        data = asset.read_text(encoding="utf-8").encode("utf-8")
        version = sha256(data).hexdigest()[:16]
        url = f'"{asset.name}"'
        if index.count(url) != 1:
            raise SystemExit(f"Expected one reference to {asset.name} in site/index.html")
        index = index.replace(url, f'"{asset.name}?v={version}"')
        (output / asset.name).write_bytes(data)
    else:
        copyfile(asset, output / asset.name)
(output / "index.html").write_bytes(index.encode("utf-8"))
print(f"Staged {len(names)} public files in target/pages")
