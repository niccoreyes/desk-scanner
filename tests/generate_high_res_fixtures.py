#!/usr/bin/env python3
"""Generate deterministic synthetic high-resolution fixtures for
tests/high_resolution.rs. Everything here is synthetic -- no real scans,
no private data. Re-running produces byte-identical files.

Fixtures (tests/fixtures/highres/):
  text_6000x4000.png    -- 6000x4000 white page: saturated corner markers,
                           large legible text lines ("Invoice Number 12345",
                           "Amount 250 dollars due Friday"). Import must
                           preserve 6000x4000 end-to-end (process -> JPEG
                           -> PDF), Vision/OCR must still work.
  exif6_4000x6000.jpg   -- stored 4000x6000 JPEG with EXIF orientation 6
                           (rotate 90 CW to display -> 6000x4000). Corner
                           markers drawn in stored orientation so the
                           displayed TL/TR/BR/BL colours prove the EXIF
                           transform ran: stored TL red -> display TR,
                           TR green -> BR, BR blue -> BL, BL orange -> TL.
  desk_6000x4000.png    -- 6000x4000 desk scene (dark desk, perspective
                           paper sheet, corner markers, text-like bars),
                           the 1600x1200 desk_page1 fixture scaled up.
                           Vision document detection must fire on it and
                           the crop must stay full-resolution.
  oversize_10000x4000.jpg -- 10000x4000 JPEG, above the 8192 safety cap:
                           import must come back at exactly 8192 on the
                           long side, never upscaled.
"""

from PIL import Image, ImageDraw, ImageFont, ImageOps
import pathlib

OUT = pathlib.Path(__file__).parent / "fixtures" / "highres"

RED = (220, 30, 30)
GREEN = (20, 180, 60)
BLUE = (30, 60, 220)
ORANGE = (240, 140, 10)
DARK = (40, 42, 52)
PAPER = (250, 250, 248)
GREY = (120, 124, 132)
DESK = (62, 58, 66)

FONT_PATHS = [
    "/System/Library/Fonts/Supplemental/Times New Roman.ttf",
    "/System/Library/Fonts/Supplemental/Georgia.ttf",
]


def load_font(size):
    for p in FONT_PATHS:
        try:
            return ImageFont.truetype(p, size)
        except OSError:
            continue
    return ImageFont.load_default(size=size)


def corner_markers(draw, w, h, inset, s):
    """Saturated marker squares just inside each corner: TL red, TR green,
    BR blue, BL orange (in the image's own orientation)."""
    draw.rectangle([inset, inset, inset + s, inset + s], fill=RED)
    draw.rectangle([w - inset - s, inset, w - inset, inset + s], fill=GREEN)
    draw.rectangle([w - inset - s, h - inset - s, w - inset, h - inset], fill=BLUE)
    draw.rectangle([inset, h - inset - s, inset + s, h - inset], fill=ORANGE)


def text_page():
    """6000x4000 white page: corner markers + legible text lines."""
    w, h = 6000, 4000
    img = Image.new("RGB", (w, h), (255, 255, 255))
    d = ImageDraw.Draw(img)
    corner_markers(d, w, h, inset=120, s=420)
    # Fine detail probe: alternating black/white columns near the bottom.
    # At full resolution these are crisp 30px stripes; a downscale to the
    # old 5000 cap (or worse) would visibly blur them in the PDF render.
    for i, x in enumerate(range(600, 5400, 60)):
        if i % 2 == 0:
            d.rectangle([x, 3600, x + 60, 3750], fill=(10, 10, 10))
    font = load_font(300)
    small = load_font(240)
    d.text((450, 700), "Invoice Number 12345", fill=(15, 15, 15), font=font)
    d.text((450, 1150), "Amount 250 dollars due Friday", fill=(15, 15, 15), font=small)
    # Small registration tick near the top-left, deliberately NOT a page
    # border: a full-frame rectangle reads as a document edge and Vision
    # auto-crops it in Page::new, which would hide the very preservation
    # this fixture exists to prove.
    d.rectangle([300, 300, 520, 312], fill=(150, 150, 150))
    return img


def exif_page():
    """Stored 4000x6000 portrait JPEG, EXIF orientation 6.

    Displayed (after EXIF rotation) it is 6000x4000 landscape. Markers are
    drawn in stored orientation: TL red, TR green, BR blue, BL orange.
    After the 90-degree CW display rotation they land at TR, BR, BL, TL
    respectively -- so a correct import shows TL orange, TR red,
    BR green, BL blue.
    """
    w, h = 4000, 6000
    img = Image.new("RGB", (w, h), (255, 255, 255))
    d = ImageDraw.Draw(img)
    corner_markers(d, w, h, inset=100, s=340)
    d.rectangle([80, 80, w - 80, h - 80], outline=(180, 180, 180), width=8)
    return img


def desk_page():
    """6000x4000 desk scene: dark desk, perspective paper sheet."""
    w, h = 6000, 4000
    s = 3.75  # desk_page1.png is 1600x1200
    img = Image.new("RGB", (w, h), DESK)
    d = ImageDraw.Draw(img)
    for y in range(0, h, int(150 * s)):
        d.line([0, y, w, y], fill=(52, 49, 56), width=int(3 * s))
    paper = [(int(x * s), int(y * s)) for x, y in
             [(280, 150), (1340, 105), (1400, 1040), (210, 1095)]]
    d.polygon(paper, fill=PAPER)
    d.line(paper + [paper[0]], fill=(200, 200, 205), width=int(4 * s))
    (x0, y0), (x1, y1), (x2, y2), (x3, y3) = paper
    m = int(64 * s)
    d.rectangle([x0 + int(26 * s), y0 + int(22 * s),
                 x0 + int(26 * s) + m, y0 + int(22 * s) + m], fill=RED)
    d.rectangle([x1 - int(26 * s) - m, y1 + int(20 * s),
                 x1 - int(26 * s), y1 + int(20 * s) + m], fill=GREEN)
    d.rectangle([x2 - int(24 * s) - m, y2 - int(22 * s) - m,
                 x2 - int(24 * s), y2 - int(22 * s)], fill=BLUE)
    d.rectangle([x3 + int(28 * s), y3 - int(20 * s) - m,
                 x3 + int(28 * s) + m, y3 - int(20 * s)], fill=ORANGE)
    d.rectangle([int(430 * s), int(240 * s), int(1150 * s), int(292 * s)], fill=DARK)
    y = int(350 * s)
    for width in (880, 960, 760, 940, 700, 920, 840):
        d.rectangle([int(400 * s), y, int(400 * s) + int(width * s), y + int(22 * s)],
                    fill=GREY)
        y += int(58 * s)
    return img


def oversize():
    """10000x4000 flat blocks: above the 8192 safety cap.

    No border: a page outline would make Vision auto-crop in Page::new
    and the embedded raster would no longer show the import cap.
    """
    w, h = 10000, 4000
    img = Image.new("RGB", (w, h), (255, 255, 255))
    d = ImageDraw.Draw(img)
    d.rectangle([200, 200, 4800, 3800], fill=RED)
    d.rectangle([5200, 200, 9800, 3800], fill=BLUE)
    return img


def main():
    OUT.mkdir(parents=True, exist_ok=True)

    p = OUT / "text_6000x4000.png"
    text_page().save(p)
    print(f"wrote {p} ({p.stat().st_size} bytes)")

    p = OUT / "exif6_4000x6000.jpg"
    exif = Image.Exif()
    exif[274] = 6  # Orientation: rotate 90 CW to display
    exif_page().save(p, exif=exif.tobytes(), quality=92)
    print(f"wrote {p} ({p.stat().st_size} bytes)")

    p = OUT / "desk_6000x4000.png"
    desk_page().save(p)
    print(f"wrote {p} ({p.stat().st_size} bytes)")

    p = OUT / "oversize_10000x4000.jpg"
    oversize().save(p, quality=88)
    print(f"wrote {p} ({p.stat().st_size} bytes)")

    # Self-check the EXIF fixture: stored dims vs displayed dims.
    raw = Image.open(OUT / "exif6_4000x6000.jpg")
    shown = ImageOps.exif_transpose(raw)
    assert raw.size == (4000, 6000), raw.size
    assert shown.size == (6000, 4000), shown.size
    print("exif fixture OK: stored", raw.size, "-> displayed", shown.size)


if __name__ == "__main__":
    main()
