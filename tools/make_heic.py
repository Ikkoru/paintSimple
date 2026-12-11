"""Makes a real HEIC file from a picture, for testing HEIC opening:
ffmpeg encodes the picture as one HEVC intra frame (libx265, 4:2:0), and
this script wraps that frame in a minimal HEIF still-image container:
ftyp, meta (hdlr `pict`, pitm, iinf with one `hvc1` item, iprp with
hvcC and ispe, iloc) and mdat. ImageMagick here has no HEIC writer and
ffmpeg no HEIF muxer.

    py -3 tools/make_heic.py <picture> <out.heic> [--crf N]

The picture's width and height must be even (4:2:0). Needs ffmpeg with
libx265 on PATH. research/codecs.md, section 1, records what opened it.
"""
import argparse
import os
import struct
import subprocess
import sys
import tempfile


def nal_units(stream):
    """The NAL units of an Annex B stream, start codes removed."""
    starts, i = [], 0
    while (j := stream.find(b"\x00\x00\x01", i)) >= 0:
        starts.append(j + 3)
        i = j + 3
    ends = [s - 3 for s in starts[1:]] + [len(stream)]
    # A four-byte start code leaves its leading zero on the unit before.
    return [stream[s:e].rstrip(b"\x00") for s, e in zip(starts, ends)]


def rbsp(nal):
    """A NAL unit's payload, its header and emulation-prevention bytes
    removed."""
    out, zeros = bytearray(), 0
    for b in nal[2:]:
        if zeros >= 2 and b == 3:
            zeros = 0
            continue
        out.append(b)
        zeros = zeros + 1 if b == 0 else 0
    return bytes(out)


def nal_type(nal):
    return (nal[0] >> 1) & 0x3F


def box(kind, payload):
    return struct.pack(">I", 8 + len(payload)) + kind + payload


def full_box(kind, version, flags, payload):
    return box(kind, struct.pack(">I", (version << 24) | flags) + payload)


def heif(hevc, width, height):
    """The HEIF file for one Annex B HEVC frame of that size."""
    units = nal_units(hevc)
    vps = [n for n in units if nal_type(n) == 32]
    sps = [n for n in units if nal_type(n) == 33]
    pps = [n for n in units if nal_type(n) == 34]
    vcl = [n for n in units if nal_type(n) < 32]
    if not (len(vps) == len(sps) == len(pps) == 1 and vcl):
        sys.exit(f"make_heic: expected one VPS, SPS and PPS and a frame; NAL types {[nal_type(n) for n in units]}")
    # The SPS's general profile_tier_level: 12 bytes after its first byte
    # (parameter-set id, sub-layer count, nesting flag).
    ptl = rbsp(sps[0])[1:13]
    hvcc = (bytes([1]) + ptl
            # Segmentation, parallelism, 4:2:0, 8-bit luma and chroma, no
            # frame rate, one temporal layer, four-byte NAL lengths.
            + struct.pack(">HBBBBHB", 0xF000, 0xFC, 0xFD, 0xF8, 0xF8, 0, 0x0F)
            + bytes([3]))
    for n in (vps[0], sps[0], pps[0]):
        hvcc += bytes([0x80 | nal_type(n)]) + struct.pack(">HH", 1, len(n)) + n
    data = b"".join(struct.pack(">I", len(n)) + n for n in vcl)

    ftyp = box(b"ftyp", b"heic" + struct.pack(">I", 0) + b"mif1heic")
    hdlr = full_box(b"hdlr", 0, 0, struct.pack(">I", 0) + b"pict" + bytes(12) + b"\0")
    pitm = full_box(b"pitm", 0, 0, struct.pack(">H", 1))
    infe = full_box(b"infe", 2, 0, struct.pack(">HH", 1, 0) + b"hvc1" + b"\0")
    iinf = full_box(b"iinf", 0, 0, struct.pack(">H", 1) + infe)
    ispe = full_box(b"ispe", 0, 0, struct.pack(">II", width, height))
    ipco = box(b"ipco", box(b"hvcC", hvcc) + ispe)
    # Item 1 has two properties: hvcC (index 1, essential) and ispe (2).
    ipma = full_box(b"ipma", 0, 0, struct.pack(">IHB", 1, 1, 2) + bytes([0x81, 0x02]))
    iprp = box(b"iprp", ipco + ipma)

    def head(data_offset):
        # Four-byte offsets and lengths, no base offset; one extent.
        iloc = full_box(b"iloc", 0, 0, bytes([0x44, 0x00])
                        + struct.pack(">HHHHII", 1, 1, 0, 1, data_offset, len(data)))
        return ftyp + full_box(b"meta", 0, 0, hdlr + pitm + iinf + iprp + iloc)

    # The data starts after the head and the mdat box's own 8-byte header;
    # the head's length does not depend on the offset written into it.
    first = head(0)
    return head(len(first) + 8) + box(b"mdat", data)


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("picture")
    ap.add_argument("out")
    ap.add_argument("--crf", type=int, default=10, help="libx265 quality, lower is better (default 10)")
    a = ap.parse_args()
    probe = subprocess.run(["ffprobe", "-v", "error", "-select_streams", "v:0", "-show_entries",
                            "stream=width,height", "-of", "csv=p=0", a.picture],
                           capture_output=True, text=True, check=True).stdout.strip()
    width, height = (int(v) for v in probe.split(",")[:2])
    if width % 2 or height % 2:
        sys.exit(f"make_heic: {width}x{height} has an odd side; 4:2:0 needs even ones")
    with tempfile.TemporaryDirectory() as tmp:
        hevc_path = os.path.join(tmp, "frame.hevc")
        subprocess.run(["ffmpeg", "-hide_banner", "-loglevel", "error", "-y", "-i", a.picture, "-frames:v", "1",
                        "-pix_fmt", "yuv420p", "-c:v", "libx265", "-crf", str(a.crf),
                        "-x265-params", "keyint=1:log-level=error:info=0", "-f", "hevc", hevc_path], check=True)
        with open(hevc_path, "rb") as f:
            hevc = f.read()
    data = heif(hevc, width, height)
    with open(a.out, "wb") as f:
        f.write(data)
    print(f"{a.out}: {width}x{height}, {len(data)} bytes")


if __name__ == "__main__":
    main()
