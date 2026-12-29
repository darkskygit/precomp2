#![forbid(unsafe_code)]

pub mod codec;
pub mod error;
pub mod pcf2;
pub mod varint;

pub use codec::{
  DEFAULT_SEGMENT_WORK_BYTES, DecodeConfig, EncodeConfig, FormatHint, HeaderProbe, PROBE_BYTES, PdfStats, decode_async, decode_bytes,
  decode_image_for_display, decode_one_segment, decode_reader, encode_bytes, encode_bytes_with_stats, encode_reader,
  encode_reader_with_limit, probe_header,
};
pub use error::{Error, Result};
pub use pcf2::{PCF2_MAGIC, PCF2_VERSION, Pcf2Decoder, Pcf2File, Pcf2Header, Pcf2Segment, Pcf2SegmentReader, SegmentKind};
