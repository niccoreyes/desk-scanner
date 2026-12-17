#!/usr/bin/env python3
"""Generate the deterministic OCR fixture (synthetic text only).

Writes ocr_text.png: a white portrait page with large, legible black text.
The same lines are asserted by tests/ocr.rs via pdftotext. No real scans,
no private data. Re-running produces a byte-identical PNG.

Layout (1200x1600, top-origin image coordinates):
  line 1  "Invoice Number 12345"          y ~ 180
  line 2  "Jose Garcia paid the total"    y ~ 310   (accents: José García)
  line 3  "Amount 250 dollars due Friday" y ~ 440
  line 4  vertical "Vertical Text 42"     right margin, reading bottom-to-top
"""

from PIL import Image, ImageDraw, ImageFont
import pathlib

OUT = pathlib.Path(__file__).parent
W, H = 1200, 1600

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


def main():
    img = Image.new("RGB", (W, H), (255, 255, 255))
    d = ImageDraw.Draw(img)
    font = load_font(72)
    small = load_font(56)

    d.text((90, 150), "Invoice Number 12345", fill=(15, 15, 15), font=font)
    d.text((90, 280), "José García paid the total", fill=(15, 15, 15), font=font)
    d.text((90, 410), "Amount 250 dollars due Friday", fill=(15, 15, 15), font=small)

    # Vertical text along the right margin, reading bottom-to-top.
    vimg = Image.new("RGB", (900, 120), (255, 255, 255))
    vd = ImageDraw.Draw(vimg)
    vd.text((30, 20), "Vertical Text 42", fill=(15, 15, 15), font=small)
    vrot = vimg.rotate(90, expand=True)  # 120 x 900, reads bottom-to-top
    img.paste(vrot, (W - 150, 650))

    # Thin border so the page is not a featureless void for Vision.
    d.rectangle([20, 20, W - 20, H - 20], outline=(180, 180, 180), width=3)

    path = OUT / "ocr_text.png"
    img.save(path)
    print(f"wrote {path}")


if __name__ == "__main__":
    main()
