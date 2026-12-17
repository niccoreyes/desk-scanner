#!/usr/bin/env python3
"""Generate deterministic synthetic fixtures for the scan-to-PDF integration tests.

Everything here is synthetic -- no private or real-world scans are touched.
Re-running this script always produces byte-identical PNGs.

Fixtures:
  desk_page1.png -- dark desk background with a white sheet of paper drawn in
                    perspective. Inside the paper: four saturated corner
                    markers (red TL, green TR, blue BR, orange BL), a dark
                    title bar and text-like grey bars. Vision's
                    VNDetectDocumentSegmentation should find the sheet.
  portrait.png   -- white portrait page, saturated corner markers + a
                    diagonal colour split. Rotation / grayscale checks.
  landscape.png  -- saturated colour blocks on white, landscape. Page-size
                    and colour checks.
"""

from PIL import Image, ImageDraw

OUT = __import__("pathlib").Path(__file__).parent / "fixtures"

RED = (220, 30, 30)
GREEN = (20, 180, 60)
BLUE = (30, 60, 220)
ORANGE = (240, 140, 10)
DARK = (40, 42, 52)
PAPER = (250, 250, 248)
GREY = (120, 124, 132)
DESK = (62, 58, 66)

MARKERS = [RED, GREEN, BLUE, ORANGE]  # TL, TR, BR, BL


def add_perspective_markers(draw, corners, s=70):
    """Draw one marker square just inside each paper corner."""
    (x0, y0), (x1, y1), (x2, y2), (x3, y3) = corners
    inset = lambda px, py, dx, dy: (px + dx, py + dy)
    tl = inset(x0, y0, 26, 22)
    tr = (x1 - 26 - s, y1 + 20)
    br = (x2 - 24 - s, y2 - 22 - s)
    bl = (x3 + 28, y3 - 20 - s)
    for (x, y), colour in zip([tl, tr, br, bl], MARKERS):
        draw.rectangle([x, y, x + s, y + s], fill=colour)


def desk_page():
    """1600x1200 desk scene: dark background, perspective paper."""
    w, h = 1600, 1200
    img = Image.new("RGB", (w, h), DESK)
    d = ImageDraw.Draw(img)
    # subtle desk planks so the background is not one flat void
    for y in range(0, h, 150):
        d.line([0, y, w, y], fill=(52, 49, 56), width=3)
    # paper in perspective (TL, TR, BR, BL), leaving a desk margin all round
    paper = [(280, 150), (1340, 105), (1400, 1040), (210, 1095)]
    d.polygon(paper, fill=PAPER)
    # inner border of the sheet
    d.line(paper + [paper[0]], fill=(200, 200, 205), width=4)
    add_perspective_markers(d, paper, s=64)
    # title bar + text-like lines inside the paper
    d.rectangle([430, 240, 1150, 292], fill=(38, 40, 48))
    y = 350
    for width in (880, 960, 760, 940, 700, 920, 840):
        d.rectangle([400, y, 400 + width, y + 22], fill=GREY)
        y += 58
    # a small photo-ish block bottom-right of the sheet
    d.rectangle([1080, 790, 1290, 950], fill=(30, 120, 200))
    d.rectangle([1080, 790, 1185, 870], fill=(240, 140, 10))
    return img


def portrait():
    """1200x1600 white page with corner markers and a colour split."""
    w, h = 1200, 1600
    img = Image.new("RGB", (w, h), (255, 255, 255))
    d = ImageDraw.Draw(img)
    s = 150
    d.rectangle([30, 30, 30 + s, 30 + s], fill=RED)
    d.rectangle([w - 30 - s, 30, w - 30, 30 + s], fill=GREEN)
    d.rectangle([w - 30 - s, h - 30 - s, w - 30, h - 30], fill=BLUE)
    d.rectangle([30, h - 30 - s, 30 + s, h - 30], fill=ORANGE)
    # saturated diagonal blocks so grayscale / rotation are unmistakable
    d.polygon([(300, 500), (900, 500), (700, 900), (300, 900)], fill=(200, 40, 160))
    d.polygon([(900, 700), (900, 1100), (500, 1100), (700, 700)], fill=(20, 170, 170))
    return img


def landscape():
    """1600x1200 saturated colour blocks (landscape page)."""
    w, h = 1600, 1200
    img = Image.new("RGB", (w, h), (255, 255, 255))
    d = ImageDraw.Draw(img)
    d.rectangle([40, 40, 520, 560], fill=RED)
    d.rectangle([560, 40, 1560, 560], fill=GREEN)
    d.rectangle([40, 600, 1560, 1160], fill=BLUE)
    return img


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    desk_page().save(OUT / "desk_page1.png")
    portrait().save(OUT / "portrait.png")
    landscape().save(OUT / "landscape.png")
    print(f"wrote {OUT}/desk_page1.png, portrait.png, landscape.png")


if __name__ == "__main__":
    main()
