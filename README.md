# precomp2

[![CI](https://github.com/darkskygit/precomp2/actions/workflows/ci.yml/badge.svg)](https://github.com/darkskygit/precomp2/actions/workflows/ci.yml)
[![Crates.io](https://img.shields.io/crates/v/precomp2.svg)](https://crates.io/crates/precomp2)
[![License](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](LICENSE)

`precomp2` is a reversible preprocessing library for compressed and container data, implemented in both **Rust** (`rust/`) and **pure Pion** (`pion/`). It transforms recognizable streams into PCF2 segments that outer compressors can compress more effectively, then restores the original bytes identically.

The project is inspired by [precomp-cpp](https://github.com/schnaader/precomp-cpp) and [preflate-rs](https://github.com/microsoft/preflate-rs).

## Implementations

| Aspect | Rust (`rust/`) | Pure Pion (`pion/packages/precomp2`) |
| --- | --- | --- |
| **Targets** | Native (`#![forbid(unsafe_code)]`) | Native & **Wasm32** (`--target wasm32 --no-main`) |
| **Runtime / FFI** | Rust std + Tokio async decode (`libwebp-sys` C bindings for WebP) | **100% pure Pion**, zero C/FFI, zero `World` dependency |
| **Codec stack** | `base64`, `bzip2`, `flate2`, `preflate-rs`, `lepton_jpeg`, `lz4_flex`, `webp` | [`AFK-surf/pion-packages`](https://github.com/AFK-surf/pion-packages) (`base64`, `bzip2`, `flate`, `lepton`, `preflate`, `webp`) + built-in LZ4HC |
| **API parity** | `probe_header`, `encode_bytes`, `encode_bytes_with_stats`, `decode_bytes` (incl. `recover`), `decode_async`, `decode_image_for_display`, `analyze_unityfs` | `probe_header`, `encode_bytes`, `encode_bytes_with_stats`, `decode_bytes` (incl. `recover`), `decode_image_for_display`, `analyze_unityfs` |

## Supported Formats & Cross-Language Interoperability

Both implementations share the same **PCF2** container framing (`SegmentKind` tags, varints, recursion depth/output budgets, and legacy v1 containers):

| Format / Container | PCF2 Segment Kind(s) | Rust | Pion | Rust ↔ Pion Wire Interop |
| --- | --- | :---: | :---: | --- |
| Raw / nested data | `Lit` (0), `Nested` (6) | ✅ | ✅ | **Byte-exact bidirectional** |
| Base64 (all 3 line layouts + MIME) | `Base64` (7) | ✅ | ✅ | **Byte-exact bidirectional** |
| bzip2 (single & multi-block) | `Bzip2` (8) | ✅ | ✅ | **Byte-exact bidirectional** (0-penalty parity with `libbz2-rs-sys`) |
| UnityFS (LZ4HC `V1_10_0_L12`, `V1_9_1_L12`, `R131_L16`) | `UnityFs` (11) | ✅ | ✅ | **Byte-exact bidirectional** (SHA-256 identical LZ4HC blocks) |
| Legacy v1 PCF2 (`Lit` containers) | `Lit` (0) | ✅ | ✅ | **Byte-exact bidirectional** (`fixtures/pdf-v1-{0,1,2}.pcf`) |
| PNG (`IDAT` + lossless WebP pixel carrier) | `PngIdat` (4) | ✅ | ✅ | **Byte-exact bidirectional** (`decode_bytes` + `decode_image_for_display`) |
| DEFLATE / zlib / gzip / ZIP / SWF | `Dflt` (1), `Zlib` (2), `Gzip` (3) | ✅ | ✅ | **Byte-exact bidirectional** (`preflate-rs 0.7` wire format) |
| JPEG (incl. MJPG without DHT) | `Jpg` (5) | ✅ | ✅ | **Lossless bidirectional** (Dropbox Lepton v1 `0xCF 0x84` wire format, with encoder-specific payloads) |
| PDF streams (Flate, DCT, ASCIIHex/85, predictors, legacy BMP) | `PdfFlate` (9, legacy read), `PdfStream` (10) | ✅ | ✅ | **Byte-exact bidirectional** (`decode_bytes` across all PDF stream variants) |

ZIP/EPUB/CBZ entries use the archive directory, including ZIP64 and data descriptors. Deflated entries use the DEFLATE transform. Stored JPEG and PNG entries, UMD zlib and image blocks, and image or zlib payloads at supported Palm Database record boundaries reuse the same codecs. Unsupported payloads and gaps stay literal.

## Repository Layout

- `rust/`: Reference Rust crate (`precomp2`, `#![forbid(unsafe_code)]`), including `tests/lz4-reference`, `examples/`, `fuzz/`, and `tools/lz4-matrix/`.
- `pion/`: Pure-Pion workspace (`packages/precomp2`), pulling `base64`, `bzip2`, `flate`, `lepton`, `preflate`, `slices`, `webp`, and `zip` directly from [`AFK-surf/pion-packages`](https://github.com/AFK-surf/pion-packages).
- `fixtures/`: Shared binary test fixtures (JPEG, PNG, legacy v1 PCF2, and `qpdf` PDFs).
- `benchmarks/`: Head-to-head Rust (`--release`) vs Pion (`--release`) benchmark suite and cross-language PCF2 interoperability harness (`benchmarks/run.sh`, `benchmarks/RESULTS.md`).

## Usage

### Rust

Add `precomp2` to your `Cargo.toml`:

```toml
[dependencies]
precomp2 = "0.3.2"
```

```rust
use precomp2::{DecodeConfig, EncodeConfig};

fn main() -> precomp2::Result<()> {
    let input = b"payload";
    let encoded = precomp2::encode_bytes(input, &EncodeConfig::default())?;
    let decoded = precomp2::decode_bytes(&encoded, &DecodeConfig::default())?;

    assert_eq!(decoded, input);
    Ok(())
}
```

### Pure Pion (Native & Wasm32)

The Pion package under `pion/packages/precomp2` is 100% pure Pion with zero `World` or C/FFI dependencies and compiles cleanly to both native binaries and standalone `wasm32` modules.

Add it to your `pion.toml`:

```toml
[dependencies]
precomp2 = { git = "https://github.com/darkskygit/precomp2.git", subdir = "pion/packages/precomp2" }
```

```pion
import "precomp2"

pub fn roundtrip(input : Bytes) -> Result[Bytes, precomp2::Error] {
  let encoded = match precomp2::encode_bytes(input, precomp2::EncodeConfig::default()) {
    Ok(bytes) => bytes
    Err(err) => return Err(err)
  }
  precomp2::decode_bytes(encoded, precomp2::DecodeConfig::default())
}

pub fn fast_preview(pcf2 : Bytes) -> Result[Option[Bytes], precomp2::Error] {
  precomp2::decode_image_for_display(pcf2, precomp2::DecodeConfig::default())
}
```

Compile directly to Wasm32 without host bindings:

```sh
pionc build --target wasm32 --no-main -o /tmp/precomp2.wasm pion/packages/precomp2
```

### Streaming

Rust `encode_reader` accepts a seekable reader and a writer. Pion `encode_to_sink` accepts the source length, a positioned read callback, and a sink callback. Seekable input lets the encoder read ZIP directories and resolve PDF indirect references without loading the whole book. Use `encode_reader_with_limit` or `encode_to_sink_with_limit` to change the default 16 MiB per-segment transform limit. Oversized payloads stay literal in chunks of at most 64 KiB. The encoder also checks the decoder's frame-size limits before committing a transform. ZIP parsing caps the directory at 100,000 entries and 16 MiB of metadata. PDF scanning caps its retained object and stream metadata before transforming any payloads.

Rust `decode_reader` and Pion `decode_reader_to_sink` read sequentially and emit decoded output immediately. Literal segments are copied in chunks. A transformed segment is buffered for reconstruction and checked against its declared original size. The sink can forward output to a Zstandard stream, and a Zstandard decoder can supply bytes to the sequential PCF2 reader. Stream operations may emit bytes before returning an error. Use buffered decoding for recovery mode.

`decode_one_segment` restores an independently located segment without decoding earlier segments. A standalone encoded JPEG still carries the PCF2 header and segment framing.

### Header probes and encoding options

`probe_header` examines up to 68 bytes and reports `Supported(format)`, `Incompressible(format)`, or `Unknown`. Use `precomp2::PROBE_BYTES` in Rust and `precomp2::probe_bytes` in Pion to size the prefix. A recognized header indicates a likely format. The encoder still validates the input and preserves literal bytes when a transform cannot be applied. `HeaderProbe::should_preprocess` also checks whether the format's codec is enabled.

Audio and video header hints classified as `Incompressible` include ISO Base Media, Ogg, FLAC, Matroska, AVI, FLV, ASF, MP3, AAC (ADTS), MPEG Program Stream, RealMedia, Monkey's Audio, WavPack, AMR, Musepack, and True Audio. WAVE and AIFF headers return `Unknown`.

Set `EncodeConfig.fast_check` to require a supported header for top-level preprocessing in both buffered and streaming encoders. With this setting, unknown inputs and formats such as CHM and DjVu go directly to literals. The default is `false`, which keeps the full candidate search for headerless formats such as raw DEFLATE and Base64, even when their first bytes resemble another format.

`EncodeConfig.enable_jpeg` defaults to `true`. Set it to `false` to skip Lepton for standalone JPEGs and JPEGs in ZIP containers and ebook records. PDF DCT streams follow `enable_pdf_dct` independently. PNG IDAT preprocessing remains available with `enable_png_webp` disabled.

Start from `EncodeConfig::default()` and override the fields you need so your configuration can pick up defaults for new options.

## Build & Test

### Rust

`cargo test` requires a C compiler to build the vendored `liblz4` releases in `rust/tests/lz4-reference`:

```sh
cargo test --workspace
PRECOMP2_UNITYFS_FILES=list.txt cargo test --release --test unityfs_roundtrip -- --ignored --nocapture
cargo +nightly fuzz run lz4_reference   # see rust/fuzz/README.md
```

### Pion

Requires [`pionc`](https://github.com/AFK-surf/pion):

```sh
pionc fmt --check pion
pionc check --json pion
pionc test --json pion
pionc build --target wasm32 --no-main -o /tmp/precomp2.wasm pion/packages/precomp2
```

## Benchmarks (Rust vs Pion)

Measured on Linux x86_64 (`--release`, `taskset -c 0`, 2 warmup + 15 interleaved rounds / 11 rounds for >500 ms workloads, mandatory SHA-256 verification). See [`benchmarks/RESULTS.md`](benchmarks/RESULTS.md) for the full report and cross-language interoperability matrix.

> **Note:** The committed timings below were collected on a shared, loaded host (1m load average `62.37` on `16` vCPU), so absolute latencies and Pion/Rust ratios are indicative and can vary noticeably under contention. Run `bash benchmarks/run.sh --render-results` on an idle host for authoritative measurements.

| Workload | Op | Rust Median (ms) | Pion Median (ms) | Ratio (Pion / Rust) |
| --- | --- | ---: | ---: | ---: |
| `lz4hc/v1_10_0_l12` (4 MiB) | compress | 456.29 | 1292.73 | 2.83x |
| `unityfs/v6_4m` (4 MiB) | encode / decode | 436.51 / 424.38 | 1538.70 / 1184.74 | 3.52x / 2.79x |
| `zlib/L6_2m` (2 MiB) | encode / decode | 85.81 / 19.73 | 275.39 / 60.24 | 3.21x / 3.05x |
| `bzip2/L6_512k` (512 KiB) | encode / decode | 67.66 / 60.63 | 184.63 / 151.75 | 2.73x / 2.50x |
| `png_webp/rgba_512x512` | encode / decode | 180.00 / 16.50 | 312.36 / 44.59 | 1.74x / 2.70x |
| `jpeg/pdf_extracted` | encode / decode | 3.58 / 2.29 | 27.07 / 9.88 | 7.55x / 4.31x |
| `pdf/image-streams.pdf` (2.97 MB, segs R=5/P=5) | encode / decode | 38.91 / 13.38 | 112.95 / 43.23 | 2.90x / 3.23x |

Run interop checks and benchmarks locally:

```sh
bash benchmarks/run.sh --interop
bash benchmarks/run.sh --render-results
```

## Status

This project is early-stage. The on-disk PCF2 format should be treated as unstable until a 1.0 release.

## License

Licensed under the Apache License, Version 2.0.
