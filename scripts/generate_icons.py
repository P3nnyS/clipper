"""Generates anti-aliased Clipper brand and system tray icons (pure Python stdlib).

Produces:
  - src-tauri/icons/icon.png (512x512)
  - src-tauri/icons/128x128@2x.png (256x256)
  - src-tauri/icons/128x128.png (128x128)
  - src-tauri/icons/32x32.png (32x32)
  - src-tauri/icons/icon.ico (multi-size: 16, 24, 32, 48, 64, 128, 256)
  - src-tauri/icons/tray-active.png (32x32 with crimson recording badge)
  - src-tauri/icons/tray-paused.png (32x32 with amber pause badge)
"""

from __future__ import annotations

import math
import struct
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
ICONS_DIR = ROOT / "src-tauri" / "icons"


def clamp01(value: float) -> float:
    return 0.0 if value < 0.0 else (1.0 if value > 1.0 else value)


def mix(a: float, b: float, t: float) -> float:
    return a + (b - a) * t


def blend(
    dst: tuple[float, float, float, float],
    src: tuple[float, float, float, float],
) -> tuple[float, float, float, float]:
    sr, sg, sb, sa = src
    dr, dg, db, da = dst
    out_a = sa + da * (1.0 - sa)
    if out_a <= 1e-6:
        return (0.0, 0.0, 0.0, 0.0)
    out_r = (sr * sa + dr * da * (1.0 - sa)) / out_a
    out_g = (sg * sa + dg * da * (1.0 - sa)) / out_a
    out_b = (sb * sa + db * da * (1.0 - sa)) / out_a
    return (out_r, out_g, out_b, out_a)


def sd_rounded_box(px: float, py: float, hx: float, hy: float, r: float) -> float:
    qx = abs(px) - hx + r
    qy = abs(py) - hy + r
    outside = math.hypot(max(qx, 0.0), max(qy, 0.0))
    inside = min(max(qx, qy), 0.0)
    return outside + inside - r


def sd_segment(px: float, py: float, ax: float, ay: float, bx: float, by: float) -> float:
    pax, pay = px - ax, py - ay
    bax, bay = bx - ax, by - ay
    denom = bax * bax + bay * bay
    h = 0.0 if denom == 0.0 else clamp01((pax * bax + pay * bay) / denom)
    return math.hypot(pax - bax * h, pay - bay * h)


def sd_triangle(
    px: float,
    py: float,
    ax: float,
    ay: float,
    bx: float,
    by: float,
    cx: float,
    cy: float,
) -> float:
    e0x, e0y = bx - ax, by - ay
    e1x, e1y = cx - bx, cy - by
    e2x, e2y = ax - cx, ay - cy
    v0x, v0y = px - ax, py - ay
    v1x, v1y = px - bx, py - by
    v2x, v2y = px - cx, py - cy

    def proj(vx: float, vy: float, ex: float, ey: float) -> tuple[float, float]:
        t = clamp01((vx * ex + vy * ey) / (ex * ex + ey * ey))
        return vx - ex * t, vy - ey * t

    p0x, p0y = proj(v0x, v0y, e0x, e0y)
    p1x, p1y = proj(v1x, v1y, e1x, e1y)
    p2x, p2y = proj(v2x, v2y, e2x, e2y)

    s = 1.0 if (e0x * e2y - e0y * e2x) >= 0.0 else -1.0
    d0 = (p0x * p0x + p0y * p0y, s * (v0x * e0y - v0y * e0x))
    d1 = (p1x * p1x + p1y * p1y, s * (v1x * e1y - v1y * e1x))
    d2 = (p2x * p2x + p2y * p2y, s * (v2x * e2y - v2y * e2x))
    min_d2 = min(d0[0], d1[0], d2[0])
    min_side = min(d0[1], d1[1], d2[1])
    return -math.sqrt(min_d2) if min_side >= 0.0 else math.sqrt(min_d2)


def smoothstep_edge(dist: float, aa: float) -> float:
    return clamp01(0.5 - dist / aa)


def sample_icon(u: float, v: float, badge: str | None, aa: float) -> tuple[float, float, float, float]:
    # Normalized coordinate space centered at (0, 0), spanning [-1, 1]
    px = u * 2.0 - 1.0
    py = v * 2.0 - 1.0

    col = (0.0, 0.0, 0.0, 0.0)

    # Outer rounded squircle container
    base_d = sd_rounded_box(px, py, 0.88, 0.88, 0.34)
    base_a = smoothstep_edge(base_d, aa)
    if base_a > 0.0:
        grad = clamp01((py + 0.9) / 1.8)
        glow = math.exp(-((px + 0.32) ** 2 + (py + 0.38) ** 2) * 2.3)
        bg_r = mix(24.0, 12.0, grad) + glow * 34.0
        bg_g = mix(27.0, 14.0, grad) + glow * 22.0
        bg_b = mix(35.0, 19.0, grad) + glow * 6.0
        col = blend(col, (min(bg_r, 255.0) / 255.0, min(bg_g, 255.0) / 255.0, min(bg_b, 255.0) / 255.0, base_a))

        # Subtle metallic rim border
        rim_d = abs(base_d + 0.025) - 0.022
        rim_a = smoothstep_edge(rim_d, aa) * base_a
        if rim_a > 0.0:
            rim_t = clamp01(1.0 - (px + py + 1.2) / 2.2)
            rr = mix(0.22, 0.96, rim_t * 0.52)
            rg = mix(0.25, 0.67, rim_t * 0.52)
            rb = mix(0.32, 0.16, rim_t * 0.35)
            col = blend(col, (rr, rg, rb, rim_a * 0.72))

    # Golden viewfinder corners (represents "clip anywhere" frame)
    arm_len = 0.24
    offset = 0.52
    stroke = 0.058
    corners = [
        ((-offset, -offset + arm_len), (-offset, -offset), (-offset + arm_len, -offset)),
        ((offset - arm_len, -offset), (offset, -offset), (offset, -offset + arm_len)),
        ((-offset, offset - arm_len), (-offset, offset), (-offset + arm_len, offset)),
        ((offset - arm_len, offset), (offset, offset), (offset, offset - arm_len)),
    ]
    min_corner_d = 10.0
    for (ax, ay), (bx, by), (cx, cy) in corners:
        min_corner_d = min(
            min_corner_d,
            sd_segment(px, py, ax, ay, bx, by) - stroke,
            sd_segment(px, py, bx, by, cx, cy) - stroke,
        )
    corner_a = smoothstep_edge(min_corner_d, aa)
    if corner_a > 0.0:
        gt = clamp01((px - py + 1.4) / 2.8)
        cr = mix(0.95, 1.0, gt)
        cg = mix(0.58, 0.78, gt)
        cb = mix(0.11, 0.24, gt)
        col = blend(col, (cr, cg, cb, corner_a))

    # Center crisp play / clip glyph
    tri_d = sd_triangle(px, py, -0.17, -0.25, -0.17, 0.25, 0.27, 0.0) - 0.045
    tri_a = smoothstep_edge(tri_d, aa)
    if tri_a > 0.0:
        # Subtle warm white-to-gold gradient inside play mark
        pt = clamp01((py + 0.3) / 0.6)
        pr = 1.0
        pg = mix(0.97, 0.87, pt)
        pb = mix(0.92, 0.68, pt)
        col = blend(col, (pr, pg, pb, tri_a))

    # Diagonal subtle "cut" accent notch at top-right of triangle for Clipper identity
    slash_d = sd_segment(px, py, -0.05, 0.20, 0.22, -0.19) - 0.018
    if tri_a > 0.0:
        cut_a = smoothstep_edge(slash_d, aa)
        if cut_a > 0.0:
            col = blend(col, (0.08, 0.09, 0.12, cut_a * tri_a * 0.45))

    # Tray status badge in bottom-right corner
    if badge is not None:
        bx, by = 0.56, 0.56
        ring_d = math.hypot(px - bx, py - by) - 0.40
        ring_a = smoothstep_edge(ring_d, aa)
        if ring_a > 0.0:
            col = blend(col, (0.045, 0.052, 0.068, ring_a))

        if badge == "active":
            dot_d = math.hypot(px - bx, py - by) - 0.27
            dot_a = smoothstep_edge(dot_d, aa)
            if dot_a > 0.0:
                col = blend(col, (1.0, 0.27, 0.34, dot_a))
            # Crisp tiny specular highlight
            spec_d = math.hypot(px - (bx - 0.08), py - (by - 0.08)) - 0.075
            spec_a = smoothstep_edge(spec_d, aa)
            if spec_a > 0.0:
                col = blend(col, (1.0, 0.72, 0.75, spec_a * 0.55))
        elif badge == "paused":
            dot_d = math.hypot(px - bx, py - by) - 0.27
            dot_a = smoothstep_edge(dot_d, aa)
            if dot_a > 0.0:
                col = blend(col, (0.96, 0.65, 0.14, dot_a))
            bar1 = sd_rounded_box(px - (bx - 0.09), py - by, 0.045, 0.125, 0.02)
            bar2 = sd_rounded_box(px - (bx + 0.09), py - by, 0.045, 0.125, 0.02)
            bars_a = smoothstep_edge(min(bar1, bar2), aa)
            if bars_a > 0.0:
                col = blend(col, (0.06, 0.07, 0.09, bars_a))

    return col


def render_rgba(size: int, badge: str | None = None, supersample: int = 2) -> bytes:
    buf = bytearray(size * size * 4)
    aa = 2.0 / float(size)
    inv_ss = 1.0 / float(supersample)
    ss_count = float(supersample * supersample)

    idx = 0
    for y in range(size):
        for x in range(size):
            ar = ag = ab = aa_acc = 0.0
            for sy in range(supersample):
                v = (y + (sy + 0.5) * inv_ss) / float(size)
                for sx in range(supersample):
                    u = (x + (sx + 0.5) * inv_ss) / float(size)
                    r, g, b, a = sample_icon(u, v, badge, aa)
                    ar += r * a
                    ag += g * a
                    ab += b * a
                    aa_acc += a
            out_a = aa_acc / ss_count
            if out_a > 1e-6:
                out_r = ar / aa_acc
                out_g = ag / aa_acc
                out_b = ab / aa_acc
            else:
                out_r = out_g = out_b = 0.0
            buf[idx] = int(clamp01(out_r) * 255.0 + 0.5)
            buf[idx + 1] = int(clamp01(out_g) * 255.0 + 0.5)
            buf[idx + 2] = int(clamp01(out_b) * 255.0 + 0.5)
            buf[idx + 3] = int(clamp01(out_a) * 255.0 + 0.5)
            idx += 4
    return bytes(buf)


def png_chunk(chunk_type: bytes, data: bytes) -> bytes:
    crc = zlib.crc32(chunk_type + data) & 0xFFFFFFFF
    return struct.pack(">I", len(data)) + chunk_type + data + struct.pack(">I", crc)


def encode_png(size: int, rgba: bytes) -> bytes:
    raw = bytearray()
    stride = size * 4
    for y in range(size):
        raw.append(0)  # Filter type 0 (None)
        raw.extend(rgba[y * stride : (y + 1) * stride])
    ihdr = struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0)
    idat = zlib.compress(bytes(raw), level=9)
    return (
        b"\x89PNG\r\n\x1a\n"
        + png_chunk(b"IHDR", ihdr)
        + png_chunk(b"IDAT", idat)
        + png_chunk(b"IEND", b"")
    )


def encode_ico(images: list[tuple[int, bytes]]) -> bytes:
    # ICO header: reserved(2), type=1(2), count(2)
    header = struct.pack("<HHH", 0, 1, len(images))
    entries = bytearray()
    offset = 6 + 16 * len(images)
    blobs = bytearray()
    for size, png_bytes in images:
        dim = 0 if size >= 256 else size
        entries.extend(
            struct.pack(
                "<BBBBHHII",
                dim,
                dim,
                0,
                0,
                1,
                32,
                len(png_bytes),
                offset,
            )
        )
        blobs.extend(png_bytes)
        offset += len(png_bytes)
    return header + bytes(entries) + bytes(blobs)


def main() -> None:
    ICONS_DIR.mkdir(parents=True, exist_ok=True)

    icon_png_cache: dict[int, bytes] = {}
    for size in (16, 24, 32, 48, 64, 128, 256):
        ss = 3 if size <= 48 else 2
        icon_png_cache[size] = encode_png(size, render_rgba(size, badge=None, supersample=ss))

    # Master 512px icon
    (ICONS_DIR / "icon.png").write_bytes(
        encode_png(512, render_rgba(512, badge=None, supersample=2))
    )
    (ICONS_DIR / "128x128@2x.png").write_bytes(icon_png_cache[256])
    (ICONS_DIR / "128x128.png").write_bytes(icon_png_cache[128])
    (ICONS_DIR / "32x32.png").write_bytes(icon_png_cache[32])

    ico_bytes = encode_ico([(s, icon_png_cache[s]) for s in (16, 24, 32, 48, 64, 128, 256)])
    (ICONS_DIR / "icon.ico").write_bytes(ico_bytes)

    # Distinct system tray status icons
    (ICONS_DIR / "tray-active.png").write_bytes(
        encode_png(32, render_rgba(32, badge="active", supersample=4))
    )
    (ICONS_DIR / "tray-paused.png").write_bytes(
        encode_png(32, render_rgba(32, badge="paused", supersample=4))
    )
    print(f"Generated icons in {ICONS_DIR}")


if __name__ == "__main__":
    main()
