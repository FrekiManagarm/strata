#!/usr/bin/env python3
"""Generate every Strata icon variant into assets/brand/.

The mark is the one drawn by `logo()` in crates/strata-app/src/ui/components.rs:
three bars on a 24-unit grid (x=3, y=4/10/16, widths 18/13/8, height 4,
radius 1.5). If the mark changes there, update BARS below and re-run:

    python3 scripts/gen-icons.py

Needs `rsvg-convert` (brew install librsvg) and macOS `iconutil`.
"""

import shutil
import struct
import subprocess
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "assets" / "brand"

# (x, y, width) in the 24-unit grid; every bar is 4 high with radius 1.5.
BARS = [(3, 4, 18), (3, 10, 13), (3, 16, 8)]
BAR_H, BAR_R = 4, 1.5
# The bars span x 3..21 and y 4..20: an 18x16 box centred on (12, 12).

# Theme tokens (crates/strata-app/src/ui/theme.rs).
STRONG, ACCENT, ACCENT2, BG, SIDEBAR = "#F7F8F8", "#5E6AD2", "#8B93E8", "#08090A", "#0E0F12"
FADE_DARK = "#3A3D4A"  # third bar on dark, as in the app

PALETTES = {
    # On dark backgrounds: exactly the app's colours.
    "dark": (STRONG, ACCENT2, FADE_DARK),
    # On light backgrounds: same hierarchy, inverted.
    "light": ("#16171B", ACCENT, "#C4C7CF"),
    # Single-colour versions, the third bar keeps its fade through opacity.
    "white": ("#FFFFFF", "#FFFFFF", "#FFFFFF"),
    "black": ("#000000", "#000000", "#000000"),
}
MONO_OPACITY = (1.0, 0.7, 0.35)


def bars(colors, scale, cx, cy, opacities=(1, 1, 1)):
    """The three bars, scaled by `scale`, with the mark's centre at (cx, cy)."""
    out = []
    for (x, y, w), color, op in zip(BARS, colors, opacities):
        attrs = f'fill="{color}"' + (f' fill-opacity="{op}"' if op != 1 else "")
        out.append(
            f'<rect x="{cx + (x - 12) * scale:.3f}" y="{cy + (y - 12) * scale:.3f}" '
            f'width="{w * scale:.3f}" height="{BAR_H * scale:.3f}" '
            f'rx="{BAR_R * scale:.3f}" {attrs}/>'
        )
    return "\n  ".join(out)


def svg(size, body):
    return (
        f'<svg xmlns="http://www.w3.org/2000/svg" width="{size}" height="{size}" '
        f'viewBox="0 0 {size} {size}">\n  {body}\n</svg>\n'
    )


def mark_svg(palette, mono=False):
    """The bare mark on the app's 24-unit grid, transparent background."""
    return svg(24, bars(PALETTES[palette], 1, 12, 12, MONO_OPACITY if mono else (1, 1, 1)))


TILE_DEFS = f"""<defs>
    <linearGradient id="bg" x1="0" y1="0" x2="0" y2="1">
      <stop offset="0" stop-color="#1B1C22"/>
      <stop offset="1" stop-color="{BG}"/>
    </linearGradient>
    <linearGradient id="rim" x1="0" y1="0" x2="0" y2="1">
      <stop offset="0" stop-color="#FFFFFF" stop-opacity="0.16"/>
      <stop offset="1" stop-color="#FFFFFF" stop-opacity="0.03"/>
    </linearGradient>
    <filter id="shadow" x="-20%" y="-20%" width="140%" height="140%">
      <feDropShadow dx="0" dy="10" stdDeviation="12" flood-color="#000" flood-opacity="0.35"/>
    </filter>
  </defs>"""


def macos_icon_svg():
    """macOS app icon: Apple's 1024 grid, 824 body with a 100 margin and a shadow."""
    body = (
        f"{TILE_DEFS}\n  "
        '<rect x="100" y="100" width="824" height="824" rx="185" fill="url(#bg)" filter="url(#shadow)"/>\n  '
        '<rect x="100.5" y="100.5" width="823" height="823" rx="184.5" fill="none" stroke="url(#rim)" stroke-width="2"/>\n  '
        + bars(PALETTES["dark"], 25, 512, 512)
    )
    return svg(1024, body)


def rounded_icon_svg():
    """Rounded tile filling the canvas: Windows, Linux, web, favicons."""
    body = (
        f"{TILE_DEFS}\n  "
        '<rect width="1024" height="1024" rx="225" fill="url(#bg)"/>\n  '
        '<rect x="1" y="1" width="1022" height="1022" rx="224" fill="none" stroke="url(#rim)" stroke-width="2"/>\n  '
        + bars(PALETTES["dark"], 34, 512, 512)
    )
    return svg(1024, body)


def square_icon_svg():
    """Full-bleed square, for platforms that apply their own mask (iOS, Android, stores)."""
    body = (
        f"{TILE_DEFS}\n  "
        '<rect width="1024" height="1024" fill="url(#bg)"/>\n  '
        # Mark kept inside the central 66% safe zone of maskable icons.
        + bars(PALETTES["dark"], 30, 512, 512)
    )
    return svg(1024, body)


def render(svg_path, png_path, size):
    png_path.parent.mkdir(parents=True, exist_ok=True)
    subprocess.run(
        ["rsvg-convert", "-w", str(size), "-h", str(size), "-o", str(png_path), str(svg_path)],
        check=True,
    )


def write_ico(pngs, ico_path):
    """ICO holding PNG frames (supported since Windows Vista)."""
    data = [p.read_bytes() for _, p in pngs]
    header = struct.pack("<HHH", 0, 1, len(pngs))
    offset = 6 + 16 * len(pngs)
    entries = b""
    for (size, _), blob in zip(pngs, data):
        dim = 0 if size >= 256 else size
        entries += struct.pack("<BBBBHHII", dim, dim, 0, 0, 1, 32, len(blob), offset)
        offset += len(blob)
    ico_path.write_bytes(header + entries + b"".join(data))


def main():
    if OUT.exists():
        shutil.rmtree(OUT)
    svgs = OUT / "svg"
    svgs.mkdir(parents=True)

    sources = {
        "mark-dark": mark_svg("dark"),
        "mark-light": mark_svg("light"),
        "mark-white": mark_svg("white", mono=True),
        "mark-black": mark_svg("black", mono=True),
        "app-icon-macos": macos_icon_svg(),
        "app-icon-rounded": rounded_icon_svg(),
        "app-icon-square": square_icon_svg(),
    }
    for name, text in sources.items():
        (svgs / f"{name}.svg").write_text(text)
    src = {name: svgs / f"{name}.svg" for name in sources}

    # macOS: .iconset -> .icns
    macos = OUT / "macos"
    with tempfile.TemporaryDirectory() as tmp:
        iconset = Path(tmp) / "Strata.iconset"
        for pt in (16, 32, 128, 256, 512):
            render(src["app-icon-macos"], iconset / f"icon_{pt}x{pt}.png", pt)
            render(src["app-icon-macos"], iconset / f"icon_{pt}x{pt}@2x.png", pt * 2)
        macos.mkdir(parents=True)
        subprocess.run(["iconutil", "-c", "icns", str(iconset), "-o", str(macos / "Strata.icns")], check=True)
        shutil.copytree(iconset, macos / "Strata.iconset")
    render(src["app-icon-macos"], macos / "app-icon-1024.png", 1024)
    # Menu bar: template images (black + alpha, macOS tints them).
    render(src["mark-black"], macos / "menubar" / "StrataTemplate.png", 18)
    render(src["mark-black"], macos / "menubar" / "StrataTemplate@2x.png", 36)

    # Windows: multi-size .ico
    win = OUT / "windows"
    win_sizes = (16, 24, 32, 48, 64, 128, 256)
    frames = []
    for s in win_sizes:
        p = win / "png" / f"strata-{s}.png"
        render(src["app-icon-rounded"], p, s)
        frames.append((s, p))
    write_ico(frames, win / "strata.ico")

    # Linux: hicolor theme layout
    for s in (16, 22, 24, 32, 48, 64, 128, 256, 512):
        render(src["app-icon-rounded"], OUT / "linux" / "hicolor" / f"{s}x{s}" / "apps" / "strata.png", s)
    scalable = OUT / "linux" / "hicolor" / "scalable" / "apps"
    scalable.mkdir(parents=True)
    shutil.copy(src["app-icon-rounded"], scalable / "strata.svg")

    # Web: favicons, touch icon, PWA / maskable
    web = OUT / "web"
    fav = []
    for s in (16, 32, 48):
        p = web / f"favicon-{s}.png"
        render(src["app-icon-rounded"], p, s)
        fav.append((s, p))
    write_ico(fav, web / "favicon.ico")
    shutil.copy(src["app-icon-rounded"], web / "favicon.svg")
    render(src["app-icon-square"], web / "apple-touch-icon.png", 180)
    render(src["app-icon-rounded"], web / "icon-192.png", 192)
    render(src["app-icon-rounded"], web / "icon-512.png", 512)
    render(src["app-icon-square"], web / "icon-maskable-512.png", 512)

    # Bare mark PNGs, transparent background
    for name in ("mark-dark", "mark-light", "mark-white", "mark-black"):
        for s in (16, 24, 32, 48, 64, 128, 256, 512, 1024):
            render(src[name], OUT / "mark" / name / f"{name}-{s}.png", s)

    # Full-size tiles
    for name in ("app-icon-rounded", "app-icon-square"):
        render(src[name], OUT / "png" / f"{name}-1024.png", 1024)

    count = sum(1 for p in OUT.rglob("*") if p.is_file())
    print(f"{count} files in {OUT.relative_to(ROOT)}")


if __name__ == "__main__":
    main()
