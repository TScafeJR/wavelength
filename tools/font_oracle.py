#!/usr/bin/env python3
"""Generate the expectations that tests/font_oracle.rs checks sfnt.rs and
shape.rs against. HarfBuzz is the reference for shaping, advances and
outlines; fontTools is the reference for unrounded advances.

Setup (once):
    python3 -m venv /tmp/font-oracle && /tmp/font-oracle/bin/pip install fonttools brotli uharfbuzz

The committed fixture (a sample of the corpus):
    python tools/font_oracle.py PAGE.html > tests/data/font_oracle.txt

Everything (every string, word, glyph and weight), for a one-off full run:
    python tools/font_oracle.py --full PAGE.html > /tmp/full.txt
    WAVELENGTH_FONT_ORACLE=/tmp/full.txt cargo test --test font_oracle -- --nocapture

Other fonts, instead of the three in tests/data/fonts (repeatable; an
optional #N picks a collection member, and @ lists instances to test):
    python tools/font_oracle.py --full PAGE.html \\
        --font '/System/Library/Fonts/SFNS.ttf@wght=400;wght=700,opsz=17'

PAGE.html is any page whose visible text should be used as the corpus.
The fonts in tests/data/fonts were converted from WOFF2 with
    f = TTFont(path); f.flavor = None; f.save(out)

Line formats (fields separated by tabs):
    C  font  weight:coord,...          normalised wght coordinate, 2.14 fixed
    A  font  instance  advance,...     HarfBuzz advance of every glyph
    U  font  instance  advance,...     fontTools unrounded advance of every glyph
    O  font  instance  glyph  M,x,y,L,x,y,Q,cx,cy,x,y,Z,...
    S  font  instance  features  codepoints(hex),...  glyph:cluster:advance[:dx:dy],...
Values within a field are separated by commas, not spaces, because long runs of
digits with only spaces between look like card numbers to tools that scan for
personal data.
An instance is "-" for the font's defaults or axis settings like "wght=600".
A font is a key of FONTS below, or a path with an optional #N.
"""
import html
import os
import re
import sys

import uharfbuzz as hb
from fontTools.pens.recordingPen import RecordingPen
from fontTools.ttLib import TTFont

FONT_DIR = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "tests", "data", "fonts")
FONTS = {
    "publicsans": ("publicsans-ijwRs572Xtc6ZYQws9YVwnNGfJ7QwOk1.ttf", [100, 400, 500, 600, 700, 900]),
    "syne": ("syne-8vIH7w4qzmVxm2BL9G78HEY.ttf", [400, 500, 600, 700, 800]),
    "dmmono": ("dmmono-aFTU7PB1QTsUX8KYthqQBK6PYK0.ttf", []),
}
# Weights between the named ones, checked for outlines and advances only.
OUTLINE_EXTRA_WEIGHTS = [437, 650]
PAGE_FEATURES = {"tnum": 1, "calt": 1, "rlig": 1}
FEATURE_SETS = [{}, PAGE_FEATURES, {"liga": 0, "kern": 0}]
EXTRA_STRINGS = [
    "AV To. fi ffl Ty",
    "office waffle fjord affine",
    "1/2 3⁄4 12⁄345 ⁄5 7⁄",
    "a b c d e f g h i j k",
    "co‑op re‐do",
    "ąę ñ ü Ångström naïve façade",
    "0123456789 $1,234.56 10:45 (2026)",
    "T. V, W; (A) “Yo” ‘L’ P.O. r.",
    "→ ■ ▲ ▼ 中",
    "12:30 1-2 3+4 x 5",
    "",
    " ",
]
SCALE = 1024


def corpus(path):
    src = open(path, encoding="utf-8").read()
    src = re.sub(r"(?is)<(script|style|svg)\b.*?</\1>", " ", src)
    src = re.sub(r"(?s)<!--.*?-->", " ", src)
    nodes = [re.sub(r"\s+", " ", html.unescape(t)).strip() for t in re.split(r"(?s)<[^>]*>", src)]
    nodes = sorted(set(t for t in nodes if t))
    words = sorted(set(w for t in nodes for w in t.split(" ")))
    return nodes, words


def num(value):
    text = f"{value:.4f}".rstrip("0").rstrip(".")
    return "0" if text in ("-0", "") else text


def label(instance):
    return ",".join(f"{tag}={num(value)}" for tag, value in instance.items()) or "-"


def path_tokens(font, glyph):
    pen = RecordingPen()
    font.draw_glyph_with_pen(glyph, pen)
    tokens = []
    for op, pts in pen.value:
        if op == "moveTo":
            tokens.append(f"M,{num(pts[0][0])},{num(pts[0][1])}")
        elif op == "lineTo":
            tokens.append(f"L,{num(pts[0][0])},{num(pts[0][1])}")
        elif op == "qCurveTo":
            assert len(pts) == 2, pts
            tokens.append("Q," + ",".join(num(v) for p in pts for v in p))
        elif op == "closePath":
            tokens.append("Z")
        else:
            raise SystemExit(f"unexpected pen op {op}")
    return ",".join(tokens)


def emit(out, key, path, index, shaped, outlined, strings, full):
    """Writes every line for one font. `shaped` and `outlined` are the
    instances (axis dicts) to shape text at and to dump outlines at."""
    face = hb.Face(hb.Blob.from_file_path(path), index)
    tt = TTFont(path, fontNumber=index)
    upem = face.upem
    order = tt.getGlyphOrder()
    has_glyf = "glyf" in tt

    for instance in outlined:
        font = hb.Font(face)
        font.set_variations(instance)
        font.scale = (upem, upem)
        advances = [font.get_glyph_h_advance(g) for g in range(face.glyph_count)]
        out.write(f"A\t{key}\t{label(instance)}\t{','.join(map(str, advances))}\n")
        if instance and has_glyf:
            glyphs = tt.getGlyphSet(location=instance)
            unrounded = [num(glyphs[name].width) for name in order]
            out.write(f"U\t{key}\t{label(instance)}\t{','.join(unrounded)}\n")
        if has_glyf:
            for glyph in range(0, face.glyph_count, 1 if full else 12):
                out.write(f"O\t{key}\t{label(instance)}\t{glyph}\t{path_tokens(font, glyph)}\n")

    for position, instance in enumerate(shaped):
        font = hb.Font(face)
        font.set_variations(instance)
        font.scale = (upem * SCALE, upem * SCALE)
        for features in FEATURE_SETS:
            # The sample uses the page's features alone past the first instance.
            if not full and features != PAGE_FEATURES and position != 0:
                continue
            feature_label = ",".join(f"{k}={v}" for k, v in features.items()) or "-"
            for text in strings:
                buf = hb.Buffer()
                buf.add_utf8(text.encode("utf-8"))
                buf.guess_segment_properties()
                buf.direction = "ltr"
                buf.language = "en"
                # Apple's tracking table is out of the engine's scope.
                hb.shape(font, buf, {**features, "trak": 0})
                glyphs = [
                    f"{i.codepoint}:{i.cluster}:{num(p.x_advance / SCALE)}"
                    + (f":{num(p.x_offset / SCALE)}:{num(p.y_offset / SCALE)}" if p.x_offset or p.y_offset else "")
                    for i, p in zip(buf.glyph_infos or [], buf.glyph_positions or [])
                ]
                codes = ",".join(f"{ord(c):x}" for c in text)
                out.write(f"S\t{key}\t{label(instance)}\t{feature_label}\t{codes}\t{','.join(glyphs)}\n")


def normalised_weights(out, key, path):
    face = hb.Face(hb.Blob.from_file_path(path))
    axis = TTFont(path)["fvar"].axes[0]
    font = hb.Font(face)
    pairs = []
    for weight in range(int(axis.minValue) - 5, int(axis.maxValue) + 6):
        for value in (weight, weight + 0.37):
            font.set_variations({"wght": value})
            coord = round(font.get_var_coords_normalized()[0] * 16384)
            pairs.append(f"{num(value)}:{coord}")
    out.write(f"C\t{key}\t{','.join(pairs)}\n")


def main():
    args = sys.argv[1:]
    full = "--full" in args
    extra_fonts = [args[i + 1] for i, a in enumerate(args) if a == "--font"]
    pages = [a for i, a in enumerate(args) if not a.startswith("--") and (i == 0 or args[i - 1] != "--font")]
    nodes, words = corpus(pages[0])
    strings = EXTRA_STRINGS + (nodes + words if full else nodes[::10])
    out = sys.stdout

    for spec in extra_fonts:
        key, _, instances = spec.partition("@")
        path, _, index = key.partition("#")
        parsed = [
            {tag: float(value) for tag, value in (pair.split("=") for pair in part.split(",") if pair)}
            for part in (instances.split(";") if instances else [""])
        ]
        emit(out, key, path, int(index or 0), parsed, parsed, strings, full)
    if extra_fonts:
        return

    for key, (filename, weights) in FONTS.items():
        path = os.path.join(FONT_DIR, filename)
        if weights:
            normalised_weights(out, key, path)
        shaped = [{"wght": w} for w in weights] or [{}]
        outlined = shaped + [{"wght": w} for w in OUTLINE_EXTRA_WEIGHTS if weights]
        emit(out, key, path, 0, shaped, outlined, strings, full)


if __name__ == "__main__":
    main()
