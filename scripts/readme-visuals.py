"""Draw the README images. Needs fontTools and Adwaita Mono (OFL).

    python3 scripts/readme-visuals.py [font-dir]

Text becomes outlines, so the images look the same on every machine. The holes
in the banner are real holes: the page behind the image shows through them.
"""
import json
import sys
from pathlib import Path

from fontTools.pens.svgPathPen import SVGPathPen
from fontTools.pens.transformPen import TransformPen
from fontTools.ttLib import TTFont

ROOT = Path(__file__).resolve().parent.parent
FONTS = Path(sys.argv[1] if len(sys.argv) > 1 else "/usr/share/fonts/Adwaita")
RED, INK = "#ff4f36", "#190402"
FACE = {w: TTFont(FONTS / f"AdwaitaMono-{w}.ttf") for w in ("Regular", "Bold")}


def width(text, size, face="Bold"):
    f = FACE[face]
    return sum(f["hmtx"][f.getBestCmap()[ord(c)]][0] for c in text) * size / f["head"].unitsPerEm


def text(x, y, s, size, face="Bold", fill=INK):
    f = FACE[face]
    glyphs, cmap, k = f.getGlyphSet(), f.getBestCmap(), size / f["head"].unitsPerEm
    pen = SVGPathPen(glyphs, ntos=lambda v: f"{v:.1f}".rstrip("0").rstrip("."))
    for c in s:
        name = cmap[ord(c)]
        glyphs[name].draw(TransformPen(pen, (k, 0, 0, -k, x, y)))
        x += f["hmtx"][name][0] * k
    return f'<path fill="{fill}" d="{pen.getCommands()}"/>'


def fit(x, y, s, target):
    return text(x, y, s, target / width(s, 1))


def svg(name, w, h, title, desc, body):
    out = ROOT / "docs/assets" / name
    out.write_text(
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w} {h}" width="{w}" height="{h}" '
        f'role="img" aria-labelledby="t d"><title id="t">{title}</title><desc id="d">{desc}</desc>\n'
        + "\n".join(body) + "\n</svg>\n")


def banner():
    W, H, L = 1200, 610, 36
    # Ground with two openings where the path and the token were.
    p1, p2, R = L + width("imported from ", 44), L + width("Authorization: Bearer ", 44), W - L
    ground = (f"M0 0H{W}V{H}H0ZM{p1:.0f} 318V384H{R}V318Z"
              f"M{p2:.0f} 402V468H{R}V402Z")
    svg("banner.svg", W, H, "faultvet",
        "A Node.js crash log. The error code and package name are huge. "
        "The local path and the token are cut out of the picture. "
        "Looks up the error, not the log. Strips paths and secrets first.",
        [f'<path fill="{RED}" fill-rule="evenodd" d="{ground}"/>',
         text(L, 50, "node:internal/modules/run_main:123", 26, "Regular"),
         text(L, 84, "    triggerUncaughtException(", 26, "Regular"),
         fit(L, 188, "ERR_MODULE_NOT_FOUND", W - 2 * L),
         fit(L, 284, "Cannot find package 'zod'", W - 2 * L),
         text(L, 366, "imported from", 44, "Regular"),
         text(p1 + 20, 365, "local path removed", 40, fill=RED),
         text(L, 450, "Authorization: Bearer", 44, "Regular"),
         text(p2 + 20, 449, "token removed", 40, fill=RED),
         text(L, 566, "faultvet", 72),
         text(430, 535, "Looks up the error, not the log.", 37),
         text(430, 580, "Strips paths and secrets first.", 37)])


def chart():
    """Two counts per input, for the one model that saw all three inputs."""
    runs = json.loads(next((ROOT / "bench/repro").glob("results-all-claude-haiku*.json")).read_text())
    rows = [("raw", "Full log"), ("scrub", "Scrubbed log"), ("allow", "Error lines only")]
    W, H, L, X1, X2, U = 1200, 480, 36, 420, 810, 10
    b = [text(L, 62, "Can a model rebuild 23 crashes from the log?", 42),
         text(X1, 138, "Crashes rebuilt", 30), text(X2, 138, "Logs leaking a secret", 28)]
    said = []
    for n, (mode, label) in enumerate(rows):
        y, run = 166 + n * 100, [r for r in runs if r["mode"] == mode]
        ok, leak = sum(r["ok"] for r in run), sum(bool(r.get("leaked_sent")) for r in run)
        said.append(f"{label}: {ok} of {len(run)} crashes rebuilt, a planted fake secret sent in {leak}.")
        b.append(text(L, y + 50, label, 36, "Bold" if mode == "allow" else "Regular"))
        for x, v in ((X1, ok), (X2, leak)):
            b.append(f'<rect x="{x + 1.5}" y="{y + 1.5}" width="{len(run) * U - 3}" height="69" fill="none" stroke="{INK}" stroke-width="3"/>')
            if v:
                b.append(f'<rect x="{x}" y="{y}" width="{v * U}" height="72" fill="{INK}"/>')
            b.append(text(x + len(run) * U + 14, y + 50, f"{v}/{len(run)}", 34))
    svg("repro.svg", W, H, "Rebuilding 23 crashes with Claude Haiku 5.5", " ".join(said),
        [f'<rect width="{W}" height="{H}" fill="{RED}"/>'] + b)


banner()
chart()
