use super::{EncodeConfig, containers::ZIP_LOCAL_MAGIC, unityfs::UNITYFS_MAGIC};

/// Maximum prefix length needed by [`probe_header`], including the Palm
/// Database type and creator.
pub const PROBE_BYTES: usize = 68;

/// A format identified by its header bytes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FormatHint {
  Zip,
  Pdf,
  UnityFs,
  Png,
  Jpeg,
  Gzip,
  Bzip2,
  Swf,
  Umd,
  PalmDb,
  Zlib,
  Chm,
  DjVu,
  Rar,
  SevenZip,
  Zstd,
  Xz,
  Lz4,
  WebP,
  Gif,
  IsoBmff,
  Woff2,
  Ogg,
  Flac,
  Matroska,
  Avi,
  Flv,
  Asf,
  Mp3,
  Aac,
  MpegPs,
  RealMedia,
  Ape,
  WavPack,
  Amr,
  Musepack,
  TrueAudio,
}

/// Header classification for deciding whether to attempt preprocessing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HeaderProbe {
  /// A codec accepts this header. The full input may still stay literal.
  Supported(FormatHint),
  /// An already compressed format without a preprocessing codec.
  Incompressible(FormatHint),
  /// The prefix gives no recognized format.
  Unknown,
}

impl HeaderProbe {
  /// Whether this header identifies a codec enabled by the configuration.
  ///
  /// PNG remains eligible for IDAT preprocessing with WebP conversion disabled.
  pub fn should_preprocess(self, config: &EncodeConfig) -> bool {
    match self {
      Self::Supported(FormatHint::Jpeg) => config.enable_jpeg,
      Self::Supported(_) => true,
      Self::Incompressible(_) | Self::Unknown => false,
    }
  }

  pub(super) fn should_encode(self, config: &EncodeConfig, depth: u32) -> bool {
    if config.fast_check && depth == 0 {
      return self.should_preprocess(config);
    }
    self != Self::Supported(FormatHint::Jpeg) || config.enable_jpeg
  }
}

pub(super) fn has_palm_db_type(prefix: &[u8]) -> bool {
  matches!(prefix.get(60..68), Some(b"TEXtREAd" | b"BOOKMOBI" | b"PNRdPPrs" | b"zTXTGPLm"))
}

pub(super) const UMD_MAGIC: [u8; 4] = 0xDE9A9B89u32.to_le_bytes();

pub(super) fn has_zlib_header(input: &[u8]) -> bool {
  let [cmf, flg, ..] = input else { return false };
  cmf & 0x0f == 8 && cmf >> 4 <= 7 && flg & 0x20 == 0 && u16::from_be_bytes([*cmf, *flg]).is_multiple_of(31)
}

fn has_id3v2_header(prefix: &[u8]) -> bool {
  let [b'I', b'D', b'3', version, revision, flags, size0, size1, size2, size3, ..] = prefix else {
    return false;
  };
  *version < 0xff && *revision < 0xff && flags & 0x0f == 0 && (size0 | size1 | size2 | size3) < 0x80
}

fn has_mpeg_audio_header(prefix: &[u8]) -> bool {
  let [0xff, frame, audio, _, ..] = prefix else { return false };
  let version = (frame >> 3) & 3;
  let layer = (frame >> 1) & 3;
  let bitrate_index = audio >> 4;
  let sample_rate_index = (audio >> 2) & 3;
  // Layer I sync bytes overlap the UTF-16 LE BOM and FF FF padding.
  frame & 0xe0 == 0xe0 && version != 1 && matches!(layer, 1 | 2) && (1..=14).contains(&bitrate_index) && sample_rate_index != 3
}

fn has_adts_header(prefix: &[u8]) -> bool {
  let [0xff, frame, audio, len_hi, len_mid, len_lo, _, ..] = prefix else {
    return false;
  };
  let sample_rate_index = (audio >> 2) & 0x0f;
  let frame_len = (u16::from(len_hi & 3) << 11) | (u16::from(*len_mid) << 3) | u16::from(len_lo >> 5);
  frame & 0xf6 == 0xf0 && sample_rate_index <= 12 && frame_len >= 7
}

fn has_mpeg_ps_header(prefix: &[u8]) -> bool {
  let [0, 0, 1, 0xba, pack, ..] = prefix else { return false };
  pack & 0xc4 == 0x44 || pack & 0xf1 == 0x21
}

fn has_ape_header(prefix: &[u8]) -> bool {
  let [b'M', b'A', b'C', b' ', low, high, ..] = prefix else {
    return false;
  };
  (3800..=5000).contains(&u16::from_le_bytes([*low, *high]))
}

/// Classifies up to the first 68 bytes without decoding or allocating.
pub fn probe_header(prefix: &[u8]) -> HeaderProbe {
  use FormatHint::*;
  use HeaderProbe::{Incompressible, Supported, Unknown};

  if prefix.starts_with(ZIP_LOCAL_MAGIC) {
    Supported(Zip)
  } else if prefix.starts_with(b"%PDF") {
    Supported(Pdf)
  } else if prefix.starts_with(&UMD_MAGIC) {
    Supported(Umd)
  } else if has_palm_db_type(prefix) {
    // Palm Database titles can start with another format's signature.
    Supported(PalmDb)
  } else if prefix.starts_with(UNITYFS_MAGIC) {
    Supported(UnityFs)
  } else if prefix.starts_with(b"\x89PNG\r\n\x1a\n") {
    Supported(Png)
  } else if prefix.starts_with(b"\xff\xd8\xff") {
    Supported(Jpeg)
  } else if prefix.starts_with(b"\x1f\x8b") {
    Supported(Gzip)
  } else if matches!(prefix, [b'B', b'Z', b'h', b'1'..=b'9', ..]) {
    Supported(Bzip2)
  } else if prefix.starts_with(b"CWS") {
    Supported(Swf)
  } else if prefix.starts_with(b"ITSF") {
    Incompressible(Chm)
  } else if prefix.starts_with(b"AT&TFORM") {
    Incompressible(DjVu)
  } else if prefix.starts_with(b"Rar!\x1a\x07") {
    Incompressible(Rar)
  } else if prefix.starts_with(b"7z\xbc\xaf\x27\x1c") {
    Incompressible(SevenZip)
  } else if prefix.starts_with(b"\x28\xb5\x2f\xfd") {
    Incompressible(Zstd)
  } else if prefix.starts_with(b"\xfd7zXZ\0") {
    Incompressible(Xz)
  } else if prefix.starts_with(b"\x04\x22\x4d\x18") {
    Incompressible(Lz4)
  } else if prefix.starts_with(b"RIFF") && prefix.get(8..12) == Some(b"WEBP") {
    Incompressible(WebP)
  } else if prefix.starts_with(b"GIF87a") || prefix.starts_with(b"GIF89a") {
    Incompressible(Gif)
  } else if prefix.get(4..8) == Some(b"ftyp") {
    Incompressible(IsoBmff)
  } else if prefix.starts_with(b"wOF2") {
    Incompressible(Woff2)
  } else if prefix.starts_with(b"OggS") {
    Incompressible(Ogg)
  } else if prefix.starts_with(b"fLaC") {
    Incompressible(Flac)
  } else if prefix.starts_with(b"\x1a\x45\xdf\xa3") {
    Incompressible(Matroska)
  } else if prefix.starts_with(b"RIFF") && prefix.get(8..12) == Some(b"AVI ") {
    Incompressible(Avi)
  } else if prefix.starts_with(b"FLV\x01") {
    Incompressible(Flv)
  } else if prefix.starts_with(b"\x30\x26\xb2\x75\x8e\x66\xcf\x11\xa6\xd9\x00\xaa\x00\x62\xce\x6c") {
    Incompressible(Asf)
  } else if has_id3v2_header(prefix) || has_mpeg_audio_header(prefix) {
    Incompressible(Mp3)
  } else if has_adts_header(prefix) {
    Incompressible(Aac)
  } else if has_mpeg_ps_header(prefix) {
    Incompressible(MpegPs)
  } else if prefix.starts_with(b".RMF\0\0") {
    Incompressible(RealMedia)
  } else if has_ape_header(prefix) {
    Incompressible(Ape)
  } else if prefix.starts_with(b"wvpk") {
    Incompressible(WavPack)
  } else if prefix.starts_with(b"#!AMR\n") || prefix.starts_with(b"#!AMR-WB\n") {
    Incompressible(Amr)
  } else if prefix.starts_with(b"MPCK") || matches!(prefix, [b'M', b'P', b'+', version, ..] if version & 0x0f == 7) {
    Incompressible(Musepack)
  } else if prefix.starts_with(b"TTA1") {
    Incompressible(TrueAudio)
  } else if has_zlib_header(prefix) && prefix.get(2).is_none_or(|byte| byte & 6 != 6) {
    // The reserved first DEFLATE block type rules out some printable zlib
    // lookalikes that pass the header checksum.
    Supported(Zlib)
  } else {
    Unknown
  }
}
