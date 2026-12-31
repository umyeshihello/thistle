
"""Draws the Thistle logo: a thistle in dithered dots. Needs numpy and Pillow.

Usage: python3 logo.py logo.png icon.ico
"""
import math, sys
import numpy as np
from PIL import Image, ImageDraw, ImageFilter

N = 64          # dots per side
S = 16          # supersampling of the greyscale drawing
CELL = 12       # pixels per dot in the result
BORDER = 6      # thickness of the border, in dots
PALETTE = [(24, 19, 14), (139, 104, 66), (205, 175, 128), (244, 231, 203)]
INK = PALETTE[0]

def drawing():
    """The picture in grey, 0 for black to 1 for cream."""
    big = N * S
    y, x = np.mgrid[0:big, 0:big] / S
    cx = 32
    # Light falls from the top left.
    pixels = 1.0 - 0.36 * np.clip(np.hypot(x - 20, y - 14) / 58, 0, 1) ** 1.6

    def shape(points):
        mask = Image.new("L", (big, big), 0)
        ImageDraw.Draw(mask).polygon([(a * S, b * S) for a, b in points], fill=255)
        return mask

    def paint(mask, shade, outline=1.0):
        """Fills a shape and puts an ink line around it."""
        nonlocal pixels
        grown = mask.filter(ImageFilter.MaxFilter(int(outline * S) * 2 + 1))
        pixels = np.where(np.asarray(grown) > 0, 0, pixels)
        pixels = np.where(np.asarray(mask) > 0, shade, pixels)

    paint(shape([(cx - 1, 46), (cx + 1, 46), (cx + 1, 66), (cx - 1, 66)]), .45)
    for side, light in [(-1, .52), (1, .36)]:
        m = lambda points: [(cx + side * a, b) for a, b in points]
        paint(shape(m([(1.5, 61), (7, 60), (11, 61.5), (12.5, 56.5), (18, 57), (18, 51.5), (24, 50), (25, 39.5),
                       (19.5, 43), (16.5, 40.5), (13.5, 46.5), (9, 46), (7, 52), (1.5, 56)])),
              np.clip(light - (y - 48) * .014, .2, 1))
        # The middle vein.
        vein = Image.new("L", (big, big), 0)
        ImageDraw.Draw(vein).line([(a * S, b * S) for a, b in m([(2, 58.5), (12, 51.5), (19.5, 46)])], fill=255, width=S)
        pixels = np.where(np.asarray(vein) > 0, 0, pixels)

    # The tuft: rows of spikes, from the back to the front.
    for reach, count, spread, light in [(27, 9, 1.0, .34), (21, 8, .84, .52), (14.5, 7, .7, .74)]:
        order = sorted(range(count), key=lambda i: -abs(i - (count - 1) / 2))
        for i in order:
            t = i / (count - 1) * 2 - 1
            angle = t * spread
            sx, sy = math.sin(angle), math.cos(angle)
            foot = (cx + t * 6, 32)
            tip = (cx + t * 3 + sx * reach, 32 - sy * reach)
            w = 2.3
            shade = np.clip(light - .12 * t + (32 - y) * .006, .12, 1)
            paint(shape([(foot[0] - sy * w, foot[1] - sx * w), tip, (foot[0] + sy * w, foot[1] + sx * w)]), shade, .55)

    # The bulb, shaded like a ball, with rows of scales.
    bulb = Image.new("L", (big, big), 0)
    ImageDraw.Draw(bulb).ellipse([(cx - 12) * S, 26 * S, (cx + 12) * S, 50 * S], fill=255)
    bulb = Image.fromarray(np.where(y < 31, 0, np.asarray(bulb)).astype("uint8"))
    shade = np.clip(1.0 - .72 * np.hypot(x - 26, y - 34) / 17, .1, 1)
    paint(bulb, shade)

    shrink = lambda image: np.asarray(image.resize((N, N), Image.BOX)) / 255.0
    grey = shrink(Image.fromarray((np.clip(pixels, 0, 1) * 255).astype("uint8"))).copy()
    # The scales go on the grid itself, so that dithering cannot break them up.
    row, col = np.mgrid[0:N, 0:N]
    lines = ((col + row - 63) % 6 == 0) | ((col - row) % 6 == 0)
    grey[lines & (shrink(bulb) > .6)] = 0
    return grey

def bayer(n):
    if n == 1:
        return np.zeros((1, 1))
    m = bayer(n // 2)
    return np.block([[4 * m, 4 * m + 2], [4 * m + 3, 4 * m + 1]])

# At 16 pixels, only something drawn for it is recognisable.
TINY = """
...b..bb..b...
.b.bb.bb.bb.b.
.bbbbbbbbbbbb.
..bbbbbbbbbb..
...bbbbbbbb...
....bbbbbb....
....######....
...#t.tt.t#...
...#.#tt#.#...
...#t.tt.t#...
bb..#.tt.#..bb
bbb..####..bbb
.bbb..##..bbb.
..bbbb##bbbb..
""".split()

def icon(path):
    """The Windows icon. Dots would only be noise at these sizes, so small ones
    use the drawing without them, closer up and with a thinner border."""
    grey = drawing()
    ramp = [np.interp(grey, [0, .33, .66, 1], [c[i] for c in PALETTE]) for i in range(3)]
    plain = Image.fromarray(np.stack(ramp, -1).astype("uint8"))
    images = []
    for size in [16, 20, 24, 32, 40, 48, 64, 128, 256]:
        if size >= 128:
            images.append(LOGO.resize((size, size), Image.LANCZOS))
            continue
        border = max(1, round(size / 16))
        inner = size - 2 * border
        image = Image.new("RGBA", (size, size), INK)
        if size == 16:
            for y, row in enumerate(TINY):
                for x, dot in enumerate(row):
                    image.putpixel((x + 1, y + 1), PALETTE["#bt.".index(dot)])
        else:
            image.paste(plain.crop((4, 1, 60, 57)).resize((inner, inner), Image.LANCZOS), (border, border))
        for x in (0, size - 1):
            for y in (0, size - 1):
                image.putpixel((x, y), (0, 0, 0, 0))
        images.append(image)
    images[-1].save(path, append_images=images[:-1], sizes=[i.size for i in images])

def main(path, icon_path):
    grey = drawing()
    threshold = np.tile((bayer(4) + .5) / 16, (N // 4, N // 4))
    levels = np.clip(np.floor(grey * 3 + threshold), 0, 3).astype(int)
    side = (N + 2 * BORDER) * CELL
    # Each dot is round, on top of a slightly darker ground.
    k = 4
    out = Image.new("RGB", (side * k, side * k), INK)
    d = ImageDraw.Draw(out)
    o, c = BORDER * CELL * k, CELL * k
    d.rectangle([o, o, o + N * c - 1, o + N * c - 1], fill=(226, 205, 165))
    for row in range(N):
        for col in range(N):
            r = c * (.5 if levels[row, col] == 0 else .46)
            mx, my = o + (col + .5) * c, o + (row + .5) * c
            if levels[row, col] == 0:
                d.rectangle([mx - c / 2, my - c / 2, mx + c / 2 - 1, my + c / 2 - 1], fill=INK)
            else:
                d.ellipse([mx - r, my - r, mx + r, my + r], fill=PALETTE[levels[row, col]])
    out = out.resize((side, side), Image.LANCZOS).convert("RGBA")
    # Stepped corners, as on old icons.
    for i, cut in enumerate([3, 2, 1]):
        w, h = cut * CELL, (i + 1) * CELL
        for left in (0, side - w):
            for top in (i * CELL, side - h):
                out.paste((0, 0, 0, 0), (left, top, left + w, top + CELL))
    global LOGO
    LOGO = out
    icon(icon_path)
    out.quantize(64, method=Image.Quantize.FASTOCTREE).save(path, optimize=True)

main(*sys.argv[1:3])
