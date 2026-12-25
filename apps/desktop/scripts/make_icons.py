"""Generates the app icons from the logo's geometry.

The logo: a white asterisk of eight tapered arms with round tips, on a
red gradient. Large sizes get the soft shadow; small sizes (32 px and
below) get thicker, slightly shorter arms and no shadow, so that the shape
stays readable at 16 px.

Usage (from apps/desktop): python scripts/make_icons.py
Requires Pillow. Writes src-tauri/icons/.
"""

import math
import pathlib

from PIL import Image, ImageDraw, ImageFilter

OUT = pathlib.Path(__file__).resolve().parent.parent / "src-tauri" / "icons"
SUPERSAMPLE = 4

TOP_LEFT = (0xF0, 0x30, 0x3D)
BOTTOM_RIGHT = (0x96, 0x10, 0x1C)
SHADOW = (0x4A, 0x05, 0x0C)


def geometry(small):
    """Arm geometry as fractions of the icon size."""
    if small:
        return {"length": 0.30, "base": 0.115, "tip": 0.078, "corner": 0.14}
    return {"length": 0.325, "base": 0.088, "tip": 0.053, "corner": 0.20}


def asterisk(draw, size, g, fill, offset=(0.0, 0.0)):
    cx = size / 2 + offset[0]
    cy = size / 2 + offset[1]
    length, base, tip = g["length"] * size, g["base"] * size, g["tip"] * size
    for i in range(8):
        a = math.radians(i * 45 - 90)
        dx, dy = math.cos(a), math.sin(a)
        px, py = -dy, dx
        tx, ty = cx + dx * length, cy + dy * length
        draw.polygon(
            [
                (cx + px * base, cy + py * base),
                (tx + px * tip, ty + py * tip),
                (tx - px * tip, ty - py * tip),
                (cx - px * base, cy - py * base),
            ],
            fill=fill,
        )
        draw.ellipse((tx - tip, ty - tip, tx + tip, ty + tip), fill=fill)
    # Fills the joints between arms.
    draw.regular_polygon((cx, cy, base * 1.3), 8, fill=fill)


def gradient(size):
    img = Image.new("RGB", (size, size))
    px = img.load()
    for y in range(size):
        for x in range(size):
            t = (x + y) / (2 * (size - 1))
            px[x, y] = tuple(round(a + (b - a) * t) for a, b in zip(TOP_LEFT, BOTTOM_RIGHT))
    return img


def render(size):
    small = size <= 32
    g = geometry(small)
    s = size * SUPERSAMPLE
    background = gradient(s).convert("RGBA")
    mask = Image.new("L", (s, s), 0)
    ImageDraw.Draw(mask).rounded_rectangle((0, 0, s - 1, s - 1), radius=g["corner"] * s, fill=255)
    icon = Image.new("RGBA", (s, s), (0, 0, 0, 0))
    icon.paste(background, (0, 0), mask)

    if not small:
        shadow = Image.new("L", (s, s), 0)
        asterisk(ImageDraw.Draw(shadow), s, g, 150, offset=(0.006 * s, 0.014 * s))
        shadow = shadow.filter(ImageFilter.GaussianBlur(0.014 * s))
        tint = Image.new("RGBA", (s, s), SHADOW + (255,))
        icon.paste(tint, (0, 0), Image.composite(shadow, Image.new("L", (s, s), 0), mask))

    star = Image.new("L", (s, s), 0)
    asterisk(ImageDraw.Draw(star), s, g, 255)
    icon.paste((255, 255, 255, 255), (0, 0), star)
    return icon.resize((size, size), Image.LANCZOS)


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    pngs = {
        "32x32.png": 32,
        "64x64.png": 64,
        "128x128.png": 128,
        "128x128@2x.png": 256,
        "icon.png": 512,
        "Square30x30Logo.png": 30,
        "Square44x44Logo.png": 44,
        "Square71x71Logo.png": 71,
        "Square89x89Logo.png": 89,
        "Square107x107Logo.png": 107,
        "Square142x142Logo.png": 142,
        "Square150x150Logo.png": 150,
        "Square284x284Logo.png": 284,
        "Square310x310Logo.png": 310,
        "StoreLogo.png": 50,
    }
    for name, size in pngs.items():
        render(size).save(OUT / name)
    # Windows: every size drawn on its own (small ones with the small variant).
    sizes = [16, 20, 24, 32, 40, 48, 64, 128, 256]
    frames = [render(n) for n in sizes]
    frames[-1].save(OUT / "icon.ico", sizes=[(n, n) for n in sizes], append_images=frames[:-1])
    render(1024).save(OUT / "icon.icns")
    print(f"wrote {len(pngs) + 2} icons to {OUT}")


if __name__ == "__main__":
    main()
