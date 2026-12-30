use precomp2::{
  EncodeConfig,
  FormatHint::*,
  HeaderProbe::{Incompressible, Supported, Unknown},
  PROBE_BYTES, Pcf2File, Pcf2Segment, encode_bytes, probe_header,
};

#[test]
fn probe_classifies_complete_and_truncated_headers_and_fast_check_keeps_compressed_bytes_literal() {
  let config = EncodeConfig {
    fast_check: true,
    ..EncodeConfig::default()
  };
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
    (b"RIFF\0\0\0\0AVI ", Incompressible(Avi)),
    (b"FLV\x01", Incompressible(Flv)),
    (
      b"\x30\x26\xb2\x75\x8e\x66\xcf\x11\xa6\xd9\x00\xaa\x00\x62\xce\x6c",
      Incompressible(Asf),
    ),
    (b"ID3\x02\0\0\0\0\0\0", Incompressible(Mp3)),
    (b"ID3\x03\0\0\0\0\0\0", Incompressible(Mp3)),
    (b"ID3\x04\0\x10\0\0\x01\x7f", Incompressible(Mp3)),
    (b"\xff\xfb\x90\x64", Incompressible(Mp3)),
    (b"\xff\xf3\x10\x64", Incompressible(Mp3)),
    (b"\xff\xfd\x90\x64", Incompressible(Mp3)),
    (b"\xff\xf1\x50\x80\x01\x1f\xfc", Incompressible(Aac)),
    (b"\xff\xf9\x70\0\0\xe0\xfc", Incompressible(Aac)),
    (b"\0\0\x01\xba\x44", Incompressible(MpegPs)),
    (b"\0\0\x01\xba\x21", Incompressible(MpegPs)),
    (b".RMF\0\0", Incompressible(RealMedia)),
    (b"MAC \xd8\x0e", Incompressible(Ape)),
    (b"MAC \x88\x13", Incompressible(Ape)),
    (b"wvpk", Incompressible(WavPack)),
    (b"#!AMR\n", Incompressible(Amr)),
    (b"#!AMR-WB\n", Incompressible(Amr)),
    (b"MPCK", Incompressible(Musepack)),
    (b"MP+\x07", Incompressible(Musepack)),
    (b"MP+\x17", Incompressible(Musepack)),
    (b"TTA1", Incompressible(TrueAudio)),
  ];
  for &(magic, expected) in cases {
    assert_eq!(probe_header(magic), expected, "{magic:?}");
    for end in 0..magic.len() {
      assert_eq!(probe_header(&magic[..end]), Unknown, "{magic:?} at {end}");
    }
    let mut input = magic.to_vec();
    input.resize(256, 0);
    let probe = probe_header(&input);
    assert_eq!(probe, expected, "{magic:?} with trailing bytes");
    if matches!(expected, Incompressible(_)) {
      assert!(!probe.should_preprocess(&config), "{magic:?}");
      let wire = encode_bytes(&input, &config).expect("encode compressed input");
      let file = Pcf2File::decode(wire.as_slice()).expect("decode PCF2 framing");
      assert_eq!(file.segments, [Pcf2Segment::lit(input)], "{magic:?}");
    }
  }

  for tag in [b"TEXtREAd", b"BOOKMOBI", b"PNRdPPrs", b"zTXTGPLm"] {
    let mut header = [0; 128];
    header[60..PROBE_BYTES].copy_from_slice(tag);
    for end in 0..PROBE_BYTES {
      assert_eq!(probe_header(&header[..end]), Unknown);
    }
    assert_eq!(probe_header(&header[..PROBE_BYTES]), Supported(PalmDb));
    assert_eq!(probe_header(&header), Supported(PalmDb));
    header.rotate_right(1);
    assert_eq!(probe_header(&header), Unknown);
  }
}

#[test]
fn probe_rejects_other_unity_pcm_text_and_invalid_compression_and_media_headers() {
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
    b"FORM\0\0\0\0AIFF",
    b"ftyp",
    b"BZh0",
    b"BZh:",
    b"\x78\x00", // FCHECK
    b"\x78\x20", // FDICT with valid FCHECK
    b"\x88\x1c", // CINFO exceeds 7
    b"FLV\x02",
    b"MAC address",
    b"MAC \xd7\x0e", // APE version 3799
    b"MAC \x89\x13", // APE version 5001
    b"ID3 tags",
    b"ID3v2 tag layout",
    b"ID3000,alice,42",
    b"ID3\x05\0\0\0\0\0\0",          // Unsupported ID3v2 major version
    b"ID3\x04\0\0\x80\0\0\0",        // Non-synchsafe ID3 size
    b"ID3\x04\0\x01\0\0\0\0",        // Reserved ID3 flags
    b"ID3\xff\0\0\0\0\0\0",          // Invalid ID3 version
    b"ID3\x04\xff\0\0\0\0\0",        // Invalid ID3 revision
    b"\xff\xeb\x90\x64",             // Reserved MPEG Audio version
    b"\xff\xf9\x90\x64",             // Reserved MPEG Audio layer
    b"\xff\xfb\x9c\x64",             // Reserved MPEG Audio sample rate
    b"\xff\xfb\x00\x64",             // Free-format MPEG Audio bitrate
    b"\xff\xfb\xf0\x64",             // Invalid MPEG Audio bitrate
    b"\xff\xfe\x41\x00",             // UTF-16 LE BOM followed by ASCII
    b"\xff\xfe\xe0\x7a",             // UTF-16 LE BOM followed by a CJK character
    b"\xff\xff\x90\x64",             // FF FF prefix with Layer I bits
    b"\xff\xf1\x74\x80\x01\x1f\xfc", // Reserved ADTS sample rate 13
    b"\xff\xf1\x7c\x80\x01\x1f\xfc", // Invalid ADTS sample rate 15
    b"\xff\xf1\x50\x80\0\xc0\xfc",   // ADTS frame length of six bytes
    b"\0\0\x01\xba\x40",             // Missing MPEG-2 pack marker
    b"\0\0\x01\xba\x20",             // Missing MPEG-1 pack marker
    b"MP+\x18",                      // Unsupported Musepack SV7 version
    b"MP+7 Mana Potion",
    b"MP+Gold",
  ] {
    assert_eq!(probe_header(prefix), Unknown, "{prefix:?}");
  }
}

#[test]
fn probe_keeps_palm_db_and_iso_bmff_priority_over_new_media_headers() {
  let mut palm = [0; PROBE_BYTES];
  palm[..10].copy_from_slice(b"ID3\x04\0\0\0\0\0\0");
  palm[60..].copy_from_slice(b"BOOKMOBI");
  assert_eq!(probe_header(&palm[..60]), Incompressible(Mp3));
  assert_eq!(probe_header(&palm), Supported(PalmDb));

  assert_eq!(probe_header(b"wvpkftyp"), Incompressible(IsoBmff));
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
