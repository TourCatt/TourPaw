"""Render the hand-drawn TourPaw SVG master into the app and Windows icon set.

Usage:
    python tools/make_tourpaw_icons.py

Requires: Pillow and resvg-py (``pip install pillow resvg-py``).
The vector source is assets/tourpaw-icon.svg; every size is rasterized from
the SVG (not upscaled from a bitmap), then packed into a multi-resolution ICO.
"""
from __future__ import annotations

import io
import os
from pathlib import Path

from PIL import Image
import resvg_py

ROOT = Path(__file__).resolve().parent.parent
SVG = ROOT / "assets" / "tourpaw-icon.svg"
OUT = ROOT / "icons"
ICO_SIZES = [16, 24, 32, 48, 64, 128, 256]
PNG_TARGETS = {32: "32x32.png", 128: "128x128.png", 256: "128x128@2x.png"}


def render(size: int) -> Image.Image:
    data = bytes(resvg_py.svg_to_bytes(svg_path=str(SVG), width=size, height=size))
    return Image.open(io.BytesIO(data)).convert("RGBA")


def main() -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    for size, name in PNG_TARGETS.items():
        render(size).save(OUT / name, "PNG")

    # Build a multi-resolution ICO with each frame rendered directly from SVG.
    frames = [render(size) for size in ICO_SIZES]
    largest = frames[-1]
    # Pillow writes properly formed ICO frames; supply the per-size PNG frames
    # through ICO's append mechanism to keep every resolution crisp.
    ico_path = OUT / "icon.ico"
    largest.save(
        ico_path,
        format="ICO",
        sizes=[(s, s) for s in ICO_SIZES],
        append_images=frames[:-1],
    )
    print(f"wrote {len(PNG_TARGETS)} PNGs and {len(ICO_SIZES)}-size ICO to {OUT}")


if __name__ == "__main__":
    main()