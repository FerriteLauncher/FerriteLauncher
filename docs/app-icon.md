# App icon

The icon is an isometric block of rust-coloured (iron oxide) voxels with its
front top voxel taken out and the inside of that notch glowing, on a dark
rounded square. It is original artwork and uses no Minecraft or Mojang art.
Everything lives in `assets/icons/`:

| Path | Use |
| --- | --- |
| `ferrite.svg` | Source of the main icon (48 px and up) |
| `ferrite-small.svg` | Variant with less padding, used for 16 to 32 px |
| `ferrite-macos.svg` | Variant on Apple's icon grid (824 px tile on a 1024 px canvas) |
| `ferrite-mark.svg` | The block alone on a transparent background, for web pages and docs |
| `png/ferrite-<size>.png` | 16, 24, 32, 48, 64, 128, 256, 512 and 1024 px |
| `ferrite.ico` | Windows icon with 16, 24, 32, 48, 64, 128 and 256 px images |
| `ferrite.icns` | macOS icon (32 to 1024 px images) |
| `macos/ferrite.iconset/` | Every macOS size, with drop shadow, for `iconutil` |
| `linux/hicolor/` | freedesktop icon theme layout, 16 to 512 px plus `scalable/apps/ferrite.svg` |

Every file except `build.py` is generated. To change the icon, edit the
geometry or palette in `assets/icons/build.py` and run it again:

```sh
python3 -m pip install cairosvg pillow
python3 assets/icons/build.py
```

`ferrite.icns` is written by Pillow, which leaves out the 1x 16 and 32 px
images; macOS scales the larger ones down. On a Mac, `iconutil -c icns
assets/icons/macos/ferrite.iconset` builds an `.icns` with every size. On
Linux, copy `linux/hicolor` into `~/.local/share/icons/` (or
`/usr/share/icons/`) and use `Icon=ferrite` in the `.desktop` file.
