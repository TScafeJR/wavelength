#!/usr/bin/env python3
"""Generate the expectations that tests/autohint_oracle.rs checks
src/autohint.rs against: glyph outlines grid-fitted by FreeType's autohinter
in light mode, which is the mode Chrome draws uninstructed web fonts in.

Setup (once):
    python3 -m venv /tmp/autohint-oracle && /tmp/autohint-oracle/bin/pip install freetype-py

The committed fixture (a sample of glyphs and sizes):
    python tools/autohint_oracle.py > tests/data/autohint_oracle.txt

Every glyph of the three test fonts, at every weight and size:
    python tools/autohint_oracle.py --full > /tmp/full.txt
    WAVELENGTH_AUTOHINT_ORACLE=/tmp/full.txt cargo test --test autohint_oracle -- --nocapture

Line format (fields separated by tabs):
    H  font  instance  size  glyph  x y x y ...
The coordinates are the hinted outline points in 26.6 fixed point pixels, in
glyf order. An instance is "-" for the font's defaults or "wght=600".
"""
import os
import sys

import freetype

HERE = os.path.dirname(os.path.abspath(__file__))
FONT_DIR = os.path.join(HERE, "..", "tests", "data", "fonts")
FONTS = {
    "publicsans": ("publicsans-ijwRs572Xtc6ZYQws9YVwnNGfJ7QwOk1.ttf", [100, 400, 500, 600, 700, 900]),
    "syne": ("syne-8vIH7w4qzmVxm2BL9G78HEY.ttf", [400, 600, 700, 800]),
    "dmmono": ("dmmono-aFTU7PB1QTsUX8KYthqQBK6PYK0.ttf", []),
}
SIZES = [9.6, 9.92, 10.88, 11, 12, 13, 14, 15, 16, 17, 18, 20, 24, 30, 36, 48, 60, 72]
SAMPLE_SIZES = [9.92, 12, 16, 24, 48]
SAMPLE_TEXT = "HFxogapbfj018RSQ&é"
FLAGS = freetype.FT_LOAD_TARGET_LIGHT | freetype.FT_LOAD_FORCE_AUTOHINT | freetype.FT_LOAD_NO_BITMAP


def main():
    full = "--full" in sys.argv[1:]
    for key, (name, weights) in FONTS.items():
        instances = [None] + weights
        if not full:
            instances = instances[:1] + weights[-2:-1]
        for weight in instances:
            face = freetype.Face(os.path.join(FONT_DIR, name))
            if weight is not None:
                face.set_var_design_coords([weight])
            if full:
                glyphs = range(face.num_glyphs)
            else:
                glyphs = sorted({face.get_char_index(c) for c in SAMPLE_TEXT} - {0})
            for size in SIZES if full else SAMPLE_SIZES:
                # Skrifa truncates the size to 26.6, so the oracle does too.
                face.set_char_size(int(size * 64), 0, 72, 72)
                for glyph in glyphs:
                    face.load_glyph(glyph, FLAGS)
                    points = face.glyph.outline.points
                    if not points:
                        continue
                    coords = " ".join(f"{x} {y}" for x, y in points)
                    instance = "-" if weight is None else f"wght={weight}"
                    print(f"H\t{key}\t{instance}\t{size}\t{glyph}\t{coords}")


if __name__ == "__main__":
    main()
