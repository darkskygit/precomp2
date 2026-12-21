use precomp2::{
  EncodeConfig,
  FormatHint::*,
  HeaderProbe::{Incompressible, Supported, Unknown},
  probe_header,
};

#[test]
fn probe_classifies_complete_magic_and_accepts_all_truncated_prefixes() {
  let cases: &[(&[u8], _)] = &[
    (b"PK\x03\x04", Supported(Zip)),
    (b"%PDF", Supported(Pdf)),
    (b"UnityFS\0", Supported(UnityFs)),
    (b"\x89PNG\r\n\x1a\n", Supported(Png)),
    (b"\xff\xd8\xff", Supported(Jpeg)),
    (b"\x1f\x8b", Supported(Gzip)),
    (b"BZh1", Supported(Bzip2)),
    (b"BZh9", Supported(Bzip2)),
    (b"CWS", Supported(Swf)),
    (b"\x89\x9b\x9a\xde", Supported(Umd)),
    (b"\x78\x01", Supported(Zlib)),
    (b"\x78\x5e", Supported(Zlib)),
    (b"\x78\x9c", Supported(Zlib)),
    (b"\x78\xda", Supported(Zlib)),
    (b"ITSF", Incompressible(Chm)),
    (b"AT&TFORM", Incompressible(DjVu)),
    (b"Rar!\x1a\x07", Incompressible(Rar)),
    (b"7z\xbc\xaf\x27\x1c", Incompressible(SevenZip)),
    (b"\x28\xb5\x2f\xfd", Incompressible(Zstd)),
    (b"\xfd7zXZ\0", Incompressible(Xz)),
    (b"\x04\x22\x4d\x18", Incompressible(Lz4)),
    (b"RIFF\0\0\0\0WEBP", Incompressible(WebP)),
    (b"GIF87a", Incompressible(Gif)),
    (b"GIF89a", Incompressible(Gif)),
    (b"\0\0\0\x18ftyp", Incompressible(IsoBmff)),
    (b"wOF2", Incompressible(Woff2)),
    (b"OggS", Incompressible(Ogg)),
    (b"fLaC", Incompressible(Flac)),
    (b"\x1a\x45\xdf\xa3", Incompressible(Matroska)),
  ];
  for &(magic, expected) in cases {
    assert_eq!(probe_header(magic), expected, "{magic:?}");
    for end in 0..magic.len() {
      assert_eq!(probe_header(&magic[..end]), Unknown, "{magic:?} at {end}");
    }
    let mut input = magic.to_vec();
    input.resize(256, 0xff);
    if expected == Supported(Zlib) {
      input[2] = 3;
    }
    assert_eq!(probe_header(&input), expected, "{magic:?} with trailing bytes");
  }

  for tag in [b"TEXtREAd", b"BOOKMOBI", b"PNRdPPrs", b"zTXTGPLm"] {
    let mut header = [0; 128];
    header[60..68].copy_from_slice(tag);
    for end in 0..68 {
      assert_eq!(probe_header(&header[..end]), Unknown);
    }
    assert_eq!(probe_header(&header[..68]), Supported(PalmDb));
    assert_eq!(probe_header(&header), Supported(PalmDb));
    header.rotate_right(1);
    assert_eq!(probe_header(&header), Unknown);
  }
}

#[test]
fn probe_rejects_other_unity_riff_text_and_invalid_compression_headers() {
  for prefix in [
    b"hello world".as_slice(),
    b"hCortex",
    b"eHh4eA==",
    b"\x03\0",
    b"UnityWeb\0",
    b"UnityRaw\0",
    b"UnityArchive\0",
    b"UnityFS!",
    b"RIFF\0\0\0\0WAVE",
    b"ftyp",
    b"BZh0",
    b"BZh:",
    b"\x78\x00", // FCHECK
    b"\x78\x20", // FDICT with valid FCHECK
    b"\x88\x1c", // CINFO exceeds 7
  ] {
    assert_eq!(probe_header(prefix), Unknown, "{prefix:?}");
  }
}

#[test]
fn probe_uses_jpeg_flag_and_keeps_png_eligible_without_webp() {
  let defaults = EncodeConfig::default();
  assert!(!defaults.fast_check);
  assert!(defaults.enable_jpeg);
  assert!(!defaults.enable_png_webp);
  let no_jpeg = EncodeConfig {
    enable_jpeg: false,
    ..defaults.clone()
  };
  assert!(Supported(Jpeg).should_preprocess(&defaults));
  assert!(!Supported(Jpeg).should_preprocess(&no_jpeg));
  assert!(Supported(Png).should_preprocess(&no_jpeg));
  assert!(!Incompressible(WebP).should_preprocess(&defaults));
  assert!(!Unknown.should_preprocess(&defaults));
}
