//! Byte-preserving UMD block and Palm Database record preprocessing.

use std::io::{Cursor, Read, Seek};

use super::{
  EncodeConfig,
  budget::{EncodeBudget, fits_decoder_frame},
  containers::encode_embedded_image,
  deflate::encode_zlib,
  stream_encode::{SegmentLimits, emit_literal_range, read_at},
};
use crate::{error::Result, pcf2::Pcf2Segment};

pub(super) fn encode_ebook(input: &[u8], config: &EncodeConfig, depth: u32, budget: &mut EncodeBudget) -> Result<Option<Vec<Pcf2Segment>>> {
  let mut segments = Vec::new();
  let matched = visit_ebook(
    &mut Cursor::new(input),
    input.len() as u64,
    config,
    depth,
    budget,
    SegmentLimits::BUFFERED,
    |segment| {
      segments.push(segment);
      Ok(())
    },
  )?;
  Ok(matched.then_some(segments))
}

pub(super) fn visit_ebook<R: Read + Seek>(
  source: &mut R,
  total: u64,
  config: &EncodeConfig,
  depth: u32,
  budget: &mut EncodeBudget,
  limits: SegmentLimits,
  mut emit: impl FnMut(Pcf2Segment) -> Result<()>,
) -> Result<bool> {
  if total < 4 {
    return Ok(false);
  }
  let header = read_at(source, 0, if total >= 78 { 78 } else { 4 })?;
  let umd = header.starts_with(&0xDE9A9B89u32.to_le_bytes());
  if !umd && (header.len() < 78 || !matches!(&header[60..68], b"TEXtREAd" | b"BOOKMOBI" | b"PNRdPPrs" | b"zTXTGPLm")) {
    return Ok(false);
  }

  let mut cursor = 0;
  let mut transform = |source: &mut R, start: u64, end: u64| -> Result<()> {
    let len = end - start;
    if len < 4 || len > limits.transform_bytes as u64 {
      return Ok(());
    }
    let prefix = read_at(source, start, 4)?;
    let zlib = prefix[0] & 15 == 8 && u16::from_be_bytes([prefix[0], prefix[1]]).is_multiple_of(31);
    let image = prefix.starts_with(b"\xff\xd8") || prefix == b"\x89PNG";
    if !zlib && !image {
      return Ok(());
    }
    let payload = read_at(source, start, usize::try_from(len).expect("bounded record size"))?;
    let limited = EncodeConfig {
      max_total_output: budget.remaining(config).min(limits.transform_bytes as u64),
      ..config.clone()
    };
    let mut entry_budget = EncodeBudget::default();
    let encoded = if image {
      encode_embedded_image(&payload, &limited, depth, &mut entry_budget)
    } else {
      encode_zlib(&payload, &limited, depth, &mut entry_budget).map(|v| v.map(|s| vec![s]))
    };
    if let Ok(Some(segments)) = encoded
      && segments.iter().all(fits_decoder_frame)
    {
      emit_literal_range(source, cursor, start, limits.literal_chunk, &mut emit)?;
      for segment in segments {
        emit(segment)?;
      }
      budget.total_output += entry_budget.total_output;
      cursor = end;
    }
    Ok(())
  };

  if umd {
    let mut pos = 4;
    while pos <= total.saturating_sub(5) {
      let header = read_at(source, pos, if total - pos >= 9 { 9 } else { 5 })?;
      let (len, prefix) = match header[0] {
        b'#' => (u64::from(header[4]), 5),
        b'$' if header.len() == 9 => (u64::from(u32::from_le_bytes(header[5..9].try_into().unwrap())), 9),
        _ => break,
      };
      if len < prefix || len > total - pos {
        break;
      }
      if prefix == 9 {
        transform(source, pos + prefix, pos + len)?;
      }
      pos += len;
    }
  } else {
    let count = u64::from(u16::from_be_bytes([header[76], header[77]]));
    let table_end = 78 + 8 * count;
    if table_end > total {
      return Ok(false);
    }
    let mut previous = 0;
    let mut index = 0;
    while index < count {
      let row = read_at(source, 78 + 8 * index, 4)?;
      let offset = u64::from(u32::from_be_bytes(row.as_slice().try_into().unwrap()));
      if offset < table_end || offset < previous || offset > total {
        break;
      }
      if previous != 0 {
        transform(source, previous, offset)?;
      }
      previous = offset;
      index += 1;
    }
    if index == count && previous != 0 {
      transform(source, previous, total)?;
    }
  }
  emit_literal_range(source, cursor, total, limits.literal_chunk, &mut emit)?;
  Ok(true)
}
