#!/usr/bin/env python3
"""Build Ferrite's app icon: SVG sources and every raster format.

The icon is an isometric 2x2x2 block of rust-coloured (iron oxide) voxels
with the front top voxel taken out; the three inner faces of that notch glow.
It sits on a dark rounded square, like the ferrite ceramic the app is named
after.

One geometry is drawn in three framings:

* ``ferrite.svg``        the main icon (Windows, Linux, 48 px and up)
* ``ferrite-small.svg``  less padding and a bigger block, for 16 to 32 px
* ``ferrite-macos.svg``  Apple's icon grid (824 px tile on a 1024 px canvas);
                         the drop shadow is added when rasterising
* ``ferrite-mark.svg``   the block alone on a transparent background, for
                         places that draw their own backdrop (web pages, docs)

Running the script writes the SVGs, then ``png/``, ``ferrite.ico``,
``ferrite.icns``, ``macos/ferrite.iconset/`` and ``linux/hicolor/``.

Needs Python 3 with ``cairosvg`` and ``Pillow``:

    python3 -m pip install cairosvg pillow
    python3 assets/icons/build.py
"""

from __future__ import annotations

import io
import math
import shutil
from pathlib import Path

import cairosvg
from PIL import Image, ImageFilter

HERE = Path(__file__).resolve().parent
CANVAS = 1024

# Palette: iron oxide on ferrite.
TILE_TOP = "#30323A"
TILE_BOTTOM = "#16171B"
FACE_TOP = ("#F4AE6C", "#E8914A")
FACE_LEFT = ("#CF6223", "#B44D19")
FACE_RIGHT = ("#8E3913", "#6E2A0E")
GLOW_TOP = ("#FFE39A", "#FFC766")
GLOW_LEFT = ("#FFB347", "#F59A33")
GLOW_RIGHT = ("#F08F34", "#D9731F")

COS30 = math.cos(math.radians(30))


def project(point, cx, cy, unit):
    """Isometric projection; +x goes right-down, +y left-down, +z up."""
    x, y, z = point
    return (cx + (x - y) * COS30 * unit, cy + (x + y) * 0.5 * unit - z * unit)


def polygon(points, cx, cy, unit, fill, extra=""):
    coords = " ".join(
        f"{a:.2f},{b:.2f}" for a, b in (project(p, cx, cy, unit) for p in points)
    )
    # A hairline stroke in the fill colour hides anti-aliasing seams between faces.
    return (
        f'<polygon points="{coords}" fill="{fill}" stroke="{fill}" '
        f'stroke-width="{unit / 120:.2f}" stroke-linejoin="round"{extra}/>'
    )


def gradient(gid, colours, x1=0, y1=0, x2=0, y2=1):
    a, b = colours
    return (
        f'<linearGradient id="{gid}" x1="{x1}" y1="{y1}" x2="{x2}" y2="{y2}">'
        f'<stop offset="0" stop-color="{a}"/><stop offset="1" stop-color="{b}"/>'
        "</linearGradient>"
    )


def block(cx, cy, unit):
    """The notched block. The cube spans 0..2 on each axis; voxel (1,1,1) is gone."""
    faces = [
        # Outer faces (L-shapes).
        ("top", [(0, 0, 2), (2, 0, 2), (2, 1, 2), (1, 1, 2), (1, 2, 2), (0, 2, 2)]),
        ("right", [(2, 0, 0), (2, 2, 0), (2, 2, 1), (2, 1, 1), (2, 1, 2), (2, 0, 2)]),
        ("left", [(0, 2, 0), (2, 2, 0), (2, 2, 1), (1, 2, 1), (1, 2, 2), (0, 2, 2)]),
        # Inner faces of the notch.
        ("glow-top", [(1, 1, 1), (2, 1, 1), (2, 2, 1), (1, 2, 1)]),
        ("glow-right", [(1, 1, 1), (1, 2, 1), (1, 2, 2), (1, 1, 2)]),
        ("glow-left", [(1, 1, 1), (2, 1, 1), (2, 1, 2), (1, 1, 2)]),
    ]
    return "\n  ".join(
        polygon(pts, cx, cy, unit, f"url(#{name})") for name, pts in faces
    )


def svg(tile_x, tile_size, radius, unit, cy_offset=8, tile=True):
    """One framing of the icon on a 1024 px canvas; tile=False leaves out the rounded square."""
    cx = CANVAS / 2
    # project() maps (1,1,1), the cube's centre, to (cx, cy) as well as the origin
    # point: (x - y) and (x + y) / 2 - z are both 0 there.
    cy = CANVAS / 2 + cy_offset
    inset = tile_size / 300
    defs = "".join(
        [
            gradient("tile", (TILE_TOP, TILE_BOTTOM)),
            gradient("top", FACE_TOP, 0, 0, 1, 1),
            gradient("left", FACE_LEFT),
            gradient("right", FACE_RIGHT),
            gradient("glow-top", GLOW_TOP, 0, 0, 1, 1),
            gradient("glow-left", GLOW_LEFT),
            gradient("glow-right", GLOW_RIGHT),
        ]
    )
    tile_svg = (
        f'  <rect x="{tile_x}" y="{tile_x}" width="{tile_size}" height="{tile_size}" rx="{radius}" fill="url(#tile)"/>\n'
        f'  <rect x="{tile_x + inset:.2f}" y="{tile_x + inset:.2f}" width="{tile_size - 2 * inset:.2f}" '
        f'height="{tile_size - 2 * inset:.2f}" rx="{radius - inset:.2f}" fill="none" stroke="#FFFFFF" '
        f'stroke-opacity="0.10" stroke-width="{2 * inset:.2f}"/>\n'
        if tile
        else ""
    )
    return f"""<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {CANVAS} {CANVAS}" width="{CANVAS}" height="{CANVAS}">
  <title>Ferrite</title>
  <defs>{defs}</defs>
{tile_svg}  {block(cx, cy, unit)}
</svg>
"""


VARIANTS = {
    "ferrite.svg": svg(tile_x=64, tile_size=896, radius=200, unit=172),
    "ferrite-small.svg": svg(tile_x=16, tile_size=992, radius=210, unit=208, cy_offset=4),
    "ferrite-macos.svg": svg(tile_x=100, tile_size=824, radius=185, unit=158),
    "ferrite-mark.svg": svg(tile_x=0, tile_size=CANVAS, radius=0, unit=236, cy_offset=0, tile=False),
}


def render(svg_name: str, size: int) -> Image.Image:
    data = cairosvg.svg2png(
        bytestring=VARIANTS[svg_name].encode(), output_width=size, output_height=size
    )
    return Image.open(io.BytesIO(data)).convert("RGBA")


def render_main(size: int) -> Image.Image:
    return render("ferrite-small.svg" if size <= 32 else "ferrite.svg", size)


def render_macos(size: int) -> Image.Image:
    """Apple-grid icon with a soft drop shadow under the tile."""
    scale = 4 if size < 256 else 1  # draw small sizes large, then shrink
    big = size * scale
    icon = render("ferrite-macos.svg", big)
    alpha = icon.getchannel("A")
    shadow = Image.new("RGBA", icon.size, (0, 0, 0, 0))
    shadow.putalpha(alpha.point(lambda a: a * 0.35))
    shadow = shadow.filter(ImageFilter.GaussianBlur(big * 0.012))
    out = Image.new("RGBA", icon.size, (0, 0, 0, 0))
    out.alpha_composite(shadow, (0, round(big * 0.010)))
    out.alpha_composite(icon)
    if scale != 1:
        out = out.resize((size, size), Image.LANCZOS)
    return out


def clean(path: Path) -> None:
    if path.is_dir():
        shutil.rmtree(path)
    elif path.exists():
        path.unlink()


def main() -> None:
    for name, text in VARIANTS.items():
        (HERE / name).write_text(text)

    # Plain PNGs.
    png_dir = HERE / "png"
    clean(png_dir)
    png_dir.mkdir()
    for size in (16, 24, 32, 48, 64, 128, 256, 512, 1024):
        render_main(size).save(png_dir / f"ferrite-{size}.png", optimize=True)

    # Windows .ico.
    ico_sizes = (16, 24, 32, 48, 64, 128, 256)
    images = [render_main(s) for s in ico_sizes]
    images[-1].save(
        HERE / "ferrite.ico",
        format="ICO",
        sizes=[(s, s) for s in ico_sizes],
        append_images=images[:-1],
    )

    # macOS .iconset folder (for `iconutil -c icns`) and a ready .icns.
    iconset = HERE / "macos" / "ferrite.iconset"
    clean(HERE / "macos")
    iconset.mkdir(parents=True)
    for base in (16, 32, 128, 256, 512):
        render_macos(base).save(iconset / f"icon_{base}x{base}.png", optimize=True)
        render_macos(base * 2).save(iconset / f"icon_{base}x{base}@2x.png", optimize=True)
    icns_sizes = (16, 32, 64, 128, 256, 512, 1024)
    mac_images = [render_macos(s) for s in icns_sizes]
    mac_images[-1].save(HERE / "ferrite.icns", format="ICNS", append_images=mac_images[:-1])

    # Linux freedesktop hicolor theme layout.
    hicolor = HERE / "linux" / "hicolor"
    clean(HERE / "linux")
    for size in (16, 22, 24, 32, 48, 64, 128, 256, 512):
        d = hicolor / f"{size}x{size}" / "apps"
        d.mkdir(parents=True)
        render_main(size).save(d / "ferrite.png", optimize=True)
    scalable = hicolor / "scalable" / "apps"
    scalable.mkdir(parents=True)
    (scalable / "ferrite.svg").write_text(VARIANTS["ferrite.svg"])

    print("icons written to", HERE)


if __name__ == "__main__":
    main()
