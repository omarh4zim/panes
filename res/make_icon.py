"""Build res/icon.ico from the SVG logos (run from the repository root).

Renders web/logo.svg (and res/logo-small.svg for the small sizes) with
headless Microsoft Edge, then packs the PNGs into one .ico file.

    python res/make_icon.py
"""
import os
import struct
import subprocess
import sys
import tempfile

EDGE = r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe"
SIZES = [16, 20, 24, 32, 40, 48, 64, 128, 256]
SMALL = 24  # this size and below use the simplified mark
ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


def render(svg_path, size, out_png, profile):
    page = os.path.join(os.path.dirname(out_png), f"icon-{size}.html")
    uri = "file:///" + svg_path.replace("\\", "/")
    with open(page, "w", encoding="utf-8") as f:
        f.write(
            "<!doctype html><html><body style='margin:0;background:transparent'>"
            f"<img src='{uri}' width='{size}' height='{size}' style='display:block'>"
            "</body></html>"
        )
    subprocess.run(
        [
            EDGE, "--headless=new", "--disable-gpu", "--hide-scrollbars",
            "--no-first-run", "--no-default-browser-check", "--disable-extensions",
            f"--user-data-dir={profile}-{size}",
            "--virtual-time-budget=1500", "--run-all-compositor-stages-before-draw",
            "--default-background-color=00000000",
            "--force-device-scale-factor=1",
            # Tiny windows can stall headless Edge: render in a normal-size
            # window and crop the icon from its top-left corner.
            "--window-size=512,512",
            f"--screenshot={out_png}",
            "file:///" + page.replace("\\", "/"),
        ],
        check=True,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        timeout=90,
    )


def crop_png(path, size):
    """The screenshot may be larger than the icon: keep the top-left square.
    Pure-Python PNG re-encode (no Pillow)."""
    import zlib

    data = open(path, "rb").read()
    assert data[:8] == b"\x89PNG\r\n\x1a\n", "not a PNG"
    pos, chunks = 8, []
    while pos < len(data):
        n = struct.unpack(">I", data[pos:pos + 4])[0]
        kind = data[pos + 4:pos + 8]
        chunks.append((kind, data[pos + 8:pos + 8 + n]))
        pos += 12 + n
    ihdr = dict(chunks)[b"IHDR"]
    w, h, depth, ctype = struct.unpack(">IIBB", ihdr[:10])
    if (w, h) == (size, size):
        return data
    assert depth == 8 and ctype in (2, 6), f"unexpected PNG format {depth}/{ctype}"
    bpp = 4 if ctype == 6 else 3
    raw = zlib.decompress(b"".join(c for k, c in chunks if k == b"IDAT"))
    stride = w * bpp
    rows, prev, i = [], bytearray(stride), 0
    for _ in range(h):
        f = raw[i]
        line = bytearray(raw[i + 1:i + 1 + stride])
        i += 1 + stride
        for x in range(stride):
            a = line[x - bpp] if x >= bpp else 0
            b = prev[x]
            c = prev[x - bpp] if x >= bpp else 0
            if f == 1:
                line[x] = (line[x] + a) & 255
            elif f == 2:
                line[x] = (line[x] + b) & 255
            elif f == 3:
                line[x] = (line[x] + ((a + b) >> 1)) & 255
            elif f == 4:
                p = a + b - c
                pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
                pr = a if pa <= pb and pa <= pc else (b if pb <= pc else c)
                line[x] = (line[x] + pr) & 255
        rows.append(bytes(line))
        prev = line
    out_rows = b"".join(b"\x00" + r[: size * bpp] for r in rows[:size])

    def chunk(kind, body):
        return struct.pack(">I", len(body)) + kind + body + struct.pack(">I", zlib.crc32(kind + body) & 0xFFFFFFFF)

    hdr = struct.pack(">IIBBBBB", size, size, 8, ctype, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", hdr) + chunk(b"IDAT", zlib.compress(out_rows, 9)) + chunk(b"IEND", b"")


def main():
    big = os.path.join(ROOT, "web", "logo.svg")
    small = os.path.join(ROOT, "res", "logo-small.svg")
    out = os.path.join(ROOT, "res", "icon.ico")
    with tempfile.TemporaryDirectory() as tmp:
        profile = os.path.join(tmp, "edge")
        images = []
        for s in SIZES:
            png = os.path.join(tmp, f"{s}.png")
            render(small if s <= SMALL else big, s, png, profile)
            images.append((s, crop_png(png, s)))
    header = struct.pack("<HHH", 0, 1, len(images))
    offset = 6 + 16 * len(images)
    entries, blobs = b"", b""
    for s, png in images:
        dim = 0 if s >= 256 else s
        entries += struct.pack("<BBBBHHII", dim, dim, 0, 0, 1, 32, len(png), offset)
        blobs += png
        offset += len(png)
    with open(out, "wb") as f:
        f.write(header + entries + blobs)
    print(f"wrote {out}: {', '.join(str(s) for s, _ in images)}")


if __name__ == "__main__":
    sys.exit(main())
