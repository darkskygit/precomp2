use std::{collections::BTreeMap, ops::Range};

#[derive(Clone, Debug)]
pub(super) enum Value {
  Int(u64),
  Name(Vec<u8>),
  Array(Vec<Value>),
  Dict(BTreeMap<Vec<u8>, Value>),
  Ref(u64, u64),
  Bool(bool),
  Null,
  Other,
}

impl Value {
  pub(super) fn get(&self, key: &[u8]) -> Option<&Self> {
    match self {
      Self::Dict(items) => items.get(key),
      _ => None,
    }
  }

  pub(super) fn int(&self) -> Option<u64> {
    match self {
      Self::Int(n) => Some(*n),
      _ => None,
    }
  }

  pub(super) fn name(&self) -> Option<&[u8]> {
    match self {
      Self::Name(n) => Some(n),
      _ => None,
    }
  }
}

pub(super) struct Stream {
  pub range: Range<usize>,
  pub dict: Value,
}

pub(super) fn whitespace(b: u8) -> bool {
  matches!(b, 0 | 9 | 10 | 12 | 13 | 32)
}

fn delimiter(b: u8) -> bool {
  whitespace(b) || b"()<>[]{}/%".contains(&b)
}

#[derive(Clone, Copy)]
enum PdfInput<'a> {
  Slice(&'a [u8]),
  Window(usize, &'a dyn Fn(usize) -> Option<u8>),
}

impl PdfInput<'_> {
  fn len(self) -> usize {
    match self {
      Self::Slice(bytes) => bytes.len(),
      Self::Window(size, _) => size,
    }
  }

  fn get(self, pos: usize) -> Option<u8> {
    match self {
      Self::Slice(bytes) => bytes.get(pos).copied(),
      Self::Window(size, at) => {
        if pos < size {
          at(pos)
        } else {
          None
        }
      }
    }
  }

  fn starts_at(self, pos: usize, word: &[u8]) -> bool {
    if word.len() > self.len().saturating_sub(pos) {
      return false;
    }
    match self {
      Self::Slice(bytes) => bytes[pos..].starts_with(word),
      Self::Window(_, _) => word.iter().enumerate().all(|(i, &b)| self.get(pos + i) == Some(b)),
    }
  }

  fn find(self, word: &[u8], pos: usize) -> Option<usize> {
    match self {
      Self::Slice(bytes) => memchr::memmem::find(bytes.get(pos..)?, word).map(|i| pos + i),
      Self::Window(_, _) => {
        let last = self.len().checked_sub(word.len())?;
        (pos..=last)
          .take_while(|&i| self.get(i).is_some())
          .find(|&i| self.starts_at(i, word))
      }
    }
  }
}

const PDF_METADATA_BYTES: usize = 8 * 1024 * 1024;
const PDF_METADATA_RECORDS: usize = 16_384;

struct Parser<'a> {
  data: PdfInput<'a>,
  pos: usize,
  /// Literal strings known to run to the end of data, indexed from the first
  /// position covered; see [`unclosed_strings`].
  unclosed: Option<(usize, Vec<bool>)>,
  /// Earliest start of a hex string with no `>` after it.
  unclosed_hex: Option<usize>,
  window_eof: bool,
  metadata_remaining: Option<usize>,
}

impl<'a> Parser<'a> {
  fn new(data: PdfInput<'a>, pos: usize) -> Self {
    Parser {
      data,
      pos,
      unclosed: None,
      unclosed_hex: None,
      window_eof: false,
      metadata_remaining: Some(PDF_METADATA_BYTES),
    }
  }

  fn reserve_metadata(&mut self, bytes: usize) -> Option<()> {
    self.metadata_remaining = self.metadata_remaining.and_then(|n| n.checked_sub(bytes));
    self.metadata_remaining.map(|_| ())
  }

  /// Skips a literal string opened at `self.pos`; `None` when it never
  /// closes. Remembers the strings that run to the end, so garbage full of
  /// unbalanced `(` is scanned once rather than once per parenthesis.
  fn literal_string(&mut self) -> Option<()> {
    let start = self.pos;
    if let Some((from, unclosed)) = &self.unclosed
      && start >= *from
      && unclosed[start - from]
    {
      return None;
    }
    self.pos += 1;
    let mut nesting = 1usize;
    while nesting > 0 {
      let Some(b) = self.data.get(self.pos) else {
        match self.data {
          PdfInput::Slice(bytes) if self.unclosed.as_ref().is_none_or(|(from, _)| start < *from) => {
            self.unclosed = Some((start, unclosed_strings(bytes, start)));
          }
          PdfInput::Window(_, _) => self.window_eof = true,
          _ => (),
        }
        return None;
      };
      self.pos += 1;
      match b {
        // An escape at the very end reaches the EOF branch above.
        b'\\' => self.pos += 1,
        b'(' => nesting += 1,
        b')' => nesting -= 1,
        _ => (),
      }
    }
    Some(())
  }

  /// Skips a hex string opened at `self.pos`; `None` when no `>` follows.
  /// Once one scan finds none, any later start is answered at once.
  fn hex_string(&mut self) -> Option<()> {
    if self.unclosed_hex.is_some_and(|from| self.pos >= from) {
      return None;
    }
    match self.data.find(b">", self.pos) {
      Some(offset) => {
        self.pos = offset + 1;
        Some(())
      }
      None => {
        self.unclosed_hex = Some(self.pos);
        if matches!(self.data, PdfInput::Window(_, _)) {
          self.window_eof = true;
        }
        None
      }
    }
  }

  fn skip(&mut self) {
    loop {
      while self.data.get(self.pos).is_some_and(whitespace) {
        self.pos += 1;
      }
      if self.data.get(self.pos) != Some(b'%') {
        break;
      }
      while self.data.get(self.pos).is_some_and(|b| !matches!(b, b'\n' | b'\r')) {
        self.pos += 1;
      }
    }
  }

  fn word(&mut self, word: &[u8]) -> bool {
    self.skip();
    let Some(end) = self.pos.checked_add(word.len()) else {
      return false;
    };
    if self.data.starts_at(self.pos, word) && self.data.get(end).is_none_or(delimiter) {
      self.pos = end;
      true
    } else {
      false
    }
  }

  fn number(&mut self) -> Option<u64> {
    self.skip();
    let start = self.pos;
    let mut value = Some(0u64);
    while let Some(b) = self.data.get(self.pos).filter(u8::is_ascii_digit) {
      value = value
        .and_then(|n| n.checked_mul(10))
        .and_then(|n| n.checked_add(u64::from(b - b'0')));
      self.pos += 1;
    }
    if start == self.pos || self.data.get(self.pos).is_some_and(|b| !delimiter(b)) {
      return None;
    }
    value
  }

  fn value(&mut self, depth: u32) -> Option<Value> {
    if depth > 32 {
      return None;
    }
    self.reserve_metadata(64)?;
    self.skip();
    let b = self.data.get(self.pos)?;
    match b {
      b'/' => {
        self.pos += 1;
        let mut name = Vec::new();
        while let Some(b) = self.data.get(self.pos) {
          if delimiter(b) {
            break;
          }
          self.reserve_metadata(1)?;
          if b == b'#' {
            let hi = (self.data.get(self.pos.checked_add(1)?)? as char).to_digit(16)?;
            let lo = (self.data.get(self.pos.checked_add(2)?)? as char).to_digit(16)?;
            name.push(((hi << 4) | lo) as u8);
            self.pos += 3;
          } else {
            name.push(b);
            self.pos += 1;
          }
        }
        Some(Value::Name(name))
      }
      b'[' => {
        self.pos += 1;
        let mut items = Vec::new();
        loop {
          self.skip();
          if self.data.get(self.pos) == Some(b']') {
            self.pos += 1;
            break;
          }
          items.push(self.value(depth + 1)?);
        }
        Some(Value::Array(items))
      }
      b'<' if self.pos.checked_add(1).and_then(|p| self.data.get(p)) == Some(b'<') => {
        self.pos += 2;
        let mut items = BTreeMap::new();
        loop {
          self.skip();
          if self.data.starts_at(self.pos, b">>") {
            self.pos += 2;
            break;
          }
          let Value::Name(key) = self.value(depth + 1)? else {
            return None;
          };
          if items.insert(key, self.value(depth + 1)?).is_some() {
            return None;
          }
        }
        Some(Value::Dict(items))
      }
      b'(' => {
        self.literal_string()?;
        Some(Value::Other)
      }
      b'<' => {
        self.hex_string()?;
        Some(Value::Other)
      }
      b'0'..=b'9' => {
        let start = self.pos;
        let Some(n) = self.number() else {
          self.pos = start;
          while self.data.get(self.pos).is_some_and(|b| !delimiter(b)) {
            self.pos += 1;
          }
          return Some(Value::Other);
        };
        let end = self.pos;
        if let Some(generation) = self.number()
          && self.word(b"R")
        {
          return Some(Value::Ref(n, generation));
        }
        self.pos = end;
        Some(Value::Int(n))
      }
      _ => {
        if self.word(b"true") {
          return Some(Value::Bool(true));
        }
        if self.word(b"false") {
          return Some(Value::Bool(false));
        }
        if self.word(b"null") {
          return Some(Value::Null);
        }
        let start = self.pos;
        while self.data.get(self.pos).is_some_and(|b| !delimiter(b)) {
          self.pos += 1;
        }
        if start == self.pos {
          self.pos += 1;
        }
        Some(Value::Other)
      }
    }
  }
}

/// Given that the literal string opened at `from` runs to the end of `data`,
/// marks every position `q >= from` (at index `q - from`) whose string would
/// also run to the end. A backslash run is split the same way whichever
/// parenthesis a scan starts from, so one nesting profile `d` answers every
/// start: the string opened at `q` closes iff some later `d` drops below
/// `d[q]`.
fn unclosed_strings(data: &[u8], from: usize) -> Vec<bool> {
  // Per-byte nesting step, then a backward pass from the final depth that
  // tracks the minimum depth after each position.
  let mut escaped = false;
  let steps: Vec<i8> = data[from..]
    .iter()
    .map(|&b| match b {
      _ if escaped => {
        escaped = false;
        0
      }
      b'\\' => {
        escaped = true;
        0
      }
      b'(' => 1,
      b')' => -1,
      _ => 0,
    })
    .collect();
  let mut depth: i64 = steps.iter().map(|&step| i64::from(step)).sum();
  let mut min_after = i64::MAX;
  let mut unclosed = vec![false; steps.len()];
  for (flag, &step) in unclosed.iter_mut().zip(&steps).rev() {
    *flag = min_after >= depth;
    min_after = min_after.min(depth);
    depth -= i64::from(step);
  }
  unclosed
}

fn stream_end(data: PdfInput<'_>, end: usize) -> Option<usize> {
  let mut parser = Parser::new(data, end);
  if parser.word(b"endstream") && parser.word(b"endobj") {
    Some(parser.pos)
  } else {
    None
  }
}

fn unresolved_end(data: PdfInput<'_>, start: usize) -> Option<usize> {
  let mut pos = start;
  while let Some(found) = data.find(b"endstream", pos) {
    if found > start
      && data.get(found - 1).is_some_and(whitespace)
      && let Some(end) = stream_end(data, found)
    {
      return Some(end);
    }
    pos = found + 9;
  }
  None
}

// This is a physical-range parser, not an object-graph serializer. Accept only
// nonoverlapping ranges whose direct/resolved Length agrees with endstream;
// ambiguous references and inline images remain in the caller's literal spans.
pub(super) fn streams(data: &[u8]) -> Vec<Stream> {
  scan_streams(PdfInput::Slice(data))
}

pub(super) fn streams_from_reader(size: usize, read: &dyn Fn(usize) -> Option<u8>) -> Vec<Stream> {
  scan_streams(PdfInput::Window(size, read))
}

fn scan_streams(data: PdfInput<'_>) -> Vec<Stream> {
  let mut parser = Parser::new(data, 0);
  let mut objects = BTreeMap::new();
  let mut pending = Vec::new();
  while !parser.window_eof && parser.metadata_remaining.is_some() && data.get(parser.pos).is_some() {
    parser.skip();
    let start = parser.pos;
    let header = (|| {
      let id = parser.number()?;
      let generation = parser.number()?;
      parser.word(b"obj").then_some((id, generation))
    })();
    let Some(id) = header else {
      parser.pos = start;
      let budget_before = parser.metadata_remaining;
      if parser.value(0).is_none() {
        parser.pos = start.saturating_add(1);
      }
      if parser.metadata_remaining.is_some() {
        parser.metadata_remaining = budget_before;
      }
      continue;
    };
    let Some(value) = parser.value(0) else {
      parser.pos = start + 1;
      continue;
    };
    if objects.len() + pending.len() >= PDF_METADATA_RECORDS || parser.reserve_metadata(128).is_none() {
      return Vec::new();
    }
    if matches!(value, Value::Dict(_)) && parser.word(b"stream") {
      let start = if data.starts_at(parser.pos, b"\r\n") {
        parser.pos + 2
      } else if matches!(data.get(parser.pos), Some(b'\n' | b'\r')) {
        parser.pos + 1
      } else {
        break;
      };
      let length = value.get(b"Length").and_then(Value::int).and_then(|n| usize::try_from(n).ok());
      let end = length.and_then(|n| start.checked_add(n)).filter(|end| *end <= data.len());
      let after = end.and_then(|end| stream_end(data, end)).or_else(|| unresolved_end(data, start));
      pending.push((start, value));
      if let Some(after) = after {
        parser.pos = after;
      } else {
        break;
      }
    } else if parser.word(b"endobj") {
      objects.entry(id).and_modify(|value| *value = Value::Other).or_insert(value);
    }
  }
  if parser.metadata_remaining.is_none() {
    return Vec::new();
  }
  let mut result = Vec::new();
  let mut previous_end = 0;
  for (start, dict) in pending {
    let length = dict.get(b"Length").and_then(|v| resolve(v, &objects, 0)).and_then(Value::int);
    let Some(end) = length.and_then(|n| usize::try_from(n).ok()).and_then(|n| start.checked_add(n)) else {
      continue;
    };
    if end > data.len() || start < previous_end || stream_end(data, end).is_none() {
      continue;
    }
    let Some(dict) = resolve_dict(dict, &objects, &mut parser) else {
      return Vec::new();
    };
    if parser.reserve_metadata(64).is_none() {
      return Vec::new();
    }
    result.push(Stream { range: start..end, dict });
    previous_end = end;
  }
  result
}

fn resolve<'a>(value: &'a Value, objects: &'a BTreeMap<(u64, u64), Value>, depth: usize) -> Option<&'a Value> {
  if depth > 16 {
    return None;
  }
  match value {
    Value::Ref(id, generation) => resolve(objects.get(&(*id, *generation))?, objects, depth + 1),
    _ => Some(value),
  }
}

fn reserve_value(value: &Value, parser: &mut Parser<'_>) -> Option<()> {
  parser.reserve_metadata(64)?;
  match value {
    Value::Name(name) => parser.reserve_metadata(name.len())?,
    Value::Array(items) => {
      for item in items {
        reserve_value(item, parser)?;
      }
    }
    Value::Dict(items) => {
      for (key, value) in items {
        parser.reserve_metadata(64 + key.len())?;
        reserve_value(value, parser)?;
      }
    }
    _ => (),
  }
  Some(())
}

fn resolve_dict(mut dict: Value, objects: &BTreeMap<(u64, u64), Value>, parser: &mut Parser<'_>) -> Option<Value> {
  if let Value::Dict(items) = &mut dict {
    for key in [
      b"Filter".as_slice(),
      b"DecodeParms",
      b"Width",
      b"Height",
      b"BitsPerComponent",
      b"ColorSpace",
    ] {
      if let Some(value @ Value::Ref(_, _)) = items.get_mut(key)
        && let Some(resolved) = resolve(value, objects, 0)
      {
        reserve_value(resolved, parser)?;
        *value = resolved.clone();
      }
    }
    if let Some(Value::Array(params)) = items.get_mut(b"DecodeParms".as_slice()) {
      for value in params.iter_mut().filter(|value| matches!(value, Value::Ref(_, _))) {
        if let Some(resolved) = resolve(value, objects, 0) {
          reserve_value(resolved, parser)?;
          *value = resolved.clone();
        }
      }
    }
  }
  Some(dict)
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn length_references_and_lexical_boundaries() {
    let payload = b"literal endstream endobj 17 0 obj << /Length 3 >> stream\nfoo";
    for indirect in [false, true] {
      let length = if indirect { "2 0 R".to_owned() } else { payload.len().to_string() };
      let mut data =
        format!("%PDF-1.7\n1 0 obj << /Length {length} /BBox [0 0 1.5 -2.3] /Name /Fl#61teDecode /Label (stream \\( fake) >> stream\r\n")
          .into_bytes();
      data.extend_from_slice(payload);
      data.extend_from_slice(format!("\r\nendstream\nendobj\n2 0 obj {} endobj\n", payload.len()).as_bytes());
      let streams = streams(&data);
      assert_eq!(streams.len(), 1);
      assert_eq!(&data[streams[0].range.clone()], payload);
      assert_eq!(streams[0].dict.get(b"Name").and_then(Value::name), Some(b"FlateDecode".as_slice()));
    }
  }

  /// Whether the literal string opened at `start` runs to the end of `data`,
  /// scanned byte by byte.
  fn naive_unclosed(data: &[u8], start: usize) -> bool {
    let mut pos = start + 1;
    let mut nesting = 1;
    while nesting > 0 {
      let Some(&b) = data.get(pos) else { return true };
      pos += 1;
      match b {
        b'\\' if data.get(pos).is_none() => return true,
        b'\\' => pos += 1,
        b'(' => nesting += 1,
        b')' => nesting -= 1,
        _ => (),
      }
    }
    false
  }

  #[test]
  fn unclosed_string_profile_matches_a_scan_from_every_parenthesis() {
    let mut state = 0x2545_f491_4f6c_dd1du64;
    for _ in 0..2000 {
      let data: Vec<u8> = (0..14)
        .map(|_| {
          state ^= state << 13;
          state ^= state >> 7;
          state ^= state << 17;
          b"((()\\x"[(state % 6) as usize]
        })
        .collect();
      let Some(from) = (0..data.len()).find(|&q| data[q] == b'(' && naive_unclosed(&data, q)) else {
        continue;
      };
      let unclosed = unclosed_strings(&data, from);
      for q in (from..data.len()).filter(|&q| data[q] == b'(') {
        assert_eq!(
          unclosed[q - from],
          naive_unclosed(&data, q),
          "{:?} from {from} q {q}",
          String::from_utf8_lossy(&data)
        );
      }
    }
  }

  #[test]
  fn unterminated_strings_are_scanned_once_and_later_objects_still_parse() {
    // Every opener here starts a string that never closes; a scan per opener
    // would take quadratic time.
    let garbage: [Vec<u8>; 4] = [
      vec![b'('; 200_000],
      [vec![b'('; 200_000], vec![b'\\']].concat(),
      vec![b'<'; 200_000],
      b"<0".repeat(100_000),
    ];
    let object = b"\n1 0 obj << /Length 3 >> stream\nabc\nendstream\nendobj\n";
    for (i, garbage) in garbage.iter().enumerate() {
      let data = [&b"%PDF-1.7\n"[..], &object[..], garbage].concat();
      let streams = streams(&data);
      assert_eq!(streams.len(), 1, "case {i}");
      assert_eq!(&data[streams[0].range.clone()], b"abc", "case {i}");
    }
    let mut data = b"%PDF-1.7\n".to_vec();
    data.extend(std::iter::repeat_n(b'(', 200_000));
    data.extend_from_slice(object);
    let streams = streams(&data);
    assert_eq!(streams.len(), 1);
    assert_eq!(&data[streams[0].range.clone()], b"abc");
  }

  #[test]
  fn unresolved_or_conflicting_lengths_are_not_transformed() {
    for length in ["-1", "1.5", "999999", "2 0 R", "18446744073709551616"] {
      let data = format!("%PDF\n1 0 obj << /Length {length} >> stream\nabc\nendstream\nendobj\n");
      assert!(streams(data.as_bytes()).is_empty());
    }
    let data = b"%PDF\n1 0 obj << /Length 2 0 R >> stream\nabc\nendstream\nendobj\n2 0 obj 3 endobj\n2 0 obj 4 endobj\n";
    assert!(streams(data).is_empty());
  }

  #[test]
  fn resolves_filter_and_parameter_arrays_without_losing_nulls() {
    let data = b"%PDF\n1 0 obj << /Length 2 /Filter 2 0 R /DecodeParms [null 3 0 R] >> stream\n00\nendstream\nendobj\n2 0 obj [/AHx /Fl] endobj\n3 0 obj << /Predictor 15 /Columns 7 >> endobj\n";
    let streams = streams(data);
    assert_eq!(streams.len(), 1);
    let Some(Value::Array(params)) = streams[0].dict.get(b"DecodeParms") else {
      panic!()
    };
    assert!(matches!(params[0], Value::Null));
    assert_eq!(params[1].get(b"Predictor").and_then(Value::int), Some(15));
  }

  #[test]
  fn decode_parms_charges_only_indirect_values_at_metadata_limit() {
    for over in [0, 1] {
      let name = vec![b'x'; PDF_METADATA_BYTES - 64 + over];
      let objects = BTreeMap::from([((2, 0), Value::Name(name))]);
      let dict = Value::Dict(BTreeMap::from([(
        b"DecodeParms".to_vec(),
        Value::Array(vec![Value::Null, Value::Dict(BTreeMap::new()), Value::Ref(2, 0)]),
      )]));
      let mut parser = Parser::new(PdfInput::Slice(b""), 0);
      let resolved = resolve_dict(dict, &objects, &mut parser);
      if over == 0 {
        let Some(Value::Array(params)) = resolved.as_ref().and_then(|value| value.get(b"DecodeParms")) else {
          panic!("DecodeParms at the byte limit should resolve");
        };
        assert!(matches!(params.as_slice(), [Value::Null, Value::Dict(_), Value::Name(_)]));
        assert_eq!(parser.metadata_remaining, Some(0));
      } else {
        assert!(resolved.is_none());
        assert_eq!(parser.metadata_remaining, None);
      }
    }
  }
}
