"""Makes the app's wallpapers (original artwork, computed from scratch).

    python generate.py OUT_DIR [--size 2560x1440] [--only name,name]

Needs numpy, scipy and Pillow. The same version of this file always makes the
same pictures. Colours are mixed in linear light; a fine grain hides banding.
"""

import argparse
import sys
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

import numpy as np
from PIL import Image
from scipy.ndimage import gaussian_filter, map_coordinates


def linear(hex_color):
    c = np.array([int(hex_color[i : i + 2], 16) for i in (1, 3, 5)]) / 255
    return np.where(c <= 0.04045, c / 12.92, ((c + 0.055) / 1.055) ** 2.4)


def encode(rgb):
    rgb = np.clip(rgb, 0, 1)
    return np.where(rgb <= 0.0031308, rgb * 12.92, 1.055 * rgb ** (1 / 2.4) - 0.055)


def ramp(t, colors):
    """`colors` evenly spaced over 0..1, smoothly joined, in a perceptual space."""
    stops = np.cbrt(np.array([linear(c) for c in colors]))
    x = np.clip(t, 0, 1) * (len(colors) - 1)
    i = np.minimum(x.astype(int), len(colors) - 2)
    f = (x - i)[..., None]
    f = f * f * (3 - 2 * f)
    return (stops[i] * (1 - f) + stops[i + 1] * f) ** 3


def smooth(a, b, x):
    t = np.clip((x - a) / (b - a), 0, 1)
    return t * t * (3 - 2 * t)


def over(base, color, alpha):
    a = alpha[..., None]
    return base * (1 - a) + color * a


class Canvas:
    def __init__(self, width, height, seed):
        self.rng = np.random.default_rng(seed)
        self.w, self.h = width, height
        self.px = 1 / height
        # x spans the aspect ratio, y goes from 0 (top) to 1.
        self.x, self.y = np.meshgrid(
            (np.arange(width) + 0.5) / height, (np.arange(height) + 0.5) / height
        )

    def noise(self, x, y, scale, octaves=1):
        """Smooth value noise in about -1..1, with features `1 / scale` wide."""
        total, gain = 0.0, 1.0
        for _ in range(octaves):
            grid = self.rng.uniform(-1, 1, (64, 64))
            coords = [np.asarray(y * scale + 20), np.asarray(x * scale + 20)]
            total = total + gain * 1.6 * map_coordinates(grid, coords, order=3, mode="wrap")
            scale, gain = scale * 2, gain * 0.5
        return total


def silk(c, colors, angle=-0.45, folds=2.6, warp=0.33, shade=1.0):
    """Draped cloth: folds lit from above, coloured across their width."""
    u = c.x * np.cos(angle) - c.y * np.sin(angle)
    v = c.x * np.sin(angle) + c.y * np.cos(angle)
    v = v + warp * c.noise(u * 0.9, v * 0.5, 1.3) + 0.10 * c.noise(u, v * 0.6, 2.7)
    phase = v * folds * 2 * np.pi + 1.1 * c.noise(u * 0.5, v * 0.5, 1.7)
    height = np.sin(phase) + 0.35 * np.sin(phase * 2.03 + 1.7 * u)
    # The slope across the folds decides how much light a point gets.
    dy, dx = np.gradient(height * 0.055, c.px)
    normal = 1 / np.sqrt(1 + dx * dx + dy * dy)
    light = (-0.45 * dx - 0.75 * dy + 0.9) * normal
    tone = 0.5 + 0.33 * c.noise(u, v, 0.9) + 0.16 * height
    rgb = ramp(tone, colors)
    rgb = rgb * (0.42 + 0.72 * smooth(-0.35, 1.25, light))[..., None] ** shade
    gleam = np.clip(light, 0, None) ** 14
    return rgb + 0.16 * (gleam / max(gleam.max(), 1e-6))[..., None] * (0.35 + rgb)


def waves(c, sky, layers, glow=None):
    """Broad overlapping sheets, each with its own light and a soft shadow."""
    rgb = ramp(c.y * 0.9 + 0.12 * c.noise(c.x, c.y, 0.8), sky)
    if glow:
        gx, gy, r, color, k = glow
        d = np.hypot(c.x - gx, c.y - gy)
        rgb = rgb + k * np.exp(-((d / r) ** 2))[..., None] * linear(color)
    n = len(layers)
    for i, colors in enumerate(layers):
        base = 0.34 + 0.62 * i / n
        px, a = c.rng.uniform(0, 6.28, 3), 0.13 * (1 - 0.35 * i / n)
        edge = (
            base
            + a * np.sin(c.x * 1.9 + px[0])
            + a * 0.55 * np.sin(c.x * 3.4 + px[1])
            + c.rng.uniform(-0.09, 0.09) * (c.x - 0.9)
        )
        slope = np.gradient(edge, c.px, axis=1)
        d = (c.y - edge) / np.sqrt(1 + slope * slope)
        rgb = rgb * (1 - 0.42 * np.exp(-np.clip(-d, 0, None) / 0.05) * (d < 0))[..., None]
        tone = d * 1.7 + 0.22 * np.sin(c.x * 1.6 + px[2]) + 0.15
        sheet = ramp(tone, colors)
        rim = np.exp(-np.clip(d, 0, None) / 0.012)
        sheet = sheet + 0.22 * rim[..., None] * (sheet + 0.12)
        rgb = over(rgb, sheet, np.clip(d / c.px + 0.5, 0, 1))
    return rgb


def dunes(c, sky, near, far, sun=None, count=6, rough=0.4):
    """Ridges fading into haze, under a clear sky."""
    rgb = ramp(c.y * 1.45, sky)
    if sun:
        sx, sy, r, color = sun
        d = np.hypot(c.x - sx, c.y - sy)
        rgb = rgb + 0.55 * np.exp(-((d / (r * 4.5)) ** 2))[..., None] * linear(color)
        rgb = over(rgb, linear(color), np.clip((r - d) / c.px + 0.5, 0, 1))
    for i in range(count):
        k = i / (count - 1)
        line = c.x[0]
        crest = c.noise(line, np.full_like(line, 3.0 + i), 0.9 + 0.5 * (1 - k))
        detail = c.noise(line, np.full_like(line, 9.0 + i), 5.0, 4)
        edge = 0.47 + 0.46 * k**1.15 - 0.085 * crest - 0.018 * rough * detail
        d = c.y - edge[None, :]
        body = ramp(np.full((1, 1), k), far + near)[0, 0]
        haze = ramp(np.full((1, 1), max(k - 0.22, 0)), far + near)[0, 0]
        # The mist follows the ridge's broad shape, not each of its teeth.
        broad = gaussian_filter(edge, 0.09 * c.h, mode="nearest")
        mist = smooth(-0.03, 0.27, c.y - broad[None, :])[..., None]
        rgb = over(rgb, body * (1 - mist) + haze * mist, np.clip(d / c.px + 0.5, 0, 1))
    return rgb


def mesh(c, base, blobs, warp=0.35):
    """Large soft pools of colour flowing into each other."""
    wx = c.x + warp * c.noise(c.x, c.y, 1.1)
    wy = c.y + warp * c.noise(c.x, c.y, 1.1)
    total = np.full(c.x.shape, 0.16)
    rgb = total[..., None] * linear(base)
    for x, y, r, color in blobs:
        w = np.exp(-(((wx - x) ** 2 + (wy - y) ** 2) / (r * r)) * 1.6)
        total = total + w
        rgb = rgb + w[..., None] * linear(color)
    return rgb / total[..., None]


def fluted(c, picture, ribs=26, strength=0.075, angle=0.0):
    """`picture` seen through vertical ribbed glass."""
    u = (c.x + angle * c.y) * ribs / (c.w / c.h)
    f = u - np.floor(u) - 0.5
    shift = strength * f * (1 + 2.2 * f * f)
    rows = c.y / c.px - 0.5
    cols = (c.x - shift) / c.px - 0.5
    seen = np.stack(
        [map_coordinates(picture[..., k], [rows, cols], order=1, mode="reflect") for k in range(3)], -1
    )
    shade = 1 - 0.30 * smooth(0.30, 0.5, f) + 0.16 * smooth(0.36, 0.5, -f)
    return seen * shade[..., None]


def horizon(c, night, glow, centre=(0.89, 2.02), radius=1.36):
    """The lit edge of a planet from orbit."""
    d = np.hypot(c.x - centre[0], c.y - centre[1]) - radius
    side = 0.35 + 0.65 * np.exp(-(((c.x - centre[0] - 0.18) / 0.75) ** 2))
    rgb = ramp(c.y, night)
    air = np.exp(-np.clip(d, 0, None) / 0.10) * side
    thin = np.exp(-np.clip(d, 0, None) / 0.018) * side
    rgb = rgb + 0.75 * air[..., None] * linear(glow[0]) + 0.9 * thin[..., None] * linear(glow[1])
    inner = np.exp(np.clip(d, None, 0) / 0.055) * side
    ground = 0.02 * linear(glow[0]) + 0.42 * inner[..., None] * linear(glow[0])
    ground = ground + np.exp(np.clip(d, None, 0) / 0.006)[..., None] * side[..., None] * linear(glow[2])
    rgb = over(rgb, ground, np.clip(-d / c.px + 0.5, 0, 1))
    stars = np.zeros(c.x.shape)
    n = 420
    ys, xs = c.rng.uniform(0, 0.75, n), c.rng.uniform(0, c.w / c.h, n)
    stars[(ys * c.h).astype(int), (xs * c.h).astype(int)] = c.rng.uniform(0.1, 1, n) ** 3
    s = c.h / 1440
    stars = gaussian_filter(stars, 0.9 * s) * 5.5 * s * s
    return rgb + (stars * (d > 0.05))[..., None]


WALLPAPERS = {
    # Silk
    "iris": lambda c: silk(c, ["#160A4A", "#4B22C9", "#8E5BFF", "#F08FC7", "#FFD9C2"]),
    "ember": lambda c: silk(c, ["#2A0618", "#A3152F", "#F2542D", "#FFA64D", "#FFE3B0"], angle=0.5),
    "tide": lambda c: silk(c, ["#021B3A", "#0A4FA8", "#1FA3D8", "#8BE3E0", "#EAFBF3"], angle=-0.7, folds=2.2),
    "pearl": lambda c: silk(c, ["#8F8BB0", "#BDB6D3", "#DDD5E3", "#EDE1DC", "#F6EEE6"], angle=0.35, shade=0.75),
    "onyx": lambda c: silk(c, ["#050507", "#121217", "#26262E", "#4A4A57", "#8C8C9C"], angle=-0.3),
    # Waves
    "dusk": lambda c: waves(
        c,
        ["#1B1464", "#6A35C9", "#F07AA8", "#FFC59A"],
        [["#FF9E7A", "#E2477F"], ["#E8558F", "#8B2FB3"], ["#9A45D6", "#4320A6"], ["#5A35D0", "#1C1160"]],
        (1.25, 0.28, 0.42, "#FFC08A", 0.5),
    ),
    "coast": lambda c: waves(
        c,
        ["#BFE6FF", "#E9F6FF", "#FFF1DC"],
        [["#8FE0E6", "#3FB6D6"], ["#3FC1D9", "#1580C4"], ["#2A93DA", "#0D4FA3"], ["#1B62BD", "#07245E"]],
        (0.4, 0.2, 0.4, "#FFE9B8", 0.35),
    ),
    "grove": lambda c: waves(
        c,
        ["#DDF6C8", "#F6FBD9", "#FFF3C4"],
        [["#C6EB8E", "#6CC47A"], ["#74CF86", "#239A6C"], ["#2FA97A", "#0C6156"], ["#14735F", "#052F35"]],
        (1.3, 0.2, 0.4, "#FFF6B0", 0.35),
    ),
    # Landscapes
    "summit": lambda c: dunes(
        c, ["#1D2B64", "#5B5FC7", "#F2A0B5", "#FFD9B0"], ["#3A2A6B", "#120D33"], ["#E9A0BE", "#9C6FC0"],
        (1.18, 0.36, 0.055, "#FFF0D6"), rough=1.5,
    ),
    "desert": lambda c: dunes(
        c, ["#FFB77A", "#FFD7A6", "#FFEBD0"], ["#B5432B", "#5A1522"], ["#F9C08F", "#EA8350"],
        (0.55, 0.30, 0.07, "#FFF8E8"), count=5, rough=0.12,
    ),
    "fjord": lambda c: dunes(
        c, ["#8FB9DD", "#C9DFEE", "#F1F1EC"], ["#1F4A66", "#0A1F30"], ["#B9D2E2", "#6D9BB8"], rough=1.3,
    ),
    # Glass
    "prism": lambda c: fluted(c, mesh(c, "#0B0630", [
        (0.2, 0.2, 0.5, "#5B2BFF"), (0.8, 0.7, 0.5, "#FF4F9A"), (1.5, 0.2, 0.36, "#FF9A4D"), (1.45, 0.95, 0.5, "#4A22E0")], warp=0.2)),
    "lagoon": lambda c: fluted(c, mesh(c, "#021B33", [
        (0.2, 0.85, 0.5, "#0057D9"), (0.75, 0.25, 0.5, "#17C3C9"), (1.3, 0.7, 0.5, "#0B7BE0"), (1.65, 0.15, 0.45, "#C9FFE0")]), ribs=18, strength=0.1, angle=0.35),
    "smoke": lambda c: fluted(c, mesh(c, "#060608", [
        (0.35, 0.2, 0.4, "#6E6E7C"), (1.0, 0.85, 0.5, "#1C1C24"), (1.5, 0.3, 0.38, "#B9B9C6")]), ribs=30),
    # Colour pools
    "bloom": lambda c: mesh(c, "#FFF2EA", [
        (0.15, 0.2, 0.5, "#FFB3C7"), (0.9, 0.9, 0.55, "#C9A7FF"), (1.6, 0.2, 0.55, "#FFD49A"), (1.0, 0.25, 0.4, "#FFF6F0")]),
    "aurora": lambda c: mesh(c, "#03101F", [
        (0.3, 0.55, 0.45, "#14D9A2"), (0.85, 0.35, 0.42, "#1C86F2"), (1.4, 0.6, 0.48, "#7C3CFF"), (1.75, 0.1, 0.35, "#E85BC8"), (0.75, 1.1, 0.35, "#04121F")], warp=0.22),
    # Night
    "orbit": lambda c: horizon(c, ["#020208", "#05061A", "#0A0D2E"], ["#3A5BFF", "#9CC4FF", "#FFFFFF"]),
    "eclipse": lambda c: horizon(c, ["#060203", "#12040C", "#260A18"], ["#FF4A2E", "#FFB27A", "#FFF3E0"]),
}


def make(job):
    name, out, width, height, quality = job
    c = Canvas(width, height, seed=sum(ord(ch) * 31**i for i, ch in enumerate(name)) % 2**32)
    rgb = encode(WALLPAPERS[name](c))
    rgb = rgb + c.rng.normal(0, 0.004, (height, width, 1))
    pixels = (np.clip(rgb, 0, 1) * 255 + 0.5).astype(np.uint8)
    Image.fromarray(pixels).save(out / f"{name}.jpg", quality=quality, subsampling=2, optimize=True, progressive=False)
    return name


def main():
    p = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    p.add_argument("out", type=Path)
    p.add_argument("--size", default="2560x1440")
    p.add_argument("--quality", type=int, default=84)
    p.add_argument("--only", default="")
    a = p.parse_args()
    a.out.mkdir(parents=True, exist_ok=True)
    width, height = map(int, a.size.split("x"))
    names = [n for n in a.only.split(",") if n] or list(WALLPAPERS)
    with ProcessPoolExecutor(6) as pool:
        for name in pool.map(make, [(n, a.out, width, height, a.quality) for n in names]):
            print(name)
    return 0


if __name__ == "__main__":
    sys.exit(main())
