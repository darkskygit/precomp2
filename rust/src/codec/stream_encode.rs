use std::io::{Read, Seek, SeekFrom, Write};

use super::{
  EncodeConfig, FormatHint, HeaderProbe, budget::EncodeBudget, containers, ebooks, encode_segments, header::PROBE_BYTES, pdf, probe_header,
};
use crate::{
  error::{Error, Result},
  pcf2::{Pcf2Header, Pcf2Segment, SegmentKind},
};

pub const DEFAULT_SEGMENT_WORK_BYTES: usize = 16 * 1024 * 1024;
pub(super) const PION_MAX_BYTES: usize = 2_147_483_631;
pub(super) const LITERAL_CHUNK: usize = 64 * 1024;

#[derive(Clone, Copy)]
pub(super) struct SegmentLimits {
  pub(super) transform_bytes: usize,
  pub(super) literal_chunk: usize,
}

impl SegmentLimits {
  pub(super) const BUFFERED: Self = Self {
    transform_bytes: PION_MAX_BYTES,
    literal_chunk: LITERAL_CHUNK,
  };
}

pub(super) fn read_at<R: Read + Seek>(reader: &mut R, offset: u64, size: usize) -> Result<Vec<u8>> {
  reader.seek(SeekFrom::Start(offset))?;
  let mut out = Vec::new();
  let mut scratch = [0; LITERAL_CHUNK];
  while out.len() < size {
    let want = (size - out.len()).min(scratch.len());
    let n = reader.read(&mut scratch[..want])?;
    if n == 0 {
      break;
    }
    if n > want {
      return Err(Error::Other("reader returned more bytes than requested".to_string()));
    }
    out.extend_from_slice(&scratch[..n]);
  }
  if out.len() != size {
    return Err(Error::SizeMismatch {
      expected: size as u64,
      actual: out.len() as u64,
    });
  }
  Ok(out)
}

pub(super) fn emit_literal_range<R: Read + Seek>(
  reader: &mut R,
  mut start: u64,
  end: u64,
  chunk_size: usize,
  emit: &mut impl FnMut(Pcf2Segment) -> Result<()>,
) -> Result<()> {
  while start < end {
    let len = (end - start).min(chunk_size as u64);
    let data = read_at(reader, start, usize::try_from(len).expect("bounded chunk size"))?;
    emit(Pcf2Segment::lit(data))?;
    start += len;
  }
  Ok(())
}

/// Encodes with the default 16 MiB per-segment transform limit.
pub fn encode_reader<R: Read + Seek, W: Write>(reader: R, writer: W, config: &EncodeConfig) -> Result<()> {
  encode_reader_with_limit(reader, writer, config, DEFAULT_SEGMENT_WORK_BYTES)
}

/// Encodes a seekable source to a forward-only sink. ZIP needs random access
/// to its directory. Input exceeding a transform's per-segment limit remains
/// literal and is read and written in 64 KiB chunks.
pub fn encode_reader_with_limit<R: Read + Seek, W: Write>(
  mut reader: R,
  mut writer: W,
  config: &EncodeConfig,
  max_segment_bytes: usize,
) -> Result<()> {
  let total = reader.seek(SeekFrom::End(0))?;
  if max_segment_bytes > PION_MAX_BYTES {
    return Err(Error::LengthOverflow);
  }
  Pcf2Header::new(total).encode(&mut writer)?;
  let mut emit = |segment: Pcf2Segment| segment.encode(&mut writer);
  let mut budget = EncodeBudget::default();
  let limits = SegmentLimits {
    transform_bytes: max_segment_bytes,
    literal_chunk: LITERAL_CHUNK,
  };
  if total == 0 {
    return Ok(());
  }
  let prefix = read_at(&mut reader, 0, total.min(PROBE_BYTES as u64) as usize)?;
  let probe = probe_header(&prefix);
  if !probe.should_encode(config, 0) {
    return emit_literal_range(&mut reader, 0, total, LITERAL_CHUNK, &mut emit);
  }
  let handled = match probe {
    HeaderProbe::Supported(FormatHint::Zip) => containers::visit_zip(&mut reader, total, config, 0, &mut budget, limits, &mut emit)?,
    HeaderProbe::Supported(FormatHint::Pdf) => {
      return pdf::visit_pdf(&mut reader, total, config, &mut budget, max_segment_bytes, &mut emit);
    }
    HeaderProbe::Supported(FormatHint::Umd | FormatHint::PalmDb) => {
      ebooks::visit_ebook(&mut reader, total, config, 0, &mut budget, limits, &mut emit)?
    }
    _ => false,
  };
  if handled {
    return Ok(());
  }
  if total > max_segment_bytes as u64 {
    return emit_literal_range(&mut reader, 0, total, LITERAL_CHUNK, &mut emit);
  }
  let input = read_at(&mut reader, 0, usize::try_from(total).expect("bounded segment size"))?;
  let limited = EncodeConfig {
    max_total_output: config.max_total_output.min(max_segment_bytes as u64),
    ..config.clone()
  };
  for segment in encode_segments(&input, &limited, 0, &mut budget)? {
    if segment.kind == SegmentKind::Lit as u8 && segment.data.len() > LITERAL_CHUNK {
      for chunk in segment.data.chunks(LITERAL_CHUNK) {
        emit(Pcf2Segment::lit(chunk.to_vec()))?;
      }
    } else {
      emit(segment)?;
    }
  }
  Ok(())
}
