#!/usr/bin/env python3
"""Cross-language PCF2 interoperability and shared fixtures verification harness."""

import argparse
import base64
import bz2
import hashlib
import io
import json
import pathlib
import struct
import subprocess
import sys
import tempfile
import zlib
import zipfile
from unittest.mock import patch


def require(cond: bool, msg: str) -> None:
    if not cond:
        raise RuntimeError(msg)


def sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def run_cli(bin_path: pathlib.Path, args: list[str]) -> str:
    proc = subprocess.run(
        [str(bin_path), *args],
        capture_output=True,
        text=True,
    )
    if proc.returncode != 0:
        raise RuntimeError(
            f"command failed ({proc.returncode}): {bin_path.name} {' '.join(args)}\n"
            f"stdout: {proc.stdout}\nstderr: {proc.stderr}"
        )
    return proc.stdout.strip()


def write_varint(val: int, out: bytearray) -> None:
    while True:
        b = val & 0x7F
        val >>= 7
        if val:
            out.append(b | 0x80)
        else:
            out.append(b)
            break


def read_varint(buf: bytes, pos: int) -> tuple[int, int]:
    val = 0
    shift = 0
    while True:
        b = buf[pos]
        pos += 1
        val |= (b & 0x7F) << shift
        if (b & 0x80) == 0:
            return val, pos
        shift += 7


def parse_pcf2_segments(buf: bytes) -> list[tuple[int, bytes, bytes]]:
    require(buf[:4] == b"PCF2", f"bad PCF2 magic: {buf[:4]!r}")
    pos = 18
    segs = []
    while pos < len(buf):
        kind = buf[pos]
        _flags = buf[pos + 1]
        pos += 2
        _orig_len, pos = read_varint(buf, pos)
        meta_len, pos = read_varint(buf, pos)
        data_len, pos = read_varint(buf, pos)
        meta = buf[pos : pos + meta_len]
        pos += meta_len
        data = buf[pos : pos + data_len]
        pos += data_len
        segs.append((kind, meta, data))
    return segs


def build_nested_pcf2(inner_pcf: bytes, orig_size: int) -> bytes:
    """Wrap an existing PCF2 container inside a single SegmentKind::Nested (kind 6) container."""
    out = bytearray(b"PCF2")
    out.extend(struct.pack("<HHHQ", 2, 0, 0, orig_size))
    out.append(6)  # SegmentKind::Nested
    out.append(0)  # flags
    write_varint(orig_size, out)
    write_varint(1, out)  # meta_len = 1
    write_varint(len(inner_pcf), out)
    out.append(0)  # nested meta_version = 0
    out.extend(inner_pcf)
    return bytes(out)


def build_pdf_flate_pcf2(zlib_seg_meta: bytes, zlib_seg_data: bytes, orig_size: int) -> bytes:
    """Wrap a Zlib segment's preflate payload into a legacy SegmentKind::PdfFlate (kind 9) PCF2 container."""
    require(len(zlib_seg_meta) >= 8, f"zlib meta too short: {len(zlib_seg_meta)}")
    pdf_meta = bytes([0, 1, 0, 0]) + zlib_seg_meta[2:8]
    out = bytearray(b"PCF2")
    out.extend(struct.pack("<HHHQ", 2, 0, 0, orig_size))
    out.append(9)  # SegmentKind::PdfFlate (legacy read format)
    out.append(0)  # flags
    write_varint(orig_size, out)
    write_varint(len(pdf_meta), out)
    write_varint(len(zlib_seg_data), out)
    out.extend(pdf_meta)
    out.extend(zlib_seg_data)
    return bytes(out)


def make_pdf_with_predictor() -> bytes:
    """Build a minimal valid PDF with a FlateDecode PNG-Up (Predictor 12) stream."""
    cols = 16
    rows = 12
    raw = bytearray()
    prev = bytes(cols)
    for r in range(rows):
        cur = bytes(((r * 17 + c * 9 + 5) & 0xFF) for c in range(cols))
        raw.append(2)  # PNG Up filter
        for c in range(cols):
            raw.append((cur[c] - prev[c]) & 0xFF)
        prev = cur
    comp = zlib.compress(bytes(raw), 6)
    header = b"%PDF-1.4\n1 0 obj\n"
    dict_bytes = (
        f"<< /Length {len(comp)} /Filter /FlateDecode "
        f"/DecodeParms << /Predictor 12 /Colors 1 /BitsPerComponent 8 /Columns {cols} >> >>\n"
    ).encode("ascii")
    return header + dict_bytes + b"stream\n" + comp + b"\nendstream\nendobj\n%%EOF\n"


class UnseekableBuffer(io.BytesIO):
    def seek(self, *args):
        raise io.UnsupportedOperation("unseekable")


def make_zip(entries, *, zip64=False, descriptors=False, corrupt_entry=None):
    target = UnseekableBuffer() if descriptors else io.BytesIO()
    with patch.object(zipfile, "ZIP64_LIMIT", 128 if zip64 else zipfile.ZIP64_LIMIT):
        with zipfile.ZipFile(target, "w") as archive:
            for name, data, method in entries:
                archive.writestr(name, data, compress_type=method)
    data = target.getvalue()
    if corrupt_entry is not None:
        data = bytearray(data)
        with zipfile.ZipFile(io.BytesIO(data)) as archive:
            offset = archive.getinfo(corrupt_entry).header_offset
        name_len, extra_len = struct.unpack_from("<HH", data, offset + 26)
        data[offset + 30 + name_len + extra_len + 2] ^= 1
        data = bytes(data)
    return data


def make_umd(text, image):
    def section(kind, data):
        return struct.pack("<BHBB", 0x23, kind, 0, len(data) + 5) + data

    def block(tag, data):
        return struct.pack("<BII", 0x24, tag, len(data) + 9) + data

    return (
        struct.pack("<I", 0xDE9A9B89)
        + section(1, b"\x01\x00\x00")
        + section(2, "A seaside café".encode("utf-16le"))
        + section(11, struct.pack("<I", len(text)))
        + block(0x2001, zlib.compress(text))
        + section(0x82, b"\x01" + struct.pack("<I", 0x1001))
        + block(0x1001, image)
    )


def make_palm_database(records, identifier=b"BOOKMOBI", *, title=b"Book"):
    header = bytearray(78 + 8 * len(records) + 2)
    header[:len(title)] = title
    header[60:68] = identifier
    struct.pack_into(">H", header, 76, len(records))
    offset = len(header)
    for index, record in enumerate(records):
        struct.pack_into(">II", header, 78 + 8 * index, offset, index + 1)
        offset += len(record)
    return bytes(header) + b"".join(records)


def pdf_step_tags(meta):
    require(meta[0] == 0, "unexpected PDF segment metadata version")
    count, pos = read_varint(meta, 1)
    tags = []
    for _ in range(count):
        tags.append(meta[pos])
        _, pos = read_varint(meta, pos + 1)
        length, pos = read_varint(meta, pos)
        pos += length
    require(pos == len(meta), "trailing PDF segment metadata")
    return tags


def check_stream_interop(name, data, expected, rust_bin, pion_bin, tmp, flags=(), bounded=False,
                         exact=False, preserve_default=False):
    src = tmp / f"{name}.in"
    src.write_bytes(data)
    binaries = {"rust": rust_bin, "pion": pion_bin}
    outputs = {}
    rust_wires = {}
    wire_matches = {}
    for lang, binary in binaries.items():
        encoded = tmp / f"{name}.{lang}.pcf"
        commands = ["encode-stream"] if bounded else ["encode", "encode-stream"]
        for cmd in commands:
            run_cli(binary, [cmd, str(src), str(encoded), *flags])
            wire = encoded.read_bytes()
            if lang == "rust":
                rust_wires[cmd] = wire
            else:
                wire_matches[cmd] = wire == rust_wires[cmd]
                if exact:
                    require(wire_matches[cmd], f"{name} {cmd}: Rust and Pion PCF2 bytes differ")
            segments = parse_pcf2_segments(wire)
            kinds = [kind for kind, _, _ in segments if kind != 0]
            require(kinds == expected, f"{name} {lang} {cmd}: expected {expected}, got {kinds}")
            if bounded:
                literals = [payload for kind, _, payload in segments if kind == 0]
                require(max(map(len, literals)) == 65536, f"{name} {lang}: missing 64 KiB fallback")
            peer = binaries["pion" if lang == "rust" else "rust"]
            decoded = tmp / f"{name}.{lang}.out"
            for decoder in ("decode", "decode-stream"):
                run_cli(peer, [decoder, str(encoded), str(decoded)])
                require(decoded.read_bytes() == data, f"{name} {lang} {cmd}/{decoder}: byte mismatch")
            if preserve_default:
                run_cli(binary, [cmd, str(src), str(encoded)])
                require(encoded.read_bytes() == wire, f"{name} {lang} {cmd}: PCF2 differs from default encoding")
            outputs[f"{lang}_{cmd}"] = len(wire)
    return {"name": name, "orig_bytes": len(data), "segment_kinds": expected, "pcf2_byte_exact": wire_matches, **outputs}


def make_mjpg_without_dht(minimal_jpg: bytes) -> bytes:
    """Build a valid MJPG frame without DHT from minimal.jpg (triggers mjpg_used=1)."""
    out = bytearray(minimal_jpg[:107])
    out.extend(
        bytes(
            [
                0xFF, 0xC0, 0x00, 0x11, 8, 0, 1, 0, 1, 3, 1, 0x11, 0, 2, 0x11, 0, 3, 0x11, 0,
                0xFF, 0xDA, 0x00, 0x0C, 3, 1, 0x00, 2, 0x11, 3, 0x11, 0, 63, 0, 0x28, 0x03,
                0xFF, 0xD9,
            ]
        )
    )
    return bytes(out)


def parse_base64_line_case(meta: bytes) -> int:
    require(len(meta) >= 3, f"base64 meta too short: {len(meta)}")
    require(meta[0] == 0, f"unexpected base64 meta_version: {meta[0]}")
    header_len, pos = read_varint(meta, 2)
    pos += header_len
    require(pos < len(meta), "base64 meta truncated before line_case")
    return meta[pos]


def make_png(
    width: int,
    height: int,
    color_type: int,
    pixels: bytes,
    extra_chunks: list[tuple[bytes, bytes]],
) -> bytes:
    bpp = 4 if color_type == 6 else 3
    row_bytes = width * bpp
    raw = bytearray()
    for y in range(height):
        raw.append(0)
        raw.extend(pixels[y * row_bytes : (y + 1) * row_bytes])

    def chunk(ctype: bytes, data: bytes) -> bytes:
        crc = zlib.crc32(ctype + data) & 0xFFFFFFFF
        return struct.pack(">I", len(data)) + ctype + data + struct.pack(">I", crc)

    ihdr = struct.pack(">IIBBBBB", width, height, 8, color_type, 0, 0, 0)
    out = bytearray(b"\x89PNG\r\n\x1a\n")
    out.extend(chunk(b"IHDR", ihdr))
    for ct, cd in extra_chunks:
        out.extend(chunk(ct, cd))
    out.extend(chunk(b"IDAT", zlib.compress(bytes(raw), 6)))
    out.extend(chunk(b"IEND", b""))
    return bytes(out)


def make_valid_iccp_chunk() -> bytes:
    profile = bytearray(132)
    profile[0:4] = struct.pack(">I", 132)
    profile[16:20] = b"RGB "
    profile[36:40] = b"acsp"
    return b"sRGB\x00\x00" + zlib.compress(bytes(profile), 6)


def make_structured_payload(seed: int, length: int) -> bytes:
    pat = b"UnityFS serialized asset data with repeated structure; "
    s = seed & 0xFFFFFFFFFFFFFFFF
    out = bytearray()
    while len(out) < length:
        s ^= (s << 13) & 0xFFFFFFFFFFFFFFFF
        s ^= (s >> 7) & 0xFFFFFFFFFFFFFFFF
        s ^= (s << 17) & 0xFFFFFFFFFFFFFFFF
        if s % 3 == 0:
            take = min(len(pat), length - len(out))
            out.extend(pat[:take])
        else:
            out.append((s >> 33) & 0xFF)
    return bytes(out)


def build_unityfs_bundle(
    rust_bin: pathlib.Path,
    tmp: pathlib.Path,
    variant: str,
    unity_ver: str,
    archive_ver: int,
    flags: int,
    payloads: list[bytes],
) -> bytes:
    def lz4_compress(raw: bytes) -> bytes:
        in_f = tmp / f"_u_in_{variant}.bin"
        out_f = tmp / f"_u_out_{variant}.bin"
        in_f.write_bytes(raw)
        run_cli(rust_bin, ["lz4hc", variant, str(in_f), str(out_f)])
        return out_f.read_bytes()

    stored = [lz4_compress(p) for p in payloads]
    info = bytearray(16)
    info.extend(struct.pack(">I", len(payloads)))
    for raw, comp in zip(payloads, stored):
        info.extend(struct.pack(">IIH", len(raw), len(comp), 3))
    info.extend(struct.pack(">I", 0))
    info_bytes = lz4_compress(bytes(info)) if (flags & 0x3F) != 0 else bytes(info)

    f = bytearray(b"UnityFS\x00")
    f.extend(struct.pack(">I", archive_ver))
    f.extend(b"5.x.x\x00")
    f.extend(unity_ver.encode("ascii") + b"\x00")
    size_off = len(f)
    f.extend(struct.pack(">Q", 0))
    f.extend(struct.pack(">III", len(info_bytes), len(info), flags))
    if archive_ver >= 7:
        while len(f) % 16 != 0:
            f.append(0)
    if (flags & 0x80) == 0:
        f.extend(info_bytes)
    if (flags & 0x200) != 0:
        while len(f) % 16 != 0:
            f.append(0)
    for st in stored:
        f.extend(st)
    if (flags & 0x80) != 0:
        f.extend(info_bytes)
    f[size_off : size_off + 8] = struct.pack(">Q", len(f))
    return bytes(f)


def make_mime_base64(payload: bytes, line_lens: list[int], with_header: bool) -> bytes:
    b64 = base64.b64encode(payload)
    out = bytearray()
    if with_header:
        out.extend(b"Content-Transfer-Encoding: base64\r\n\r\n")
    pos = 0
    idx = 0
    while pos < len(b64):
        step = line_lens[idx] if idx < len(line_lens) else line_lens[-1]
        out.extend(b64[pos : pos + step])
        out.extend(b"\r\n")
        pos += step
        idx += 1
    return bytes(out)


def check_cross_interop(
    name: str,
    data: bytes,
    rust_bin: pathlib.Path,
    pion_bin: pathlib.Path,
    tmp: pathlib.Path,
    expected_kinds: list[int],
    expected_b64_line_case: int | None = None,
    check_zero_bzip2_penalty: bool = False,
    expected_nested_child_kinds: list[int] | None = None,
    check_nested_zero_bzip2_penalty: bool = False,
    require_exact_pcf2: bool = True,
    extra_encode_flags: list[str] | None = None,
    expected_jpg_mjpg_used: int | None = None,
) -> dict:
    orig_sha = sha256_bytes(data)
    in_p = tmp / f"{name}.in"
    r_pcf = tmp / f"{name}.rust.pcf"
    p_pcf = tmp / f"{name}.pion.pcf"
    r2p_out = tmp / f"{name}.r2p.out"
    p2r_out = tmp / f"{name}.p2r.out"
    in_p.write_bytes(data)

    enc_flags = extra_encode_flags or []
    run_cli(rust_bin, ["encode", str(in_p), str(r_pcf), *enc_flags])
    run_cli(pion_bin, ["encode", str(in_p), str(p_pcf), *enc_flags])

    r_bytes = r_pcf.read_bytes()
    p_bytes = p_pcf.read_bytes()

    for lang, pcf_bytes in [("rust", r_bytes), ("pion", p_bytes)]:
        segs = parse_pcf2_segments(pcf_bytes)
        got_kinds = [s[0] for s in segs]
        require(
            got_kinds == expected_kinds,
            f"{name} ({lang}): expected segment kinds {expected_kinds}, got {got_kinds}",
        )
        if expected_jpg_mjpg_used is not None:
            require(
                len(segs[0][1]) >= 2 and segs[0][1][1] == expected_jpg_mjpg_used,
                f"{name} ({lang}): expected jpg mjpg_used={expected_jpg_mjpg_used}, got {segs[0][1][:2]!r}",
            )
        if expected_b64_line_case is not None:
            lc = parse_base64_line_case(segs[0][1])
            require(
                lc == expected_b64_line_case,
                f"{name} ({lang}): expected base64 line_case={expected_b64_line_case}, got {lc}",
            )
        if check_zero_bzip2_penalty:
            penalty_count, _ = read_varint(segs[0][1], 3)
            require(penalty_count == 0, f"{name} ({lang}): expected 0 penalty, got {penalty_count}")
        if expected_nested_child_kinds is not None:
            require(
                len(segs[0][1]) >= 2 and segs[0][1][1] == 1,
                f"{name} ({lang}): expected nested payload_kind=1 in meta[1], got {segs[0][1][:2]!r}",
            )
            child_segs = parse_pcf2_segments(segs[0][2])
            child_kinds = [s[0] for s in child_segs]
            require(
                child_kinds == expected_nested_child_kinds,
                f"{name} ({lang}): expected nested child kinds {expected_nested_child_kinds}, got {child_kinds}",
            )
            if check_nested_zero_bzip2_penalty:
                child_pen, _ = read_varint(child_segs[0][1], 3)
                require(
                    child_pen == 0,
                    f"{name} ({lang}): expected 0 penalty in nested bzip2 child, got {child_pen}",
                )

    if require_exact_pcf2:
        require(
            sha256_bytes(r_bytes) == sha256_bytes(p_bytes),
            f"{name}: Rust and Pion PCF2 wire bytes differ ({len(r_bytes)}B vs {len(p_bytes)}B)",
        )

    run_cli(pion_bin, ["decode", str(r_pcf), str(r2p_out)])
    run_cli(rust_bin, ["decode", str(p_pcf), str(p2r_out)])

    require(sha256_bytes(r2p_out.read_bytes()) == orig_sha, f"{name}: Rust->Pion SHA-256 mismatch!")
    require(sha256_bytes(p2r_out.read_bytes()) == orig_sha, f"{name}: Pion->Rust SHA-256 mismatch!")

    return {
        "name": name,
        "orig_bytes": len(data),
        "rust_pcf_bytes": len(r_bytes),
        "pion_pcf_bytes": len(p_bytes),
        "segment_kinds": expected_kinds,
        "pcf2_byte_exact": sha256_bytes(r_bytes) == sha256_bytes(p_bytes),
        "rust_to_pion": "PASS",
        "pion_to_rust": "PASS",
    }


def main() -> int:
    parser = argparse.ArgumentParser(description="Verify Rust <-> Pion PCF2 interop and shared fixtures.")
    parser.add_argument("--rust-bin", required=True, type=pathlib.Path)
    parser.add_argument("--pion-bin", required=True, type=pathlib.Path)
    parser.add_argument("--fixtures-dir", required=True, type=pathlib.Path)
    parser.add_argument("--json-out", type=pathlib.Path, default=None)
    args = parser.parse_args()

    results = {
        "cross_interop": [],
        "png_webp_display_interop": [],
        "lz4hc_byte_exact": [],
        "fixtures_roundtrip": [],
        "legacy_v1_pcf": [],
    }

    with tempfile.TemporaryDirectory(prefix="precomp2_interop_") as td:
        tmp = pathlib.Path(td)

        # 1. Cross-language PCF2 interop: Lit, Nested, Base64 (line cases 0/1/2 + nested), Bzip2, UnityFS
        print("=== 1. Cross-Language PCF2 Interop (Rust <-> Pion) ===")
        lit_data = b"Plain literal payload with no compressible header 0123456789!\n" * 16
        b64_payload = b"Base64 cross-language interop payload for PCF2 verification."  # 60B -> 80 base64 chars
        b64_case0 = make_mime_base64(b64_payload, [16], True)  # 5 x 16 chars -> line_case 0
        b64_case1 = make_mime_base64(b64_payload, [24], True)  # 24, 24, 24, 8 -> line_case 1
        b64_case2 = make_mime_base64(b64_payload, [10, 14, 12, 18, 26], True)  # irregular -> line_case 2
        b64_nested_bz2 = make_mime_base64(bz2.compress(b"nested bzip2 inside base64! " * 64, 6), [64], True)

        bz2_small = b"bzip2 interop payload data! " * 128
        bz2_l1 = bz2.compress(bz2_small, 1)
        bz2_l6 = bz2.compress(bz2_small, 6)
        bz2_l9 = bz2.compress(bz2_small, 9)
        bz2_multi_plain = bytes(((i * 29 + (i // 251) * 17 + 7) & 0xFF) for i in range(130000))
        bz2_multi_l1 = bz2.compress(bz2_multi_plain, 1)

        deflate_plain = (
            b"precomp2 cross-language preflate interop payload with structured repetition 0123456789!\n"
            * 128
        )
        dflt_comp = zlib.compressobj(6, zlib.DEFLATED, -15)
        dflt_l6 = dflt_comp.compress(deflate_plain) + dflt_comp.flush()
        zlib_l1 = zlib.compress(deflate_plain, 1)
        zlib_l6 = zlib.compress(deflate_plain, 6)
        zlib_l9 = zlib.compress(deflate_plain, 9)
        gzip_hdr = b"\x1f\x8b\x08\x00\x00\x00\x00\x00\x00\xff"
        gzip_ftr = struct.pack("<II", zlib.crc32(deflate_plain) & 0xFFFFFFFF, len(deflate_plain) & 0xFFFFFFFF)
        gzip_l6 = gzip_hdr + dflt_l6 + gzip_ftr

        interop_cases = [
            ("lit", lit_data, [0], None, False, None, False, True),
            ("dflt_L6", dflt_l6, [1], None, False, None, False, False),
            ("zlib_L1", zlib_l1, [2], None, False, None, False, False),
            ("zlib_L6", zlib_l6, [2], None, False, None, False, False),
            ("zlib_L9", zlib_l9, [2], None, False, None, False, False),
            ("gzip_L6", gzip_l6, [3], None, False, None, False, False),
            ("base64_case0_uniform", b64_case0, [7], 0, False, None, False, True),
            ("base64_case1_last_short", b64_case1, [7], 1, False, None, False, True),
            ("base64_case2_irregular", b64_case2, [7], 2, False, None, False, True),
            ("base64_nested_bzip2", b64_nested_bz2, [7], 1, False, [8], True, True),
            ("bzip2_L1_single", bz2_l1, [8], None, True, None, False, True),
            ("bzip2_L6_single", bz2_l6, [8], None, True, None, False, True),
            ("bzip2_L9_single", bz2_l9, [8], None, True, None, False, True),
            ("bzip2_L1_multiblock", bz2_multi_l1, [8], None, True, None, False, True),
        ]

        u_payloads = [make_structured_payload(100 + i, 16384) for i in range(3)]
        for variant, uver, aver, uflags, expected_u_kinds in [
            ("v1_10_0_l12", "2022.3.62f3", 8, 0x243, [0, 11, 0, 11, 11, 11]),
            ("v1_9_1_l12", "2021.3.35f1", 8, 0x243, [0, 11, 0, 11, 11, 11]),
            ("r131_l16", "2017.4.39f1", 6, 0x43, [0, 11, 11, 11, 11]),
        ]:
            ubundle = build_unityfs_bundle(args.rust_bin, tmp, variant, uver, aver, uflags, u_payloads)
            interop_cases.append((f"unityfs_{variant}", ubundle, expected_u_kinds, None, False, None, False, True))

        for name, data, exp_kinds, exp_lc, check_pen, child_kinds, child_bz2_pen, req_exact in interop_cases:
            r = check_cross_interop(
                name,
                data,
                args.rust_bin,
                args.pion_bin,
                tmp,
                expected_kinds=exp_kinds,
                expected_b64_line_case=exp_lc,
                check_zero_bzip2_penalty=check_pen,
                expected_nested_child_kinds=child_kinds,
                check_nested_zero_bzip2_penalty=child_bz2_pen,
                require_exact_pcf2=req_exact,
            )
            results["cross_interop"].append(r)
            print(
                f"  [PASS] {name}: orig={r['orig_bytes']}B pcf={r['rust_pcf_bytes']}B "
                f"kinds={r['segment_kinds']} exact={r['pcf2_byte_exact']}"
            )

        # Explicit SegmentKind::Nested (kind 6) bidirectional decode verification
        nested_orig = bz2_l6
        nested_in = tmp / "nested_inner.in"
        nested_r_inner = tmp / "nested_inner.rust.pcf"
        nested_p_inner = tmp / "nested_inner.pion.pcf"
        nested_in.write_bytes(nested_orig)
        run_cli(args.rust_bin, ["encode", str(nested_in), str(nested_r_inner)])
        run_cli(args.pion_bin, ["encode", str(nested_in), str(nested_p_inner)])
        r_nested_pcf = build_nested_pcf2(nested_r_inner.read_bytes(), len(nested_orig))
        p_nested_pcf = build_nested_pcf2(nested_p_inner.read_bytes(), len(nested_orig))
        require(sha256_bytes(r_nested_pcf) == sha256_bytes(p_nested_pcf), "nested PCF2 wire mismatch")
        require([s[0] for s in parse_pcf2_segments(r_nested_pcf)] == [6], "expected Nested segment kind 6")
        r_nested_path = tmp / "nested.rust.pcf"
        p_nested_path = tmp / "nested.pion.pcf"
        r2p_nested = tmp / "nested.r2p.out"
        p2r_nested = tmp / "nested.p2r.out"
        r_nested_path.write_bytes(r_nested_pcf)
        p_nested_path.write_bytes(p_nested_pcf)
        run_cli(args.pion_bin, ["decode", str(r_nested_path), str(r2p_nested)])
        run_cli(args.rust_bin, ["decode", str(p_nested_path), str(p2r_nested)])
        require(sha256_bytes(r2p_nested.read_bytes()) == sha256_bytes(nested_orig), "nested R->P mismatch")
        require(sha256_bytes(p2r_nested.read_bytes()) == sha256_bytes(nested_orig), "nested P->R mismatch")
        nested_entry = {
            "name": "nested_bzip2_segment",
            "orig_bytes": len(nested_orig),
            "rust_pcf_bytes": len(r_nested_pcf),
            "pion_pcf_bytes": len(p_nested_pcf),
            "segment_kinds": [6],
            "pcf2_byte_exact": True,
            "rust_to_pion": "PASS",
            "pion_to_rust": "PASS",
        }
        results["cross_interop"].append(nested_entry)
        print(f"  [PASS] nested_bzip2_segment: orig={len(nested_orig)}B pcf={len(r_nested_pcf)}B kinds=[6] exact=True")

        # Jpg mjpg_used=1 (MJPG without DHT) bidirectional interop
        mjpg_data = make_mjpg_without_dht((args.fixtures_dir / "minimal.jpg").read_bytes())
        r_mjpg = check_cross_interop(
            "jpg_mjpg_no_dht",
            mjpg_data,
            args.rust_bin,
            args.pion_bin,
            tmp,
            expected_kinds=[5],
            require_exact_pcf2=False,
            expected_jpg_mjpg_used=1,
        )
        results["cross_interop"].append(r_mjpg)
        print(
            f"  [PASS] jpg_mjpg_no_dht: orig={r_mjpg['orig_bytes']}B "
            f"rust_pcf={r_mjpg['rust_pcf_bytes']}B pion_pcf={r_mjpg['pion_pcf_bytes']}B kinds=[5] mjpg_used=1"
        )

        # PdfStream with --pdf-predictor bidirectional interop
        pdf_pred_data = make_pdf_with_predictor()
        r_pdf_pred = check_cross_interop(
            "pdf_stream_predictor",
            pdf_pred_data,
            args.rust_bin,
            args.pion_bin,
            tmp,
            expected_kinds=[0, 10, 0],
            require_exact_pcf2=False,
            extra_encode_flags=["--pdf-predictor"],
        )
        results["cross_interop"].append(r_pdf_pred)
        print(
            f"  [PASS] pdf_stream_predictor: orig={r_pdf_pred['orig_bytes']}B "
            f"rust_pcf={r_pdf_pred['rust_pcf_bytes']}B pion_pcf={r_pdf_pred['pion_pcf_bytes']}B kinds=[0, 10, 0]"
        )

        for lang in ("rust", "pion"):
            segments = parse_pcf2_segments((tmp / f"pdf_stream_predictor.{lang}.pcf").read_bytes())
            require(pdf_step_tags(segments[1][1])[:2] == [2, 3], f"{lang}: predictor step missing")

        jpg = (args.fixtures_dir / "minimal.jpg").read_bytes()
        png = (args.fixtures_dir / "minimal.png").read_bytes()
        zip_entries = [
            ("cover.jpg", jpg, zipfile.ZIP_STORED),
            ("drawing.png", png, zipfile.ZIP_STORED),
            ("chapter.txt", deflate_plain, zipfile.ZIP_DEFLATED),
        ]
        stream_cases = [
            ("zip_stored_images", make_zip(zip_entries), [5, 4, 1], (), False),
            ("zip64_descriptor", make_zip(zip_entries, zip64=True, descriptors=True), [5, 4, 1], (), False),
            ("zip_bad_stored_crc", make_zip(zip_entries, corrupt_entry="cover.jpg"), [4, 1], (), False),
            ("umd_text_cover", make_umd("The café chapter.".encode("utf-16le") * 256, jpg), [2, 5], (), False),
            ("palm_image_records", make_palm_database([b"\0" * 32, jpg, png]), [5, 4], (), False),
            (
                "zip_oversize_then_image",
                make_zip([("large.bin", b"x" * 150000, zipfile.ZIP_STORED), zip_entries[0]]),
                [5],
                ("--work-bytes", "2048"),
                True,
            ),
        ]
        large_pdf_payload = zlib.compress(b"large stream" * 18000, 0)
        large_pdf = (
            b"%PDF-1.4\n9 0 obj\n"
            + f"<< /Length {len(large_pdf_payload)} /Filter /FlateDecode >>\nstream\n".encode()
            + large_pdf_payload
            + b"\nendstream\nendobj\n"
            + pdf_pred_data.split(b"\n", 1)[1]
        )
        stream_cases.append((
            "pdf_oversize_then_predictor", large_pdf, [10],
            ("--work-bytes", "2048", "--pdf-predictor"), True,
        ))
        high_ratio_chapter = (b"<p>repeated sentence in the XHTML chapter</p>\n" * 100_000)
        high_ratio_book = make_zip([
            ("chapter.xhtml", high_ratio_chapter, zipfile.ZIP_DEFLATED),
            ("cover.jpg", jpg, zipfile.ZIP_STORED),
        ])
        stream_cases.append(("high_ratio_xhtml_then_cover", high_ratio_book, [5], (), False))
        results["stream_interop"] = []
        for name, data, kinds, flags, bounded in stream_cases:
            results["stream_interop"].append(check_stream_interop(
                name, data, kinds, args.rust_bin, args.pion_bin, tmp, flags, bounded,
            ))
            print(f"  [PASS] {name}: transforms={kinds} both directions")

        base64_chm_prefix = b"ITSF" + b"A" * 64 + b"\r\n"
        deflate_bmff_prefix = bytes.fromhex("01 00 99 ff 66 74 79 70").ljust(5 + 0x9900, b"\0")
        option_cases = [
            ("fast_raw_deflate", dflt_l6, [], ("--fast-check",)),
            ("fast_base64", b64_case0, [], ("--fast-check",)),
            ("chm_default", b"ITSF" + b"!" * 140000, [], ()),
            ("chm_fast", b"ITSF" + b"!" * 140000, [], ("--fast-check",)),
            ("djvu_default", b"AT&TFORM" + b"!" * 140000, [], ()),
            ("djvu_fast", b"AT&TFORM" + b"!" * 140000, [], ("--fast-check",)),
            ("fast_zlib", zlib_l6, [2], ("--fast-check",)),
            ("no_jpeg_standalone", jpg, [], ("--no-jpeg",)),
            ("no_jpeg_zip", make_zip(zip_entries[:1]), [], ("--no-jpeg",)),
            ("fast_no_jpeg_palm", make_palm_database([jpg]), [], ("--fast-check", "--no-jpeg")),
            ("base64_chm_prefix_default", base64_chm_prefix, [7], ()),
            ("base64_chm_prefix_fast", base64_chm_prefix, [], ("--fast-check",)),
            ("deflate_bmff_prefix_default", deflate_bmff_prefix, [1], ()),
            ("deflate_bmff_prefix_fast", deflate_bmff_prefix, [], ("--fast-check",)),
        ]
        results["encode_option_interop"] = []
        for name, data, kinds, flags in option_cases:
            results["encode_option_interop"].append(check_stream_interop(
                name, data, kinds, args.rust_bin, args.pion_bin, tmp, flags, exact=True,
            ))
            print(f"  [PASS] {name}: byte-exact PCF2 and cross-decoding in both modes")
        results["encode_option_interop"].append(check_stream_interop(
            "fast_jpeg", jpg, [5], args.rust_bin, args.pion_bin, tmp, ("--fast-check",),
            preserve_default=True,
        ))
        print("  [PASS] fast_jpeg: preserves each encoder's default frame and cross-decodes byte for byte")
        for title in (b"ITSF Archive", b"CWS Chapter", b"UnityFS"):
            data = make_palm_database([bytes(70000), jpg], title=title)
            for fast_check in (False, True):
                for enable_jpeg in (True, False):
                    name = f"palm_{title.split()[0].decode()}_fast_{int(fast_check)}_jpeg_{int(enable_jpeg)}"
                    flags = ["--work-bytes", "512"]
                    if fast_check:
                        flags.append("--fast-check")
                    if not enable_jpeg:
                        flags.append("--no-jpeg")
                    results["encode_option_interop"].append(check_stream_interop(
                        name, data, [5] if enable_jpeg else [], args.rust_bin, args.pion_bin, tmp,
                        flags, bounded=True, exact=not enable_jpeg,
                    ))
                    print(f"  [PASS] {name}: bounded streaming and byte-exact cross-decoding")

        # Fetch one indexed PCF2 image by offset and length without exposing
        # any preceding bytes or the next image to either decoder.
        prefix = b"unrelated" * 9000
        src_jpg = tmp / "indexed_image.jpg"
        src_jpg.write_bytes(jpg)
        for producer, consumer in ((args.rust_bin, args.pion_bin), (args.pion_bin, args.rust_bin)):
            only = tmp / "one_image.pcf"
            run_cli(producer, ["encode", str(src_jpg), str(only)])
            frame = only.read_bytes()
            require([seg[0] for seg in parse_pcf2_segments(frame)] == [5], "expected one indexed JPEG segment")
            pack = tmp / "images.pack"
            pack.write_bytes(prefix + frame + prefix)
            with pack.open("rb") as reader:
                reader.seek(len(prefix))
                only.write_bytes(reader.read(len(frame)))
            out = tmp / "indexed_image.out"
            run_cli(consumer, ["decode-one", str(only), str(out)])
            require(out.read_bytes() == jpg, "indexed JPEG decode mismatch")
        results["indexed_jpeg"] = {"offset": len(prefix), "rust_to_pion": "PASS", "pion_to_rust": "PASS"}

        # The transformed segment spans several 64 KiB Zstandard reads.
        large = bytes((i // 257 + i) & 255 for i in range(200000))
        input_path = tmp / "zstd_large_segment.zlib"
        input_path.write_bytes(zlib.compress(large))
        rust_pcf = tmp / "zstd_large_segment.rust.pcf"
        layered = tmp / "zstd_large_segment.zst"
        decoded = tmp / "zstd_large_segment.dec"
        run_cli(args.rust_bin, ["encode-stream", str(input_path), str(rust_pcf)])
        run_cli(args.pion_bin, ["zstd-encode", str(rust_pcf), str(layered)])
        run_cli(args.pion_bin, ["decode-zstd", str(layered), str(decoded)])
        require(decoded.read_bytes() == input_path.read_bytes(), "Rust PCF2 -> Pion Zstd reader mismatch")
        run_cli(args.pion_bin, ["encode-zstd", str(input_path), str(layered)])
        run_cli(args.pion_bin, ["zstd-decode", str(layered), str(rust_pcf)])
        require(len(parse_pcf2_segments(rust_pcf.read_bytes())[0][2]) > 131072, "fixture lacks multi-chunk segment")
        run_cli(args.rust_bin, ["decode-stream", str(rust_pcf), str(decoded)])
        require(decoded.read_bytes() == input_path.read_bytes(), "Pion Zstd sink -> Rust PCF2 mismatch")
        results["zstd_pipeline"] = {"input_bytes": input_path.stat().st_size, "rust_to_pion": "PASS", "pion_to_rust": "PASS"}
        print("  [PASS] zstd_pipeline: multi-chunk transforms cross both language readers")

        # Legacy SegmentKind::PdfFlate (kind 9, read-only compatibility) bidirectional decode verification
        r_zlib_segs = parse_pcf2_segments((tmp / "zlib_L6.rust.pcf").read_bytes())
        p_zlib_segs = parse_pcf2_segments((tmp / "zlib_L6.pion.pcf").read_bytes())
        r_pdfflate_pcf = build_pdf_flate_pcf2(r_zlib_segs[0][1], r_zlib_segs[0][2], len(zlib_l6))
        p_pdfflate_pcf = build_pdf_flate_pcf2(p_zlib_segs[0][1], p_zlib_segs[0][2], len(zlib_l6))
        r_pf_path = tmp / "pdf_flate_legacy.rust.pcf"
        p_pf_path = tmp / "pdf_flate_legacy.pion.pcf"
        r2p_pf = tmp / "pdf_flate_legacy.r2p.out"
        p2r_pf = tmp / "pdf_flate_legacy.p2r.out"
        r_pf_path.write_bytes(r_pdfflate_pcf)
        p_pf_path.write_bytes(p_pdfflate_pcf)
        run_cli(args.pion_bin, ["decode", str(r_pf_path), str(r2p_pf)])
        run_cli(args.rust_bin, ["decode", str(p_pf_path), str(p2r_pf)])
        require(sha256_bytes(r2p_pf.read_bytes()) == sha256_bytes(zlib_l6), "pdf_flate_legacy R->P mismatch")
        require(sha256_bytes(p2r_pf.read_bytes()) == sha256_bytes(zlib_l6), "pdf_flate_legacy P->R mismatch")
        pdf_flate_entry = {
            "name": "pdf_flate_legacy_read",
            "orig_bytes": len(zlib_l6),
            "rust_pcf_bytes": len(r_pdfflate_pcf),
            "pion_pcf_bytes": len(p_pdfflate_pcf),
            "segment_kinds": [9],
            "pcf2_byte_exact": sha256_bytes(r_pdfflate_pcf) == sha256_bytes(p_pdfflate_pcf),
            "rust_to_pion": "PASS",
            "pion_to_rust": "PASS",
        }
        results["cross_interop"].append(pdf_flate_entry)
        print(
            f"  [PASS] pdf_flate_legacy_read: orig={len(zlib_l6)}B "
            f"rust_pcf={len(r_pdfflate_pcf)}B pion_pcf={len(p_pdfflate_pcf)}B kinds=[9] (legacy read)"
        )

        # 2. LZ4HC byte-exact cross-check
        print("=== 2. LZ4HC Byte-Exact Output Match (Rust vs Pion) ===")
        lz4_sample = make_structured_payload(0xDEADBEEF, 262144)
        lz4_in = tmp / "lz4_sample.bin"
        lz4_in.write_bytes(lz4_sample)
        for variant in ["v1_10_0_l12", "v1_9_1_l12", "r131_l16"]:
            r_out = tmp / f"lz4_{variant}.rust"
            p_out = tmp / f"lz4_{variant}.pion"
            run_cli(args.rust_bin, ["lz4hc", variant, str(lz4_in), str(r_out)])
            run_cli(args.pion_bin, ["lz4hc", variant, str(lz4_in), str(p_out)])
            r_bytes = r_out.read_bytes()
            p_bytes = p_out.read_bytes()
            require(sha256_bytes(r_bytes) == sha256_bytes(p_bytes), f"LZ4HC {variant} mismatch!")
            results["lz4hc_byte_exact"].append(
                {
                    "variant": variant,
                    "in_bytes": len(lz4_sample),
                    "out_bytes": len(r_bytes),
                    "sha256": sha256_bytes(r_bytes),
                }
            )
            print(f"  [PASS] {variant}: {len(lz4_sample)}B -> {len(r_bytes)}B sha256={sha256_bytes(r_bytes)[:16]}...")

        # 3. PNG + WebP Lossless: [Lit, PngIdat, Lit] + same-lang roundtrip + cross-lang display + pixel SHA-256
        print("=== 3. PNG + WebP Lossless Roundtrip & Cross-Language Display Interop ===")
        rgb_pix = bytes(((i * 53 + 17) & 0xFF) for i in range(64 * 64 * 3))
        rgba_pix = bytearray(64 * 64 * 4)
        for p in range(64 * 64):
            rgba_pix[p * 4] = (p * 37 + 11) & 0xFF
            rgba_pix[p * 4 + 1] = (p * 73 + 29) & 0xFF
            rgba_pix[p * 4 + 2] = (p * 113 + 43) & 0xFF
            rgba_pix[p * 4 + 3] = 0 if (p % 3 == 0) else ((p * 19 + 80) & 0xFF)
        rgba_bytes = bytes(rgba_pix)
        png_cases = [
            ("png_rgb_64x64", make_png(64, 64, 2, rgb_pix, []), rgb_pix),
            ("png_rgba_alpha0_64x64", make_png(64, 64, 6, rgba_bytes, []), rgba_bytes),
            (
                "png_rgba_iccp_64x64",
                make_png(64, 64, 6, rgba_bytes, [(b"iCCP", make_valid_iccp_chunk())]),
                rgba_bytes,
            ),
        ]
        for name, png_data, expected_pixels in png_cases:
            orig_sha = sha256_bytes(png_data)
            expected_pix_sha = sha256_bytes(expected_pixels)
            in_p = tmp / f"{name}.png"
            r_pcf = tmp / f"{name}.rust.pcf"
            p_pcf = tmp / f"{name}.pion.pcf"
            r_dec = tmp / f"{name}.rust.dec"
            p_dec = tmp / f"{name}.pion.dec"
            r2r_disp = tmp / f"{name}.r2r.webp"
            r2p_disp = tmp / f"{name}.r2p.webp"
            p2p_disp = tmp / f"{name}.p2p.webp"
            p2r_disp = tmp / f"{name}.p2r.webp"
            in_p.write_bytes(png_data)

            run_cli(args.rust_bin, ["encode", str(in_p), str(r_pcf), "--png-webp"])
            run_cli(args.pion_bin, ["encode", str(in_p), str(p_pcf), "--png-webp"])

            for lang, pcf_path in [("rust", r_pcf), ("pion", p_pcf)]:
                segs = parse_pcf2_segments(pcf_path.read_bytes())
                kinds = [s[0] for s in segs]
                require(kinds == [0, 4, 0], f"{name} ({lang}): expected [0, 4, 0], got {kinds}")
                require(segs[1][1][2] == 1, f"{name} ({lang}): expected png_payload_kind=1 (WebP)")

            run_cli(args.rust_bin, ["decode", str(r_pcf), str(r_dec)])
            run_cli(args.pion_bin, ["decode", str(p_pcf), str(p_dec)])
            require(sha256_bytes(r_dec.read_bytes()) == orig_sha, f"{name} Rust roundtrip mismatch")
            require(sha256_bytes(p_dec.read_bytes()) == orig_sha, f"{name} Pion roundtrip mismatch")

            # Bidirectional cross-language decode_bytes SHA-256 verification on PngIdat(webp)
            r2p_dec = tmp / f"{name}.r2p.dec"
            p2r_dec = tmp / f"{name}.p2r.dec"
            run_cli(args.pion_bin, ["decode", str(r_pcf), str(r2p_dec)])
            run_cli(args.rust_bin, ["decode", str(p_pcf), str(p2r_dec)])
            require(sha256_bytes(r2p_dec.read_bytes()) == orig_sha, f"{name} Rust->Pion decode_bytes mismatch")
            require(sha256_bytes(p2r_dec.read_bytes()) == orig_sha, f"{name} Pion->Rust decode_bytes mismatch")

            # Cross-language decode_image_for_display byte-exact consistency
            run_cli(args.rust_bin, ["display", str(r_pcf), str(r2r_disp)])
            run_cli(args.pion_bin, ["display", str(r_pcf), str(r2p_disp)])
            run_cli(args.pion_bin, ["display", str(p_pcf), str(p2p_disp)])
            run_cli(args.rust_bin, ["display", str(p_pcf), str(p2r_disp)])

            r2r_bytes = r2r_disp.read_bytes()
            r2p_bytes = r2p_disp.read_bytes()
            p2p_bytes = p2p_disp.read_bytes()
            p2r_bytes = p2r_disp.read_bytes()
            require(r2p_bytes[:4] == b"RIFF" and r2p_bytes[8:12] == b"WEBP", f"{name} R->P display not WEBP")
            require(p2r_bytes[:4] == b"RIFF" and p2r_bytes[8:12] == b"WEBP", f"{name} P->R display not WEBP")
            require(
                sha256_bytes(r2r_bytes) == sha256_bytes(r2p_bytes),
                f"{name}: Rust->Rust display differs from Rust->Pion display!",
            )
            require(
                sha256_bytes(p2p_bytes) == sha256_bytes(p2r_bytes),
                f"{name}: Pion->Pion display differs from Pion->Rust display!",
            )

            # Pixel-level RGBA/RGB SHA-256 verification (including RGB under alpha==0!)
            for tag, webp_path in [("r2p", r2p_disp), ("p2r", p2r_disp)]:
                pix_out = tmp / f"{name}.{tag}.raw"
                run_cli(args.rust_bin, ["webp-decode", str(webp_path), str(pix_out)])
                got_pix = pix_out.read_bytes()
                require(
                    sha256_bytes(got_pix) == expected_pix_sha,
                    f"{name} ({tag}): decoded display WebP pixels SHA-256 mismatch!",
                )

            results["png_webp_display_interop"].append(
                {
                    "name": name,
                    "orig_bytes": len(png_data),
                    "rust_pcf_bytes": r_pcf.stat().st_size,
                    "pion_pcf_bytes": p_pcf.stat().st_size,
                    "r2p_webp_bytes": len(r2p_bytes),
                    "p2r_webp_bytes": len(p2r_bytes),
                    "rust_to_pion": "PASS",
                    "pion_to_rust": "PASS",
                    "display_byte_exact": True,
                    "pixels_sha256_verified": True,
                }
            )
            print(
                f"  [PASS] {name}: orig={len(png_data)}B rust_pcf={r_pcf.stat().st_size}B "
                f"pion_pcf={p_pcf.stat().st_size}B R->P_disp={len(r2p_bytes)}B P->R_disp={len(p2r_bytes)}B (pixels verified)"
            )

        # 4. Full Shared fixtures/ Roundtrip in BOTH Rust and Pion with SegmentKind assertions
        print("=== 4. Shared fixtures/ Roundtrip (Rust & Pion) ===")
        fixture_specs = [
            ("minimal.jpg", 5),  # Jpg
            ("minimal.png", 4),  # PngIdat
            ("pdf-v1-0.pdf", 10),  # PdfStream
            ("pdf-v1-1.pdf", 10),
            ("pdf-v1-2.pdf", 10),
            ("qpdf/filter-abbreviation.pdf", 10),
            ("qpdf/jpeg-qstream.pdf", 10),
            ("qpdf/image-streams-small.pdf", 10),
            ("qpdf/image-streams.pdf", 10),
        ]
        for rel, required_kind in fixture_specs:
            fpath = args.fixtures_dir / rel
            orig = fpath.read_bytes()
            orig_sha = sha256_bytes(orig)
            tag = rel.replace("/", "_")
            r_pcf = tmp / f"fix_{tag}.rust.pcf"
            p_pcf = tmp / f"fix_{tag}.pion.pcf"
            r_dec = tmp / f"fix_{tag}.rust.dec"
            p_dec = tmp / f"fix_{tag}.pion.dec"

            run_cli(args.rust_bin, ["encode", str(fpath), str(r_pcf)])
            run_cli(args.rust_bin, ["decode", str(r_pcf), str(r_dec)])
            require(sha256_bytes(r_dec.read_bytes()) == orig_sha, f"fixture {rel} Rust roundtrip mismatch")

            run_cli(args.pion_bin, ["encode", str(fpath), str(p_pcf)])
            run_cli(args.pion_bin, ["decode", str(p_pcf), str(p_dec)])
            require(sha256_bytes(p_dec.read_bytes()) == orig_sha, f"fixture {rel} Pion roundtrip mismatch")

            # Bidirectional cross-language decode_bytes SHA-256 verification on every shared fixture
            r2p_dec = tmp / f"fix_{tag}.r2p.dec"
            p2r_dec = tmp / f"fix_{tag}.p2r.dec"
            run_cli(args.pion_bin, ["decode", str(r_pcf), str(r2p_dec)])
            run_cli(args.rust_bin, ["decode", str(p_pcf), str(p2r_dec)])
            require(sha256_bytes(r2p_dec.read_bytes()) == orig_sha, f"fixture {rel} Rust->Pion decode_bytes mismatch")
            require(sha256_bytes(p2r_dec.read_bytes()) == orig_sha, f"fixture {rel} Pion->Rust decode_bytes mismatch")

            r_segs = parse_pcf2_segments(r_pcf.read_bytes())
            p_segs = parse_pcf2_segments(p_pcf.read_bytes())
            r_count = sum(1 for s in r_segs if s[0] == required_kind)
            p_count = sum(1 for s in p_segs if s[0] == required_kind)
            require(r_count >= 1, f"fixture {rel} Rust missing expected segment kind {required_kind}")
            require(p_count >= 1, f"fixture {rel} Pion missing expected segment kind {required_kind}")

            entry = {
                "fixture": rel,
                "orig_bytes": len(orig),
                "rust_pcf_bytes": r_pcf.stat().st_size,
                "pion_pcf_bytes": p_pcf.stat().st_size,
                "required_kind": required_kind,
                "rust_transformed_segs": r_count,
                "pion_transformed_segs": p_count,
                "rust_to_pion": "PASS",
                "pion_to_rust": "PASS",
            }
            results["fixtures_roundtrip"].append(entry)
            print(
                f"  [PASS] {rel}: orig={len(orig)}B rust_pcf={entry['rust_pcf_bytes']}B (segs={r_count}) "
                f"pion_pcf={entry['pion_pcf_bytes']}B (segs={p_count})"
            )

        # 5. Legacy v1 fixtures/pdf-v1-{0,1,2}.pcf decoded by BOTH Rust and Pion
        print("=== 5. Legacy v1 PCF2 Fixtures (fixtures/pdf-v1-{0,1,2}.pcf) ===")
        for idx in range(3):
            pcf_path = args.fixtures_dir / f"pdf-v1-{idx}.pcf"
            pdf_path = args.fixtures_dir / f"pdf-v1-{idx}.pdf"
            expected_sha = sha256_bytes(pdf_path.read_bytes())
            r_out = tmp / f"v1_{idx}.rust.pdf"
            p_out = tmp / f"v1_{idx}.pion.pdf"
            run_cli(args.rust_bin, ["decode", str(pcf_path), str(r_out)])
            run_cli(args.pion_bin, ["decode", str(pcf_path), str(p_out)])
            require(sha256_bytes(r_out.read_bytes()) == expected_sha, f"pdf-v1-{idx}.pcf Rust decode mismatch")
            require(sha256_bytes(p_out.read_bytes()) == expected_sha, f"pdf-v1-{idx}.pcf Pion decode mismatch")
            segs = parse_pcf2_segments(pcf_path.read_bytes())
            seg_kinds = [s[0] for s in segs]
            require(seg_kinds == [0, 0, 0], f"pdf-v1-{idx}.pcf unexpected kinds {seg_kinds}")
            results["legacy_v1_pcf"].append(
                {"fixture": f"pdf-v1-{idx}.pcf", "segment_kinds": seg_kinds, "rust": "PASS", "pion": "PASS"}
            )
            print(f"  [PASS] pdf-v1-{idx}.pcf: segment_kinds={seg_kinds} Rust=PASS Pion=PASS")

    if args.json_out:
        args.json_out.parent.mkdir(parents=True, exist_ok=True)
        args.json_out.write_text(json.dumps(results, indent=2) + "\n")

    print("\nALL INTEROP & FIXTURE CHECKS PASSED!")
    return 0


if __name__ == "__main__":
    sys.exit(main())
