//! Bounds the ZIP library's directory input before it allocates entry metadata.

use std::io::{self, Read, Seek, SeekFrom};

use super::stream_encode::read_at;
use crate::error::Result;

pub(super) const MAX_ENTRIES: u64 = 100_000;
pub(super) const MAX_DIRECTORY_BYTES: u64 = 16 * 1024 * 1024;

pub(super) enum Directory {
  Missing,
  Rejected,
  Present { start: u64, count: u64 },
}

pub(super) fn probe<R: Read + Seek>(source: &mut R, total: u64) -> Result<Directory> {
  let tail_size = total.min(65_557);
  let base = total - tail_size;
  let tail = read_at(source, base, tail_size as usize)?;
  let Some(i) = memchr::memmem::rfind_iter(&tail, b"PK\x05\x06")
    .find(|&i| tail.len() - i >= 22 && usize::from(u16le(&tail[i..], 20)) == tail.len() - i - 22)
  else {
    return Ok(Directory::Missing);
  };
  let end = base + i as u64;
  let footer = &tail[i..];
  let count = u64::from(u16le(footer, 10));
  let size = u64::from(u32le(footer, 12));
  let start = u64::from(u32le(footer, 16));
  let locator = if end >= 20 { read_at(source, end - 20, 20)? } else { Vec::new() };
  let zip64 = locator.starts_with(b"PK\x06\x07");
  let (start, size, count, end) = if zip64 {
    let loc = &locator;
    if u32le(loc, 4) != 0 || u32le(loc, 16) != 1 {
      return Ok(Directory::Rejected);
    }
    let offset = u64le(loc, 8);
    if offset > end - 20 || end - 20 - offset < 56 {
      return Ok(Directory::Rejected);
    }
    let record = read_at(source, offset, 56)?;
    if !record.starts_with(b"PK\x06\x06")
      || u64le(&record, 4) != end - 20 - offset - 12
      || u32le(&record, 16) != 0
      || u32le(&record, 20) != 0
      || u64le(&record, 24) != u64le(&record, 32)
      || (count != 0xffff && count != u64le(&record, 32))
      || (size != 0xffff_ffff && size != u64le(&record, 40))
      || (start != 0xffff_ffff && start != u64le(&record, 48))
    {
      return Ok(Directory::Rejected);
    }
    (u64le(&record, 48), u64le(&record, 40), u64le(&record, 32), offset)
  } else {
    if count == 0xffff
      || size == 0xffff_ffff
      || start == 0xffff_ffff
      || u16le(footer, 4) != 0
      || u16le(footer, 6) != 0
      || u16le(footer, 8) != u16le(footer, 10)
    {
      return Ok(Directory::Rejected);
    }
    (start, size, count, end)
  };
  if count > MAX_ENTRIES || size > MAX_DIRECTORY_BYTES || count > size / 46 || start.checked_add(size) != Some(end) {
    return Ok(Directory::Rejected);
  }
  Ok(Directory::Present { start, count })
}

fn u16le(bytes: &[u8], offset: usize) -> u16 {
  u16::from_le_bytes(bytes[offset..offset + 2].try_into().unwrap())
}

fn u32le(bytes: &[u8], offset: usize) -> u32 {
  u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

fn u64le(bytes: &[u8], offset: usize) -> u64 {
  u64::from_le_bytes(bytes[offset..offset + 8].try_into().unwrap())
}

/// Keeps source failures distinguishable from ZIP parser failures.
pub(super) struct DirectoryReader<'a, R> {
  pub source: &'a mut R,
  pub failure: Option<io::Error>,
}

impl<R> DirectoryReader<'_, R> {
  fn remember<T>(&mut self, result: io::Result<T>) -> io::Result<T> {
    result.map_err(|err| {
      let kind = err.kind();
      self.failure.get_or_insert(err);
      io::Error::new(kind, "ZIP source I/O failed")
    })
  }
}

impl<R: Read> Read for DirectoryReader<'_, R> {
  fn read(&mut self, data: &mut [u8]) -> io::Result<usize> {
    if let Some(err) = &self.failure {
      return Err(io::Error::new(err.kind(), "ZIP source I/O failed"));
    }
    let result = self.source.read(data);
    self.remember(result)
  }
}

impl<R: Seek> Seek for DirectoryReader<'_, R> {
  fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
    if let Some(err) = &self.failure {
      return Err(io::Error::new(err.kind(), "ZIP source I/O failed"));
    }
    let result = self.source.seek(position);
    self.remember(result)
  }
}
