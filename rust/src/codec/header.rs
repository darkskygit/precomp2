use super::{EncodeConfig, containers::ZIP_LOCAL_MAGIC, unityfs::UNITYFS_MAGIC};

// The last probe field is the Palm Database type and creator at offset 60.
pub(super) const PROBE_BYTES: usize = 68;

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
  } else if has_zlib_header(prefix) && prefix.get(2).is_none_or(|byte| byte & 6 != 6) {
    // The reserved first DEFLATE block type rules out some printable zlib
    // lookalikes that pass the header checksum.
    Supported(Zlib)
  } else {
    Unknown
  }
}
