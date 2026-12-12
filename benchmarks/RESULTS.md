# Rust vs Pion Benchmark & Interoperability Results

Generated directly from `interop.json` and `bench.json` by `benchmarks/render_results.py`.

## Environment

- **OS / Platform**: `Linux-6.12.121+deb13-amd64-x86_64-with-glibc2.41`
- **CPU**: 16× `x86_64` (`AMD Ryzen 7 PRO 8845HS w/ Radeon 780M Graphics`)
- **Host Load Average (1m / 5m / 15m at start)**: `62.37, 46.47, 33.12`
- **CPU Pinning**: `taskset -c 0`
- **Rust**: `rustc 1.100.0 (0ef1bc386 2026-11-09)` / `cargo 1.100.0 (3acc79c0c 2026-11-05)` (`--release --locked`, `opt-level = 3`, `lto = "thin"`)
- **Pion**: `pionc 0.1.0 (amd64_sysv, abi pionc-v0.41, self-hosted)` (`--release`)
- **Python**: `Python 3.13.5`
- **Command**: `bash benchmarks/run.sh --warmup 2 --rounds 15 --slow-rounds 11 --render-results`
- **Methodology**: Strictly interleaved alternating rounds (`R/P` on even rounds, `P/R` on odd rounds), 2 warmup rounds + 15 measured rounds (11 rounds for >500 ms workloads). Timing measures in-process codec execution (`Instant::now()` in Rust, `clock_monotonic_us()` in Pion), excluding process startup and file I/O. Every workload enforces SHA-256 verification (including decoded RGBA pixel SHA-256 for `display`).
- **Throughput & Peak RSS Notes**: Throughput (`MiB/s`) is normalized to the source/original input byte size (`input_bytes / (1024^2) / median_s`) for encode, decode, and display alike. Rust Peak RSS is read from `/proc/self/status` (`VmHWM`). Pion Peak RSS is reported as `N/A` because Pion's `fs_read_bytes` reads 0 bytes from 0-size `/proc` pseudo-files, and Linux `wait4` `ru_maxrss` is floored by the parent Python harness RSS.

## 1. Cross-Language PCF2 Interoperability

### 1.1 Bidirectional PCF2 Wire Interop (`Rust -> Pion` and `Pion -> Rust`)

Every case below verified exact `SHA-256(decode(encode(x))) == SHA-256(x)` in both directions and exact expected `SegmentKind` tags. `Wire Exact` indicates whether both encoders emit byte-identical PCF2 containers (`YES` for deterministic framing, LZ4HC, bzip2, base64, and nested containers; `NO` where `preflate-rs` or `lepton_jpeg` correction/partition headers legitimately differ while decoding byte-identically). `pdf_flate_legacy_read` (kind `9`) verifies cross-language decoding of legacy `PdfFlate` segments. All `bzip2` cases additionally verified **0 penalty bytes** in both encoders.

| Case | Original (B) | Rust PCF2 (B) | Pion PCF2 (B) | Segment Kinds | Wire Exact | Rust -> Pion | Pion -> Rust |
| --- | ---: | ---: | ---: | --- | :---: | :---: | :---: |
| `lit` | 992 | 1,017 | 1,017 | `[0]` | YES | PASS | PASS |
| `dflt_L6` | 136 | 11,319 | 11,319 | `[1]` | YES | PASS | PASS |
| `zlib_L1` | 189 | 11,327 | 11,327 | `[2]` | YES | PASS | PASS |
| `zlib_L6` | 142 | 11,325 | 11,325 | `[2]` | YES | PASS | PASS |
| `zlib_L9` | 142 | 11,325 | 11,325 | `[2]` | YES | PASS | PASS |
| `gzip_L6` | 154 | 11,338 | 11,338 | `[3]` | YES | PASS | PASS |
| `base64_case0_uniform` | 127 | 150 | 150 | `[7]` | YES | PASS | PASS |
| `base64_case1_last_short` | 125 | 151 | 151 | `[7]` | YES | PASS | PASS |
| `base64_case2_irregular` | 127 | 154 | 154 | `[7]` | YES | PASS | PASS |
| `base64_nested_bzip2` | 157 | 1,892 | 1,892 | `[7]` | YES | PASS | PASS |
| `bzip2_L1_single` | 98 | 3,614 | 3,614 | `[8]` | YES | PASS | PASS |
| `bzip2_L6_single` | 98 | 3,614 | 3,614 | `[8]` | YES | PASS | PASS |
| `bzip2_L9_single` | 98 | 3,614 | 3,614 | `[8]` | YES | PASS | PASS |
| `bzip2_L1_multiblock` | 1,786 | 130,033 | 130,033 | `[8]` | YES | PASS | PASS |
| `unityfs_v1_10_0_l12` | 4,115 | 49,334 | 49,334 | `[0, 11, 0, 11, 11, 11]` | YES | PASS | PASS |
| `unityfs_v1_9_1_l12` | 4,115 | 49,334 | 49,334 | `[0, 11, 0, 11, 11, 11]` | YES | PASS | PASS |
| `unityfs_r131_l16` | 4,103 | 49,312 | 49,312 | `[0, 11, 11, 11, 11]` | YES | PASS | PASS |
| `nested_bzip2_segment` | 98 | 3,639 | 3,639 | `[6]` | YES | PASS | PASS |
| `jpg_mjpg_no_dht` | 144 | 521 | 496 | `[5]` | NO | PASS | PASS |
| `pdf_stream_predictor` | 192 | 445 | 445 | `[0, 10, 0]` | YES | PASS | PASS |
| `pdf_flate_legacy_read` | 142 | 11,327 | 11,327 | `[9]` | YES | PASS | PASS |

### 1.2 Byte-Exact LZ4HC Output Match (`Rust == Pion`)

| Compressor | Input (B) | Compressed Output (B) | SHA-256 (`Rust == Pion`) |
| --- | ---: | ---: | --- |
| `v1_10_0_l12` | 262,144 | 18,098 | `5370ac40d93f8e08c9253f7ed77ef3310ffba87f6f8de8f64f9b145212de7838` |
| `v1_9_1_l12` | 262,144 | 18,098 | `5370ac40d93f8e08c9253f7ed77ef3310ffba87f6f8de8f64f9b145212de7838` |
| `r131_l16` | 262,144 | 18,136 | `6c6a7c1c67ef6cc995fa72faad5bb80911b52f7de2b0e1e180d490b24952a88e` |

### 1.3 PNG + WebP Lossless (`enable_png_webp=true`)

Both encoders emit `[Lit, PngIdat(webp), Lit]` (`[0, 4, 0]`) and pass bidirectional `Rust -> Pion` and `Pion -> Rust` byte-exact `decode_bytes` roundtrip (including RGB preservation under `alpha == 0`) via shared `preflate-rs 0.7.6` corrections, and `decode_image_for_display` also interoperates bidirectionally (`Rust->Rust == Rust->Pion` and `Pion->Pion == Pion->Rust` byte-for-byte, with decoded RGBA/RGB pixel SHA-256 verified against source pixels).

| Case | Original PNG (B) | Rust PCF2 (B) | Pion PCF2 (B) | Rust -> Pion | Pion -> Rust | R->P Display WebP (B) | P->R Display WebP (B) | Pixels SHA-256 |
| --- | ---: | ---: | ---: | :---: | :---: | ---: | ---: | :---: |
| `png_rgb_64x64` | 526 | 298 | 304 | PASS | PASS | 50 | 56 | PASS |
| `png_rgba_alpha0_64x64` | 2,061 | 448 | 438 | PASS | PASS | 226 | 216 | PASS |
| `png_rgba_iccp_64x64` | 2,108 | 495 | 485 | PASS | PASS | 384 | 374 | PASS |

### 1.4 Shared `fixtures/` Roundtrip & Legacy v1 PCF2 Containers

All shared fixtures passed exact SHA-256 roundtrip in both Rust and Pion with required non-literal segment kinds verified. Note that `fixtures/pdf-v1-{0,1,2}.pcf` are legacy v1 containers with `[0, 0, 0]` (`Lit`) segments and decode identically to `fixtures/pdf-v1-{0,1,2}.pdf` in both languages.

| Fixture | Original (B) | Rust PCF2 (B) | Pion PCF2 (B) | Transformed Segs (R / P) | Rust -> Pion | Pion -> Rust |
| --- | ---: | ---: | ---: | :---: | :---: | :---: |
| `minimal.jpg` | 222 | 236 | 229 | 1 / 1 | PASS | PASS |
| `minimal.png` | 68 | 143 | 143 | 1 / 1 | PASS | PASS |
| `pdf-v1-0.pdf` | 140 | 200 | 200 | 1 / 1 | PASS | PASS |
| `pdf-v1-1.pdf` | 213 | 275 | 275 | 1 / 1 | PASS | PASS |
| `pdf-v1-2.pdf` | 140 | 200 | 200 | 1 / 1 | PASS | PASS |
| `qpdf/filter-abbreviation.pdf` | 743 | 1,055 | 1,055 | 3 / 3 | PASS | PASS |
| `qpdf/jpeg-qstream.pdf` | 1,156 | 1,230 | 1,230 | 1 / 1 | PASS | PASS |
| `qpdf/image-streams-small.pdf` | 21,748 | 22,048 | 22,020 | 10 / 10 | PASS | PASS |
| `qpdf/image-streams.pdf` | 2,970,696 | 1,430,380 | 1,430,327 | 5 / 5 | PASS | PASS |

- Legacy v1 containers (`pdf-v1-0.pcf`, `pdf-v1-1.pcf`, `pdf-v1-2.pcf`, segment kinds `[0, 0, 0]`): **PASS** in both Rust and Pion.

## 2. Head-to-Head Rust (`--release`) vs Pion (`--release`) Benchmarks

> **Host-Contention Caveat:** These timings were collected on a shared, loaded VM (1m load average `62.37` on `16` vCPU). Absolute latencies and Pion/Rust ratios are indicative and can vary noticeably across runs under host contention; run `bash benchmarks/run.sh --render-results` (optionally with `--pin-cpu none`) on an idle host for authoritative measurements.

Ratio is `Pion median / Rust median` (`< 1.00x` means Pion is faster; `> 1.00x` means Rust is faster). Output columns report whole PCF2 container size for `encode`, restored original size for `decode`, raw compressed block size for `lz4hc`, and extracted WebP size for `display`.

| Workload | Op | Input (B) | Rust Med / Min / P95 (ms) | Rust (MiB/s) | Rust RSS (MiB) | Pion Med / Min / P95 (ms) | Pion (MiB/s) | Pion RSS (MiB) | Ratio (P/R) | Output R / P (B) | Notes |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| `lz4hc/v1_10_0_l12` | compress | 4,194,304 | 456.29 / 389.16 / 498.38 | 8.77 | 7.54 | 1292.73 / 1066.84 / 1493.94 | 3.09 | N/A | 2.83x | 216,437 / 216,437 | byte-exact match |
| `lz4hc/v1_9_1_l12` | compress | 4,194,304 | 379.63 / 315.05 / 406.45 | 10.54 | 7.46 | 1041.68 / 910.62 / 1215.08 | 3.84 | N/A | 2.74x | 216,437 / 216,437 | byte-exact match |
| `lz4hc/r131_l16` | compress | 4,194,304 | 100.50 / 79.01 / 158.22 | 39.80 | 7.26 | 230.38 / 184.86 / 264.01 | 17.36 | N/A | 2.29x | 217,214 / 217,214 | byte-exact match |
| `unityfs/v6_4m` | encode | 225,523 | 436.51 / 380.50 / 502.08 | 0.49 | 11.54 | 1538.70 / 1249.59 / 2042.48 | 0.14 | N/A | 3.52x | 4,195,017 / 4,195,017 |  |
| `unityfs/v6_4m` | decode | 225,523 | 424.38 / 369.01 / 484.28 | 0.51 | 8.09 | 1184.74 / 1100.60 / 1337.02 | 0.18 | N/A | 2.79x | 225,523 / 225,523 |  |
| `zlib/L1_2m` | encode | 75,795 | 38.43 / 28.86 / 75.08 | 1.88 | 8.34 | 124.84 / 97.48 / 348.44 | 0.58 | N/A | 3.25x | 2,097,270 / 2,097,270 |  |
| `zlib/L1_2m` | decode | 75,795 | 12.76 / 9.57 / 37.57 | 5.67 | 12.21 | 41.36 / 26.57 / 90.36 | 1.75 | N/A | 3.24x | 75,795 / 75,795 |  |
| `zlib/L6_2m` | encode | 65,762 | 85.81 / 64.86 / 125.50 | 0.73 | 8.11 | 275.39 / 239.95 / 400.37 | 0.23 | N/A | 3.21x | 2,097,395 / 2,097,395 |  |
| `zlib/L6_2m` | decode | 65,762 | 19.73 / 14.79 / 36.31 | 3.18 | 12.18 | 60.24 / 50.27 / 75.37 | 1.04 | N/A | 3.05x | 65,762 / 65,762 |  |
| `zlib/L9_2m` | encode | 64,502 | 97.12 / 79.08 / 234.51 | 0.63 | 8.07 | 299.88 / 260.49 / 405.00 | 0.21 | N/A | 3.09x | 2,098,205 / 2,098,205 |  |
| `zlib/L9_2m` | decode | 64,502 | 18.52 / 14.32 / 22.05 | 3.32 | 12.07 | 58.29 / 51.74 / 93.38 | 1.06 | N/A | 3.15x | 64,502 / 64,502 |  |
| `gzip/L6_2m` | encode | 65,774 | 80.25 / 69.95 / 88.31 | 0.78 | 8.21 | 331.98 / 243.44 / 359.74 | 0.19 | N/A | 4.14x | 2,097,408 / 2,097,408 |  |
| `gzip/L6_2m` | decode | 65,774 | 17.87 / 14.62 / 23.67 | 3.51 | 12.41 | 55.72 / 47.39 / 70.43 | 1.13 | N/A | 3.12x | 65,774 / 65,774 |  |
| `bzip2/L6_512k` | encode | 8,066 | 67.66 / 57.61 / 101.61 | 0.11 | 8.19 | 184.63 / 147.41 / 217.79 | 0.04 | N/A | 2.73x | 524,321 / 524,321 |  |
| `bzip2/L6_512k` | decode | 8,066 | 60.63 / 49.62 / 80.97 | 0.13 | 8.57 | 151.75 / 131.25 / 161.49 | 0.05 | N/A | 2.50x | 8,066 / 8,066 |  |
| `bzip2/L9_512k` | encode | 8,066 | 66.83 / 51.51 / 90.17 | 0.12 | 8.29 | 165.45 / 134.96 / 181.05 | 0.05 | N/A | 2.48x | 524,321 / 524,321 |  |
| `bzip2/L9_512k` | decode | 8,066 | 51.09 / 41.95 / 59.06 | 0.15 | 8.66 | 131.29 / 103.76 / 158.70 | 0.06 | N/A | 2.57x | 8,066 / 8,066 |  |
| `png_webp/rgba_512x512` | encode | 344,513 | 180.00 / 120.47 / 201.38 | 1.83 | 22.55 | 312.36 / 161.59 / 365.98 | 1.05 | N/A | 1.74x | 5,948 / 28,314 |  |
| `png_webp/rgba_512x512` | decode | 344,513 | 16.50 / 15.65 / 19.48 | 19.91 | 8.55 | 44.59 / 38.98 / 51.10 | 7.37 | N/A | 2.70x | 344,513 / 344,513 |  |
| `png_webp/rgba_512x512` | display | 344,513 | 0.009 / 0.006 / 0.021 | 35712.30 | 3.48 | 0.094 / 0.066 / 0.125 | 3480.44 | N/A | 10.44x | 4,684 / 27,046 | RGBA pixels + cross-lang display verified |
| `jpeg/minimal_222b` | encode | 222 | 0.172 / 0.140 / 0.251 | 1.23 | 5.32 | 2.84 / 2.55 / 3.26 | 0.07 | N/A | 16.53x | 236 / 229 | segs R=1 P=1 |
| `jpeg/minimal_222b` | decode | 222 | 0.080 / 0.059 / 0.111 | 2.66 | 5.04 | 0.926 / 0.766 / 1.06 | 0.23 | N/A | 11.58x | 222 / 222 | segs R=1 P=1 |
| `jpeg/pdf_extracted` | encode | 3,650 | 3.58 / 3.07 / 4.96 | 0.97 | 6.26 | 27.07 / 24.30 / 31.15 | 0.13 | N/A | 7.55x | 951 / 923 | segs R=1 P=1 |
| `jpeg/pdf_extracted` | decode | 3,650 | 2.29 / 1.81 / 4.04 | 1.52 | 6.07 | 9.88 / 8.84 / 12.05 | 0.35 | N/A | 4.31x | 3,650 / 3,650 | segs R=1 P=1 |
| `pdf/image-streams-small` | encode | 21,748 | 18.89 / 16.11 / 24.38 | 1.10 | 7.00 | 20.49 / 18.79 / 29.26 | 1.01 | N/A | 1.08x | 22,048 / 22,020 | segs R=10 P=10 |
| `pdf/image-streams-small` | decode | 21,748 | 0.700 / 0.662 / 1.06 | 29.63 | 5.46 | 1.86 / 1.16 / 2.04 | 11.17 | N/A | 2.65x | 21,748 / 21,748 | segs R=10 P=10 |
| `pdf/image-streams_2.97m` | encode | 2,970,696 | 38.91 / 33.76 / 48.48 | 72.81 | 14.00 | 112.95 / 106.06 / 134.84 | 25.08 | N/A | 2.90x | 1,430,380 / 1,430,327 | segs R=5 P=5 |
| `pdf/image-streams_2.97m` | decode | 2,970,696 | 13.38 / 11.26 / 27.41 | 211.68 | 10.39 | 43.23 / 38.90 / 53.64 | 65.54 | N/A | 3.23x | 2,970,696 / 2,970,696 | segs R=5 P=5 |
| `base64/mime_zlib` | encode | 90,029 | 71.54 / 57.59 / 88.47 | 1.20 | 10.27 | 233.31 / 190.07 / 281.49 | 0.37 | N/A | 3.26x | 2,097,471 / 2,097,471 |  |
| `base64/mime_zlib` | decode | 90,029 | 16.81 / 13.87 / 32.25 | 5.11 | 16.30 | 47.99 / 38.73 / 53.18 | 1.79 | N/A | 2.85x | 90,029 / 90,029 |  |
