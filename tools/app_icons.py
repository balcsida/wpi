#!/usr/bin/env python3
"""Makes the icons of the apps from assets/logo.svg.

It writes macos/AppIcon.icns and crates/wpi-win32/icon.res. Run it on a Mac
when the logo changed, with rsvg-convert in PATH (`brew install librsvg`), and
commit what it wrote. `--test` checks the script.
"""

import struct
import subprocess
import sys
import tempfile
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
LOGO = ROOT / "assets" / "logo.svg"
ICNS = ROOT / "macos" / "AppIcon.icns"
RES = ROOT / "crates" / "wpi-win32" / "icon.res"

# What Windows 11 shows in title bars, on the taskbar and in Start at a scale
# of 100 to 200 percent. It scales the largest one down for the rest.
WINDOWS_SIZES = (16, 20, 24, 30, 32, 36, 40, 48, 64, 256)

# The shape that macOS apps have had since macOS 11: on a canvas of 1024, a
# square of 824 with rounded corners. macOS does not cut the picture of an
# icns file to it, so the picture has it. The colours are the background of
# the logo on macOS, top to bottom.
MACOS_BODY, MACOS_RADIUS = 824, 185.4
MACOS_BACK = ("#26374A", "#111922")
# How much of the body's width the canvas of the logo takes.
MACOS_LOGO = 0.73


def macos_svg(logo: str) -> str:
    """The logo on its background, in the shape of a macOS icon."""
    inner = logo[logo.index(">", logo.index("<svg")) + 1 : logo.rindex("</svg>")]
    edge = (1024 - MACOS_BODY) / 2
    size = MACOS_BODY * MACOS_LOGO
    at = (1024 - size) / 2
    return (
        '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1024 1024">'
        '<linearGradient id="back" x1="0" y1="0" x2="0" y2="1">'
        f'<stop offset="0" stop-color="{MACOS_BACK[0]}"/><stop offset="1" stop-color="{MACOS_BACK[1]}"/>'
        "</linearGradient>"
        f'<rect x="{edge}" y="{edge}" width="{MACOS_BODY}" height="{MACOS_BODY}" rx="{MACOS_RADIUS}" fill="url(#back)"/>'
        f'<svg x="{at}" y="{at}" width="{size}" height="{size}" viewBox="0 0 1024 1024">{inner}</svg>'
        "</svg>"
    )


def render(svg: str, size: int) -> bytes:
    """The picture as a PNG file of that many pixels."""
    done = subprocess.run(
        ["rsvg-convert", "-w", str(size), "-h", str(size)], input=svg.encode(), capture_output=True, check=True
    )
    return done.stdout


def pixels(png: bytes) -> tuple[int, int, list[bytes]]:
    """The rows of a PNG file with 8 bits of red, green, blue and alpha, which is what rsvg-convert writes."""
    at, packed, width, height = 8, b"", 0, 0
    while at < len(png):
        length, kind = struct.unpack(">I4s", png[at : at + 8])
        data = png[at + 8 : at + 8 + length]
        at += 12 + length
        if kind == b"IHDR":
            width, height, depth, colour, _, _, interlace = struct.unpack(">IIBBBBB", data)
            if (depth, colour, interlace) != (8, 6, 0):
                raise ValueError("not a plain RGBA picture")
        elif kind == b"IDAT":
            packed += data
    raw, step, line = zlib.decompress(packed), width * 4, bytearray(width * 4)
    rows = []
    for y in range(height):
        start = y * (step + 1)
        kind, before, line = raw[start], line, bytearray(raw[start + 1 : start + 1 + step])
        for x in range(step):
            left = line[x - 4] if x >= 4 else 0
            up, corner = before[x], before[x - 4] if x >= 4 else 0
            if kind == 1:
                add = left
            elif kind == 2:
                add = up
            elif kind == 3:
                add = (left + up) // 2
            elif kind == 4:
                guess = left + up - corner
                near = (abs(guess - left), abs(guess - up), abs(guess - corner))
                add = (left, up, corner)[near.index(min(near))]
            else:
                add = 0
            line[x] = (line[x] + add) & 255
        rows.append(bytes(line))
    return width, height, rows


def bitmap(png: bytes) -> bytes:
    """The picture the way an icon holds it below 256 pixels: a bitmap from the bottom up, then a mask of one bit."""
    width, height, rows = pixels(png)
    colour, mask = b"", b""
    for row in reversed(rows):
        colour += b"".join(bytes((row[x + 2], row[x + 1], row[x], row[x + 3])) for x in range(0, width * 4, 4))
        bits = bytearray((width + 31) // 32 * 4)
        for x in range(width):
            if row[x * 4 + 3] == 0:
                bits[x // 8] |= 0x80 >> (x % 8)
        mask += bytes(bits)
    return struct.pack("<IiiHHIIiiII", 40, width, height * 2, 1, 32, 0, len(colour) + len(mask), 0, 0, 0, 0) + colour + mask


def resource(kind: int, name: int, data: bytes, flags: int, language: int = 0x0409) -> bytes:
    """One entry of a .res file, with numbers for its type and its name."""
    head = struct.pack("<IIHHHHIHHII", len(data), 32, 0xFFFF, kind, 0xFFFF, name, 0, flags, language, 0, 0)
    return head + data + b"\0" * (-len(data) % 4)


def res(images: dict[int, bytes]) -> bytes:
    """A compiled resource file with one icon, number 1, in the given sizes. The linker of MSVC takes it as it is."""
    out, group = resource(0, 0, b"", 0, 0), b""
    for number, (size, data) in enumerate(sorted(images.items()), start=1):
        out += resource(3, number, data, 0x1010)  # RT_ICON
        group += struct.pack("<BBBBHHIH", size % 256, size % 256, 0, 0, 1, 32, len(data), number)
    group = struct.pack("<HHH", 0, 1, len(images)) + group
    return out + resource(14, 1, group, 0x1030)  # RT_GROUP_ICON


def icns(svg: str, target: Path) -> None:
    """Writes the macOS icon file with the ten pictures that iconutil asks for."""
    with tempfile.TemporaryDirectory() as folder:
        iconset = Path(folder) / "AppIcon.iconset"
        iconset.mkdir()
        for points in (16, 32, 128, 256, 512):
            (iconset / f"icon_{points}x{points}.png").write_bytes(render(svg, points))
            (iconset / f"icon_{points}x{points}@2x.png").write_bytes(render(svg, points * 2))
        subprocess.run(["iconutil", "-c", "icns", "-o", str(target), str(iconset)], check=True)


def test() -> None:
    def png(width: int, height: int, rows: list[bytes], kind: int) -> bytes:
        def chunk(name: bytes, data: bytes) -> bytes:
            return struct.pack(">I", len(data)) + name + data + struct.pack(">I", zlib.crc32(name + data))

        lines, before = b"", bytes(width * 4)
        for row in rows:
            if kind == 0:
                coded = row
            elif kind == 1:
                coded = bytes((row[x] - (row[x - 4] if x >= 4 else 0)) & 255 for x in range(len(row)))
            else:
                coded = bytes((row[x] - before[x]) & 255 for x in range(len(row)))
            lines, before = lines + bytes([kind]) + coded, row
        head = struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0)
        return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", head) + chunk(b"IDAT", zlib.compress(lines)) + chunk(b"IEND", b"")

    # Two rows of three pixels: red, half green, clear; then blue, white, clear.
    rows = [bytes((255, 0, 0, 255, 0, 255, 0, 128, 0, 0, 0, 0)), bytes((0, 0, 255, 255, 255, 255, 255, 255, 9, 9, 9, 0))]
    for kind in (0, 1, 2):
        assert pixels(png(3, 2, rows, kind)) == (3, 2, rows), kind

    icon = bitmap(png(3, 2, rows, 1))
    assert struct.unpack("<IiiHH", icon[:16]) == (40, 3, 4, 1, 32)
    # From the bottom up, and blue first.
    assert icon[40:52] == bytes((255, 0, 0, 255, 255, 255, 255, 255, 9, 9, 9, 0))
    assert icon[52:64] == bytes((0, 0, 255, 255, 0, 255, 0, 128, 0, 0, 0, 0))
    # The third pixel of both rows is clear.
    assert icon[64:] == bytes((0x20, 0, 0, 0, 0x20, 0, 0, 0))

    file = res({16: b"abcde", 256: b"png"})
    assert file[:32] == bytes.fromhex("00000000 20000000 ffff0000 ffff0000") + bytes(16)
    assert struct.unpack("<IIHHHH", file[32:48]) == (5, 32, 0xFFFF, 3, 0xFFFF, 1)
    assert file[64:72] == b"abcde\0\0\0"
    assert struct.unpack("<IIHHHH", file[72:88]) == (3, 32, 0xFFFF, 3, 0xFFFF, 2)
    group = file[108 + 32 :]
    assert struct.unpack("<IIHHHH", file[108:124]) == (34, 32, 0xFFFF, 14, 0xFFFF, 1)
    assert struct.unpack("<HHH", group[:6]) == (0, 1, 2)
    assert struct.unpack("<BBBBHHIH", group[6:20]) == (16, 16, 0, 0, 1, 32, 5, 1)
    # 256 pixels are written as 0.
    assert struct.unpack("<BBBBHHIH", group[20:34]) == (0, 0, 0, 0, 1, 32, 3, 2)
    assert len(file) % 4 == 0

    picture = macos_svg('<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1024 1024">\n  <g id="tiles"/>\n</svg>\n')
    assert '<g id="tiles"/>' in picture and picture.count("<svg") == 2 and 'x="100.0"' in picture
    print("ok")


def main() -> None:
    if sys.argv[1:] == ["--test"]:
        test()
        return
    logo = LOGO.read_text()
    icns(macos_svg(logo), ICNS)
    images = {size: render(logo, size) for size in WINDOWS_SIZES}
    RES.write_bytes(res({size: data if size == 256 else bitmap(data) for size, data in images.items()}))
    for file in (ICNS, RES):
        print(f"{file.relative_to(ROOT)}: {file.stat().st_size} bytes")


if __name__ == "__main__":
    main()
