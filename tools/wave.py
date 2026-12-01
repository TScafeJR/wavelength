"""Draws assets/wave.webp, the wave that moves in the address bar while a page loads.

It is the wave of the app icon, in the icon's colours, travelling from left to right. It is
drawn at twice its size for sharp screens, with smooth edges kept as alpha, which a GIF could
not keep. Run it from the repository's root: python3 tools/wave.py
"""

import math

from PIL import Image, ImageDraw

WIDTH, HEIGHT = 44, 28  # pixels: 22 by 14 points
FRAMES, MILLISECONDS = 30, 33  # one second for each wavelength travelled
OVER = 4  # drawn larger, then made smaller, for smooth edges
STOPS = [(0.0, (142, 92, 247)), (0.35, (63, 169, 245)), (0.65, (61, 220, 151)), (1.0, (245, 184, 63))]


def colour(t):
    """The icon's gradient at `t` from 0 to 1."""
    for (a, ca), (b, cb) in zip(STOPS, STOPS[1:]):
        if t <= b:
            k = (t - a) / (b - a)
            return tuple(round(x + (y - x) * k) for x, y in zip(ca, cb))
    return STOPS[-1][1]


def frame(phase):
    w, h = WIDTH * OVER, HEIGHT * OVER
    image = Image.new("RGBA", (w, h), (0, 0, 0, 0))
    draw = ImageDraw.Draw(image)
    amplitude, wavelength, thickness = h * 0.28, w * 0.62, 2.2 * 2 * OVER
    margin = thickness
    points = []
    for step in range(0, 241):
        x = margin + (w - 2 * margin) * step / 240
        y = h / 2 + amplitude * math.sin(2 * math.pi * (x / wavelength - phase))
        points.append((x, y))
    # Short pieces, each in the colour of where it is, with round ends so they join smoothly.
    for (x0, y0), (x1, y1) in zip(points, points[1:]):
        t = (x0 - margin) / (w - 2 * margin)
        draw.line([(x0, y0), (x1, y1)], fill=colour(t) + (255,), width=round(thickness))
        r = thickness / 2
        draw.ellipse([x1 - r, y1 - r, x1 + r, y1 + r], fill=colour(t) + (255,))
    small = image.resize((WIDTH, HEIGHT), Image.LANCZOS)
    # The ends fade, so that the wave seems to come and go rather than be cut off.
    alpha = small.getchannel("A")
    fade = Image.new("L", (WIDTH, HEIGHT))
    for x in range(WIDTH):
        edge = min(x + 0.5, WIDTH - x - 0.5) / (WIDTH * 0.22)
        level = round(255 * min(1.0, edge))
        for y in range(HEIGHT):
            fade.putpixel((x, y), level)
    faded = Image.new("L", (WIDTH, HEIGHT))
    faded.putdata([a * f // 255 for a, f in zip(alpha.getdata(), fade.getdata())])
    small.putalpha(faded)
    return small


frames = [frame(i / FRAMES) for i in range(FRAMES)]
frames[0].save(
    "assets/wave.webp",
    save_all=True,
    append_images=frames[1:],
    duration=MILLISECONDS,
    loop=0,
    quality=90,
    alpha_quality=100,
    method=6,
)
print("wrote assets/wave.webp")
