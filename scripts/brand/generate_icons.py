"""Writes the Deiden logo sources (assets/brand/*.svg) and every icon made from them.

Run from the repository root: python3 scripts/brand/generate_icons.py
Needs Pillow and Node with the `playwright` package and its Chromium.
"""

import json
import os
import subprocess
import tempfile
from pathlib import Path

from PIL import Image

ROOT = Path(__file__).resolve().parents[2]
BRAND = ROOT / "assets" / "brand"
ICONS = ROOT / "src-tauri" / "icons"
INK = "#0a0a0a"
PAPER = "#ffffff"

# The mark: a D drawn as fingerprint ridges, on a 100x100 grid.
RIDGES = [
    "M20 68V14H44A36 36 0 0 1 44 86H36",
    "M33 58V27H44A23 23 0 0 1 44 73H33",
    "M46 40A10 10 0 0 1 46 60",
]
# Two ridges for 32 px and below, where three blur together.
RIDGES_SMALL = [
    "M20 66V14H44A36 36 0 0 1 44 86H36",
    "M40 36A14 14 0 0 1 40 64",
]


def ridges(paths, color, width, extra=""):
    body = "".join(f'<path d="{d}"/>' for d in paths)
    return (
        f'<g fill="none" stroke="{color}" stroke-width="{width}" '
        f'stroke-linecap="round" stroke-linejoin="round"{extra}>{body}</g>'
    )


def svg(content, box=100):
    return f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {box} {box}">{content}</svg>\n'


def placed(mark, scale):
    return (
        f'<g transform="translate(50 50) scale({scale}) translate(-50 -50)">{mark}</g>'
    )


def mark(small=False, color=INK):
    return ridges(RIDGES_SMALL, color, 11) if small else ridges(RIDGES, color, 8)


def mac_tile(small=False):
    # macOS icon grid: an 824/1024 rounded square with a soft shadow.
    return svg(
        '<defs><filter id="s" x="-10%" y="-10%" width="120%" height="125%">'
        '<feDropShadow dx="0" dy="1" stdDeviation="1.4" flood-opacity=".28"/></filter></defs>'
        f'<rect x="9.77" y="9.77" width="80.47" height="80.47" rx="18.07" fill="{PAPER}" filter="url(#s)"/>'
        + placed(mark(small), 0.62 if not small else 0.64)
    )


def full_tile(small=False, shape="rounded"):
    if shape == "rounded":
        back = f'<rect width="100" height="100" rx="22" fill="{PAPER}"/>'
    elif shape == "circle":
        back = f'<circle cx="50" cy="50" r="50" fill="{PAPER}"/>'
    else:
        back = f'<rect width="100" height="100" fill="{PAPER}"/>'
    return svg(back + placed(mark(small), 0.78 if small else 0.72))


SOURCES = {
    "deiden-mark.svg": svg(mark()),
    "deiden-mark-small.svg": svg(mark(small=True)),
    "deiden-icon-macos.svg": mac_tile(),
    "deiden-icon-macos-small.svg": mac_tile(small=True),
    "deiden-icon.svg": full_tile(),
    "deiden-icon-small.svg": full_tile(small=True),
    "deiden-icon-round.svg": full_tile(shape="circle"),
    "deiden-icon-round-small.svg": full_tile(small=True, shape="circle"),
    "deiden-icon-square.svg": full_tile(shape="square"),
    "deiden-icon-square-small.svg": full_tile(small=True, shape="square"),
    "deiden-android-foreground.svg": svg(placed(mark(), 0.5)),
}

# The tray icon: build.rs renders it to tray-icon-{22,44}.png (macOS template)
# and tray-icon-win-44.png.
TRAY = svg(mark(small=True))
# Linux panels get no template tinting: a white mark with a dark outline.
TRAY_LINUX = svg(
    ridges(RIDGES_SMALL, INK, 19) + ridges(RIDGES_SMALL, PAPER, 9),
)


def main():
    BRAND.mkdir(parents=True, exist_ok=True)
    for name, content in SOURCES.items():
        (BRAND / name).write_text(content)
    (ICONS / "tray-icon.svg").write_text(TRAY)

    work = Path(tempfile.mkdtemp(prefix="deiden-icons-"))
    (work / "tray-linux.svg").write_text(TRAY_LINUX)
    jobs = []

    def png(source, size, out, background=None):
        src = work / source if source.startswith("tray") else BRAND / source
        job = {"svg": str(src), "out": str(out), "size": size}
        if background:
            job["background"] = background
        jobs.append(job)

    def variant(base, size, small_below=48):
        return f"{base}-small.svg" if size <= small_below else f"{base}.svg"

    # Desktop bundle icons (tauri.conf.json): macOS-style tile with margins.
    for size, name in [
        (512, "icon.png"),
        (128, "128x128.png"),
        (256, "128x128@2x.png"),
        (64, "64x64.png"),
        (1024, "logo.png"),
    ]:
        png(variant("deiden-icon-macos", size), size, ICONS / name)
    png("deiden-icon-macos.svg", 1024, ROOT / "assets" / "logo.png")
    png("deiden-icon-small.svg", 32, ICONS / "32x32.png")

    # Windows Store tiles: full-bleed.
    for size in (30, 44, 71, 89, 107, 142, 150, 284, 310):
        png(variant("deiden-icon", size), size, ICONS / f"Square{size}x{size}Logo.png")
    png("deiden-icon-small.svg", 50, ICONS / "StoreLogo.png")

    # Sources for icon.ico (full-bleed) and icon.icns (macOS tile).
    ico_sizes = (16, 24, 32, 48, 64, 128, 256)
    for size in ico_sizes:
        png(variant("deiden-icon", size, 32), size, work / f"ico-{size}.png")
    icns_sizes = (16, 32, 64, 128, 256, 512, 1024)
    for size in icns_sizes:
        png(variant("deiden-icon-macos", size, 32), size, work / f"icns-{size}.png")

    # Android launcher icons.
    for folder, size, fg in [
        ("mdpi", 48, 108),
        ("hdpi", 49, 162),
        ("xhdpi", 96, 216),
        ("xxhdpi", 144, 324),
        ("xxxhdpi", 192, 432),
    ]:
        out = ICONS / "android" / f"mipmap-{folder}"
        png(variant("deiden-icon", size), size, out / "ic_launcher.png")
        png(variant("deiden-icon-round", size), size, out / "ic_launcher_round.png")
        png("deiden-android-foreground.svg", fg, out / "ic_launcher_foreground.png")

    # iOS: opaque, full-bleed squares; the OS rounds them.
    for path in sorted((ICONS / "ios").glob("AppIcon-*.png")):
        size = Image.open(path).size[0]
        png(variant("deiden-icon-square", size), size, path, background=PAPER)

    # Tray icons, as build.rs makes them.
    png("tray-linux.svg", 44, ICONS / "tray-icon-linux-44.png")
    for size, name in [
        (22, "tray-icon-22.png"),
        (44, "tray-icon-44.png"),
        (44, "tray-icon-win-44.png"),
    ]:
        png("tray.svg", size, ICONS / name)
    (work / "tray.svg").write_text(TRAY)

    jobs_file = work / "jobs.json"
    jobs_file.write_text(json.dumps(jobs))
    subprocess.run(
        ["node", str(Path(__file__).with_name("render.mjs")), str(jobs_file)],
        check=True,
        cwd=work,
        env=os.environ,
    )

    ico = [Image.open(work / f"ico-{s}.png") for s in ico_sizes]
    ico[-1].save(
        ICONS / "icon.ico", sizes=[(s, s) for s in ico_sizes], append_images=ico[:-1]
    )
    icns = [Image.open(work / f"icns-{s}.png") for s in icns_sizes]
    icns[-1].save(ICONS / "icon.icns", append_images=icns[:-1])


if __name__ == "__main__":
    main()
