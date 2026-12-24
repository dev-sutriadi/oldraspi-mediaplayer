#!/usr/bin/env python3
"""Regenerate the Ruztpi Player icon (needs cairosvg and Pillow)."""
import io, os
import cairosvg
from PIL import Image

INK, RD, R, RL, GD, G, GL, C, CD = '#3a1020', '#7b0a2c', '#b8143c', '#ec5a80', '#1f5a2a', '#3f8f3a', '#8ccb52', '#fff3dc', '#e0c8a8'
note = 'M12 22V7L27 3V19H23V9.5L16 11.4V24H12Z'
svg = (
    '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32" width="32" height="32">'
    f'<rect x="1" y="1" width="30" height="30" rx="4" fill="{INK}"/><rect x="3" y="3" width="26" height="26" rx="2" fill="{C}"/>'
    f'<rect x="3" y="25" width="26" height="4" fill="{CD}"/>'
    f'<path d="{note}" fill="{GD}" stroke="{INK}" stroke-width="2" stroke-linejoin="round"/>'
    + ''.join(
        f'<circle cx="{x}" cy="{y}" r="5.6" fill="{INK}"/><circle cx="{x}" cy="{y}" r="4.3" fill="{R}"/>'
        f'<circle cx="{x - 1.4}" cy="{y - 1.5}" r="1.3" fill="{RL}"/>'
        for x, y in ((11, 23), (22.5, 19))
    )
    + '</svg>\n'
)
here = os.path.dirname(os.path.abspath(__file__))
open(f"{here}/ruztpi-player.svg", "w").write(svg)
for n in (16, 32, 48):
    png = cairosvg.svg2png(bytestring=svg.encode(), output_width=n, output_height=n)
    open(f"{here}/ruztpi-player-{n}.png", "wb").write(png)
    if n < 48:
        rgba = Image.open(io.BytesIO(png)).convert("RGBA").tobytes()
        argb = bytearray(rgba)
        argb[0::4], argb[2::4] = rgba[2::4], rgba[0::4]
        open(f"{here}/icon-{n}.argb", "wb").write(argb)
