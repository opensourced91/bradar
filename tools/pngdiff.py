#!/usr/bin/env python3
"""Compare two 8-bit RGB/RGBA, non-interlaced PNGs for screenshots.sh.

Usage: python3 -I tools/pngdiff.py OLD.png NEW.png TOLERANCE

Print the changed-pixel count and largest RGB channel delta. Exit 0 when the dimensions match and
at most TOLERANCE pixels differ, 1 when the content is beyond that tolerance (including a dimension
change), and 2 on bad input. Alpha is ignored: WebKit's screenshots are opaque.

MAX_FILE_BYTES is 16 MiB: the largest current PNG is under 1 MiB, leaving over 16× headroom.
MAX_PIXELS is 10,000,000: the largest current shot is 780×6,690 (5,218,200 pixels), leaving room
for a page almost twice as tall while bounding decoded allocations.
"""

import struct
import sys
import zlib

MAX_FILE_BYTES = 16 * 1024 * 1024
MAX_PIXELS = 10_000_000


class PngError(Exception):
    """A PNG this comparator cannot safely decode."""


def load(path):
    """Decode one bounded PNG into (width, height, bytes-per-pixel, unfiltered rows)."""
    with open(path, "rb") as source:
        data = source.read(MAX_FILE_BYTES + 1)
    if len(data) > MAX_FILE_BYTES:
        raise PngError(f"{path}: larger than {MAX_FILE_BYTES} bytes")
    if not data.startswith(b"\x89PNG\r\n\x1a\n"):
        raise PngError(f"{path}: not a PNG")

    pos, compressed, width = 8, bytearray(), None
    while pos < len(data):
        if len(data) - pos < 12:
            raise PngError(f"{path}: truncated chunk header")
        length, kind = struct.unpack(">I4s", data[pos:pos + 8])
        if length > len(data) - pos - 12:
            raise PngError(f"{path}: truncated {kind!r} chunk")
        body = data[pos + 8:pos + 8 + length]
        if kind == b"IHDR":
            if width is not None or length != 13:
                raise PngError(f"{path}: bad IHDR")
            width, height, depth, colour, compression, filtering, interlace = struct.unpack(
                ">IIBBBBB", body
            )
            if depth != 8 or colour not in (2, 6) or interlace != 0:
                raise PngError(f"{path}: need 8-bit non-interlaced RGB/RGBA")
            if compression != 0 or filtering != 0 or width == 0 or height == 0:
                raise PngError(f"{path}: unsupported PNG format")
            if width * height > MAX_PIXELS:
                raise PngError(f"{path}: more than {MAX_PIXELS} pixels")
            bpp = 3 if colour == 2 else 4
        elif kind == b"IDAT":
            compressed.extend(body)
        elif kind == b"IEND":
            break
        pos += 12 + length
    if width is None or not compressed:
        raise PngError(f"{path}: missing IHDR or IDAT")

    expected = height * (width * bpp + 1)
    decoder = zlib.decompressobj()
    raw = decoder.decompress(bytes(compressed), expected + 1)
    if (len(raw) != expected or not decoder.eof or decoder.unused_data
            or decoder.unconsumed_tail):
        raise PngError(f"{path}: bad or oversized image data")

    stride = width * bpp
    rows, previous, offset = [], bytearray(stride), 0
    for _ in range(height):
        filter_type = raw[offset]
        line = bytearray(raw[offset + 1:offset + 1 + stride])
        offset += 1 + stride
        if filter_type > 4:
            raise PngError(f"{path}: unknown row filter {filter_type}")
        for x in range(stride):
            left = line[x - bpp] if x >= bpp else 0
            above = previous[x]
            upper_left = previous[x - bpp] if x >= bpp else 0
            if filter_type == 1:
                line[x] = (line[x] + left) & 255
            elif filter_type == 2:
                line[x] = (line[x] + above) & 255
            elif filter_type == 3:
                line[x] = (line[x] + (left + above) // 2) & 255
            elif filter_type == 4:
                p = left + above - upper_left
                pa, pb, pc = abs(p - left), abs(p - above), abs(p - upper_left)
                predictor = left if pa <= pb and pa <= pc else above if pb <= pc else upper_left
                line[x] = (line[x] + predictor) & 255
        rows.append(bytes(line))
        previous = line
    return width, height, bpp, rows


def main(argv):
    """Compare the two files and return the install decision documented above."""
    if len(argv) != 4:
        print("usage: pngdiff.py OLD.png NEW.png TOLERANCE", file=sys.stderr)
        return 2
    try:
        tolerance = int(argv[3])
        if not 0 <= tolerance <= MAX_PIXELS:
            raise PngError(f"tolerance must be 0-{MAX_PIXELS}")
        old, new = load(argv[1]), load(argv[2])
    except (OSError, ValueError, PngError, struct.error, zlib.error) as error:
        print(f"pngdiff: {error}", file=sys.stderr)
        return 2

    if old[:2] != new[:2]:
        print(f"size={old[0]}x{old[1]}->{new[0]}x{new[1]} changed=size")
        return 1
    width, height = old[:2]
    old_bpp, new_bpp = old[2], new[2]
    changed, max_delta = 0, 0
    for old_row, new_row in zip(old[3], new[3]):
        if old_row == new_row:
            continue
        for x in range(width):
            start = x * old_bpp
            other = x * new_bpp
            delta = max(abs(old_row[start + channel] - new_row[other + channel])
                        for channel in range(3))
            if delta:
                changed += 1
                max_delta = max(max_delta, delta)
    print(f"changed={changed} max_channel_delta={max_delta} size={width}x{height} "
          f"tolerance={tolerance}")
    return 1 if changed > tolerance else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
