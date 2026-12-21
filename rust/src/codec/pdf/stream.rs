//! Random-access PDF scanning with one bounded input window.

use std::{
  cell::RefCell,
  io::{Read, Seek},
};

use super::{EncodeBudget, EncodeConfig, Pcf2Segment, Result, syntax, transform_checked};
use crate::codec::stream_encode::{LITERAL_CHUNK, PION_MAX_BYTES, emit_literal_range, read_at};

pub(in crate::codec) fn visit_pdf<R: Read + Seek>(
  source: &mut R,
  total: u64,
  config: &EncodeConfig,
  budget: &mut EncodeBudget,
  max_segment: usize,
  emit: &mut impl FnMut(Pcf2Segment) -> Result<()>,
) -> Result<()> {
  if total > PION_MAX_BYTES as u64 {
    return emit_literal_range(source, 0, total, LITERAL_CHUNK, emit);
  }
  let size = usize::try_from(total).expect("bounded PDF size");
  let state = RefCell::new((&mut *source, Vec::<u8>::new(), 0usize, None));
  let byte_at = |pos: usize| {
    let mut state = state.borrow_mut();
    let (reader, window, start, failed) = &mut *state;
    if failed.is_some() {
      return None;
    }
    if pos < *start || pos - *start >= window.len() {
      *start = pos - pos % LITERAL_CHUNK;
      let want = (size - *start).min(LITERAL_CHUNK);
      match read_at(reader, *start as u64, want) {
        Ok(bytes) => *window = bytes,
        Err(err) => {
          *failed = Some(err);
          return None;
        }
      }
    }
    window.get(pos - *start).copied()
  };
  let streams = syntax::streams_from_reader(size, &byte_at);
  if let Some(err) = state.into_inner().3 {
    return Err(err);
  }
  let mut cursor = 0;
  for stream in streams {
    let len = stream.range.len();
    if (stream.range.start as u64) < cursor || len > max_segment {
      continue;
    }
    let start = stream.range.start as u64;
    let bytes = read_at(source, start, len)?;
    let limited = EncodeConfig {
      max_total_output: budget.remaining(config).min(max_segment as u64),
      ..config.clone()
    };
    let mut block_budget = EncodeBudget::default();
    if let Some(segment) = transform_checked(&bytes, &stream.dict, &limited, 0, &mut block_budget) {
      emit_literal_range(source, cursor, start, LITERAL_CHUNK, emit)?;
      emit(segment)?;
      budget.total_output += block_budget.total_output;
      cursor = stream.range.end as u64;
    }
  }
  emit_literal_range(source, cursor, total, LITERAL_CHUNK, emit)
}
