use std::io::{Cursor, Read, Seek};

use zip::{CompressionMethod, ZipArchive};

use super::{
  EncodeConfig,
  budget::{EncodeBudget, fits_decoder_frame},
  deflate::{encode_deflate_checked, encode_zlib},
  media::encode_jpg,
  png::encode_png,
  stream_encode::{SegmentLimits, emit_literal_range, read_at},
  zip_bounds::{self, Directory, DirectoryReader},
};
use crate::{error::Result, pcf2::Pcf2Segment};

pub(super) const ZIP_LOCAL_MAGIC: &[u8; 4] = b"PK\x03\x04";

pub(super) fn encode_embedded_image(
  input: &[u8],
  config: &EncodeConfig,
  depth: u32,
  budget: &mut EncodeBudget,
) -> Result<Option<Vec<Pcf2Segment>>> {
  if input.starts_with(b"\x89PNG\r\n\x1a\n") {
    return encode_png(input, config, depth, budget);
  }
  if config.enable_jpeg {
    return Ok(encode_jpg(input)?.map(|segment| vec![segment]));
  }
  Ok(None)
}

pub(super) fn encode_zip(input: &[u8], config: &EncodeConfig, depth: u32, budget: &mut EncodeBudget) -> Result<Option<Vec<Pcf2Segment>>> {
  if !input.starts_with(ZIP_LOCAL_MAGIC) {
    return Ok(None);
  }
  let mut segments = Vec::new();
  let matched = visit_zip(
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

#[derive(Clone, Copy)]
struct ZipEntry {
  header: u64,
  size: u64,
  expanded_size: u64,
  method: Option<CompressionMethod>,
  crc32: u32,
  encrypted: bool,
}

struct LocalHeader {
  start: u64,
  method: Option<CompressionMethod>,
  flags: u16,
  size: u64,
  expanded_size: u64,
  crc32: u32,
}

fn local_header<R: Read + Seek>(source: &mut R, offset: u64, bound: u64) -> Result<Option<LocalHeader>> {
  if bound.saturating_sub(offset) < 30 {
    return Ok(None);
  }
  let bytes = read_at(source, offset, 30)?;
  if !bytes.starts_with(ZIP_LOCAL_MAGIC) {
    return Ok(None);
  }
  let field16 = |i: usize| u16::from_le_bytes([bytes[i], bytes[i + 1]]);
  let field32 = |i: usize| u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap());
  let len = 30 + u64::from(field16(26)) + u64::from(field16(28));
  if len > bound - offset {
    return Ok(None);
  }
  Ok(Some(LocalHeader {
    start: offset + len,
    method: match field16(8) {
      0 => Some(CompressionMethod::Stored),
      8 => Some(CompressionMethod::DEFLATE),
      _ => None,
    },
    flags: field16(6),
    size: u64::from(field32(18)),
    expanded_size: u64::from(field32(22)),
    crc32: field32(14),
  }))
}

fn local_zip_within_limits<R: Read + Seek>(source: &mut R, total: u64) -> Result<bool> {
  let mut offset = 0;
  let mut count = 0;
  let mut metadata = 0;
  while let Some(header) = local_header(source, offset, total)? {
    if header.flags & 8 != 0 || header.size == u64::from(u32::MAX) || header.size > total - header.start {
      break;
    }
    count += 1;
    metadata += header.start - offset;
    if count > zip_bounds::MAX_ENTRIES || metadata > zip_bounds::MAX_DIRECTORY_BYTES {
      return Ok(false);
    }
    offset = header.start + header.size;
  }
  Ok(true)
}

pub(super) fn visit_zip<R: Read + Seek>(
  source: &mut R,
  total: u64,
  config: &EncodeConfig,
  depth: u32,
  budget: &mut EncodeBudget,
  limits: SegmentLimits,
  mut emit: impl FnMut(Pcf2Segment) -> Result<()>,
) -> Result<bool> {
  let directory = zip_bounds::probe(source, total)?;
  if matches!(directory, Directory::Rejected) || matches!(directory, Directory::Missing) && !local_zip_within_limits(source, total)? {
    emit_literal_range(source, 0, total, limits.literal_chunk, &mut emit)?;
    return Ok(true);
  }
  let (mut entries, directory) = if let Directory::Present { start, count } = directory {
    let mut reader = DirectoryReader {
      source: &mut *source,
      failure: None,
    };
    let parsed = ZipArchive::new(&mut reader);
    let entries = match parsed {
      Ok(archive) if archive.central_directory_start() == start && archive.len() as u64 == count => Some(
        (0..archive.len())
          .filter_map(|i| archive.by_index_data(i).ok())
          .map(|entry| ZipEntry {
            header: entry.header_start(),
            size: entry.compressed_size(),
            expanded_size: entry.size(),
            method: Some(entry.compression()),
            crc32: entry.crc32(),
            encrypted: entry.encrypted(),
          })
          .collect::<Vec<_>>(),
      ),
      _ => None,
    };
    if let Some(err) = reader.failure {
      return Err(err.into());
    }
    let Some(entries) = entries else {
      emit_literal_range(source, 0, total, limits.literal_chunk, &mut emit)?;
      return Ok(true);
    };
    if entries.iter().any(|entry| {
      start
        .checked_sub(entry.header)
        .and_then(|remaining| remaining.checked_sub(30))
        .is_none_or(|available| entry.size > available)
    }) {
      emit_literal_range(source, 0, total, limits.literal_chunk, &mut emit)?;
      return Ok(true);
    }
    (entries, Some(start))
  } else {
    (Vec::new(), None)
  };
  entries.sort_unstable_by_key(|entry| entry.header);
  let mut cursor = 0;
  let mut local_offset = 0;
  let mut index = 0;
  loop {
    let (entry, header, bound) = if let Some(directory) = directory {
      let Some(entry) = entries.get(index) else { break };
      index += 1;
      let bound = entries.get(index).map_or(directory, |next| next.header.min(directory));
      if entry.header < cursor {
        continue;
      }
      let Some(header) = local_header(source, entry.header, bound)? else {
        continue;
      };
      (*entry, header, bound)
    } else {
      let Some(header) = local_header(source, local_offset, total)? else {
        break;
      };
      if header.flags & 8 != 0 || header.size == u64::from(u32::MAX) || header.size > total - header.start {
        break;
      }
      let next = header.start + header.size;
      // Without a central directory the local sizes are the only boundaries.
      let entry = ZipEntry {
        header: local_offset,
        size: header.size,
        expanded_size: header.expanded_size,
        method: header.method,
        crc32: header.crc32,
        encrypted: header.flags & 1 != 0,
      };
      local_offset = next;
      (entry, header, total)
    };
    let local_disagrees = header.flags & 8 == 0
      && ((header.size != u64::from(u32::MAX) && header.size != entry.size)
        || (header.expanded_size != u64::from(u32::MAX) && header.expanded_size != entry.expanded_size)
        || header.crc32 != entry.crc32);
    if local_disagrees
      || entry.method != header.method
      || entry.encrypted
      || header.flags & 1 != 0
      || entry.size == 0
      || entry.size > limits.transform_bytes as u64
      || entry.size > bound - header.start
      || entry.expanded_size > limits.transform_bytes as u64
    {
      continue;
    }
    let transformed = match entry.method {
      Some(CompressionMethod::Stored) | Some(CompressionMethod::DEFLATE) => {
        let payload = read_at(source, header.start, usize::try_from(entry.size).expect("bounded entry size"))?;
        let entry_config = EncodeConfig {
          max_total_output: budget.remaining(config).min(limits.transform_bytes as u64),
          ..config.clone()
        };
        let mut entry_budget = EncodeBudget::default();
        let transformed = if entry.method == Some(CompressionMethod::Stored) {
          if entry.size == entry.expanded_size && crc32fast::hash(&payload) == entry.crc32 {
            encode_embedded_image(&payload, &entry_config, depth, &mut entry_budget)
          } else {
            Ok(None)
          }
        } else {
          encode_deflate_checked(
            &payload,
            &entry_config,
            depth,
            &mut entry_budget,
            Some((entry.expanded_size, entry.crc32)),
          )
          .map(|v| v.map(|seg| vec![seg]))
        };
        match transformed {
          Ok(Some(segments)) if segments.iter().all(fits_decoder_frame) => Some((segments, entry_budget.total_output)),
          _ => None,
        }
      }
      _ => None,
    };
    if let Some((segments, cost)) = transformed {
      emit_literal_range(source, cursor, header.start, limits.literal_chunk, &mut emit)?;
      for segment in segments {
        emit(segment)?;
      }
      budget.total_output += cost;
      cursor = header.start + entry.size;
    }
  }
  emit_literal_range(source, cursor, total, limits.literal_chunk, &mut emit)?;
  Ok(true)
}

pub(super) fn encode_swf(input: &[u8], config: &EncodeConfig, depth: u32, budget: &mut EncodeBudget) -> Result<Option<Vec<Pcf2Segment>>> {
  if input.len() < 8 {
    return Ok(None);
  }
  if &input[..3] != b"CWS" {
    return Ok(None);
  }
  let before = budget.total_output;
  let header = &input[..8];
  let body = &input[8..];
  let mut segments = Vec::new();
  segments.push(Pcf2Segment::lit(header.to_vec()));
  if let Some(segment) = encode_zlib(body, config, depth, budget)? {
    segments.push(segment);
  } else {
    budget.total_output = before;
    return Ok(None);
  }
  Ok(Some(segments))
}
