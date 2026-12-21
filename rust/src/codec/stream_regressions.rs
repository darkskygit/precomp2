//! Integration of container bounds with native buffered and streaming codecs.

use std::io::{self, Cursor, Read, Seek, SeekFrom, Write};

use super::{
  DecodeConfig, EncodeConfig, Pcf2File, Pcf2Segment, SegmentKind, decode_bytes, decode_reader, encode_bytes, encode_reader,
  encode_reader_with_limit,
};
use crate::Error;

const JPG: &[u8] = include_bytes!("../../../fixtures/minimal.jpg");

fn stream_encode(data: &[u8]) -> Vec<u8> {
  stream_encode_with_config(data, &EncodeConfig::default())
}

fn stream_encode_with_config(data: &[u8], config: &EncodeConfig) -> Vec<u8> {
  let mut encoded = Vec::new();
  encode_reader(Cursor::new(data), &mut encoded, config).unwrap();
  encoded
}

fn check_both(data: &[u8], kinds: &[u8]) {
  check_both_with_config(data, kinds, &EncodeConfig::default());
}

fn check_both_with_config(data: &[u8], kinds: &[u8], config: &EncodeConfig) {
  for encoded in [encode_bytes(data, config).unwrap(), stream_encode_with_config(data, config)] {
    check_wire(data, &encoded, kinds);
  }
}

fn check_wire(data: &[u8], encoded: &[u8], kinds: &[u8]) {
  let mut decoded = Vec::new();
  decode_reader(Cursor::new(encoded), &mut decoded, &DecodeConfig::default()).unwrap();
  assert_eq!(decoded, data);
  assert_eq!(decode_bytes(encoded, &DecodeConfig::default()).unwrap(), data);
  let frames = Pcf2File::decode(encoded).unwrap().segments;
  assert!(frames.iter().all(|s| s.kind != 0 || s.orig_len <= 65_536));
  assert_eq!(frames.iter().filter(|s| s.kind != 0).map(|s| s.kind).collect::<Vec<_>>(), kinds);
}

fn local_record(data: &[u8], method: u16, plain: &[u8], out: &mut Vec<u8>) {
  out.extend(b"PK\x03\x04");
  out.extend(20u16.to_le_bytes());
  out.extend(0u16.to_le_bytes());
  out.extend(method.to_le_bytes());
  out.extend(0u32.to_le_bytes());
  out.extend(crc32fast::hash(plain).to_le_bytes());
  out.extend((data.len() as u32).to_le_bytes());
  out.extend((plain.len() as u32).to_le_bytes());
  out.extend([0; 4]);
  out.extend(data);
}

#[test]
fn zip_xhtml_exceeding_wire_limit_is_literal_and_following_cover_transforms() {
  let chapter = b"<p>repeated sentence in the XHTML chapter</p>\n".repeat(100_000);
  let mut deflate = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
  deflate.write_all(&chapter).unwrap();
  let compressed = deflate.finish().unwrap();
  assert!(chapter.len() as u64 > crate::pcf2::segment_data_limit(compressed.len() as u64, u64::MAX));
  let mut book = Vec::new();
  local_record(&compressed, 8, &chapter, &mut book);
  local_record(JPG, 0, JPG, &mut book);
  check_both(&book, &[SegmentKind::Jpg as u8]);
}

fn zip_directory_book(rows: usize) -> Vec<u8> {
  let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
  let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
  for i in 1..rows {
    writer.start_file(i.to_string(), options).unwrap();
  }
  writer.start_file("cover.jpg", options).unwrap();
  writer.write_all(JPG).unwrap();
  writer.finish().unwrap().into_inner()
}

struct ReadProbe<'a> {
  data: Cursor<&'a [u8]>,
  reads: usize,
  fail_at: Option<usize>,
  size_limit: usize,
}

impl Read for ReadProbe<'_> {
  fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
    self.reads += 1;
    if self.fail_at == Some(self.reads) {
      return Err(io::Error::other("one directory/source read failed"));
    }
    let want = out.len().min(self.size_limit);
    self.data.read(&mut out[..want])
  }
}

impl Seek for ReadProbe<'_> {
  fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
    self.data.seek(pos)
  }
}

#[test]
fn default_stream_limit_skips_zip_payload_above_16_mib() {
  let payload = vec![0; 16 * 1024 * 1024 + 1];
  let mut book = Vec::new();
  local_record(&payload, 0, &payload, &mut book);
  let source = || ReadProbe {
    data: Cursor::new(&book),
    reads: 0,
    fail_at: None,
    size_limit: usize::MAX,
  };
  let config = EncodeConfig::default();
  let mut default = source();
  encode_reader(&mut default, io::sink(), &config).unwrap();
  let mut explicit = source();
  encode_reader_with_limit(&mut explicit, io::sink(), &config, 128 * 1024 * 1024).unwrap();
  assert_eq!(explicit.reads - default.reads, payload.len().div_ceil(65_536));
}

#[test]
fn zip_directory_exact_count_limit_one_shot_io_and_local_count_limit() {
  for rows in [100_000, 100_001] {
    let book = zip_directory_book(rows);
    let kinds: &[u8] = if rows == 100_000 { &[5] } else { &[] };
    check_both(&book, kinds);
    if rows == 100_000 {
      let mut extreme = book.clone();
      let locator = memchr::memmem::rfind(&extreme, b"PK\x06\x07").unwrap();
      extreme[locator + 8..locator + 16].copy_from_slice(&u64::MAX.to_le_bytes());
      check_both(&extreme, &[]);
    }

    let mut local = Vec::new();
    local_record(JPG, 0, JPG, &mut local);
    for _ in 1..rows {
      local_record(&[], 0, &[], &mut local);
    }
    check_both(&local, kinds);
  }
  let book = zip_directory_book(2);
  for fail_at in [2, 3] {
    let mut source = ReadProbe {
      data: Cursor::new(&book),
      reads: 0,
      fail_at: Some(fail_at),
      size_limit: usize::MAX,
    };
    let result = encode_reader(&mut source, Vec::new(), &EncodeConfig::default());
    assert!(matches!(result, Err(Error::Io(err)) if err.to_string() == "one directory/source read failed"));
    assert_eq!(source.reads, fail_at);
  }
}

#[test]
fn zip_damaged_entry_bounds_encryption_and_directory_order_are_lossless() {
  let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
  let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
  for name in ["first.jpg", "second.jpg"] {
    writer.start_file(name, options).unwrap();
    writer.write_all(JPG).unwrap();
  }
  let book = writer.finish().unwrap().into_inner();
  let first_cd = memchr::memmem::find(&book, b"PK\x01\x02").unwrap();
  let second_cd = first_cd + 46 + "first.jpg".len();
  let footer = second_cd + 46 + "second.jpg".len();
  let mut reversed = book[..first_cd].to_vec();
  reversed.extend(&book[second_cd..footer]);
  reversed.extend(&book[first_cd..second_cd]);
  reversed.extend(&book[footer..]);
  check_both(&reversed, &[5, 5]);

  let mut streaming = zip::ZipWriter::new_stream(Vec::new());
  streaming.start_file("zip64.jpg", options.large_file(true)).unwrap();
  streaming.write_all(JPG).unwrap();
  streaming.start_file("next.jpg", options).unwrap();
  streaming.write_all(JPG).unwrap();
  check_both(&streaming.finish().unwrap().into_inner(), &[5, 5]);

  let mut local_size = book.clone();
  local_size[18..22].copy_from_slice(&1u32.to_le_bytes());
  check_both(&local_size, &[5]);
  let mut overlap = book.clone();
  overlap[first_cd + 20..first_cd + 24].copy_from_slice(&250u32.to_le_bytes());
  check_both(&overlap, &[5]);
  let mut encrypted = book.clone();
  encrypted[6] = 1;
  encrypted[first_cd + 8] |= 1;
  check_both(&encrypted, &[5]);
  let mut bad_directory = book.clone();
  bad_directory[footer + 12..footer + 16].copy_from_slice(&50u32.to_le_bytes());
  check_both(&bad_directory, &[]);
  check_both(&book[..first_cd], &[5, 5]);

  let mut impossible = zip_directory_book(2);
  let footer = memchr::memmem::rfind(&impossible, b"PK\x05\x06").unwrap();
  impossible[footer + 16..footer + 20].copy_from_slice(&u32::MAX.to_le_bytes());
  check_both(&impossible, &[]);
}

#[test]
fn stream_short_reads_across_varints_and_transforms_and_stops_at_io_errors() {
  let transformed = Pcf2File::decode(encode_bytes(JPG, &EncodeConfig::default()).unwrap().as_slice())
    .unwrap()
    .segments
    .remove(0);
  let prefix = vec![0x41; 140_000];
  let mut wire = Vec::new();
  Pcf2File::from_segments(vec![Pcf2Segment::lit(prefix.clone()), transformed])
    .encode(&mut wire)
    .unwrap();
  let expected = [prefix.as_slice(), JPG].concat();
  for size_limit in [1, 7, 65_535] {
    let reader = ReadProbe {
      data: Cursor::new(&wire),
      reads: 0,
      fail_at: None,
      size_limit,
    };
    let mut decoded = Vec::new();
    decode_reader(reader, &mut decoded, &DecodeConfig::default()).unwrap();
    assert_eq!(decoded, expected);
  }
  let mut source = ReadProbe {
    data: Cursor::new(&wire),
    reads: 0,
    fail_at: Some(4),
    size_limit: 7,
  };
  assert!(matches!(
    decode_reader(&mut source, Vec::new(), &DecodeConfig::default()),
    Err(Error::Io(_))
  ));
  assert_eq!(source.reads, 4);
  let mut writes = 0;
  struct Writer<'a>(&'a mut usize);
  impl Write for Writer<'_> {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
      *self.0 += 1;
      Err(io::Error::other("sink stopped"))
    }
    fn flush(&mut self) -> io::Result<()> {
      Ok(())
    }
  }
  assert!(matches!(
    decode_reader(Cursor::new(&wire), Writer(&mut writes), &DecodeConfig::default()),
    Err(Error::Io(_))
  ));
  assert_eq!(writes, 1);
  let small = encode_bytes(JPG, &EncodeConfig::default()).unwrap();
  for cut in 0..small.len() {
    assert!(
      decode_reader(Cursor::new(&small[..cut]), Vec::new(), &DecodeConfig::default()).is_err(),
      "cut {cut}"
    );
  }
}

#[test]
fn pdf_windows_cross_pdf_tokens_bound_unclosed_reads_and_limit_metadata() {
  let mut deflate = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::none());
  deflate.write_all(b"Some PDF text for a stream.").unwrap();
  let compressed = deflate.finish().unwrap();
  let mut object = format!("1 0 obj\n<< /Length {} /Filter /FlateDecode >>\nstream\n", compressed.len()).into_bytes();
  object.extend(&compressed);
  object.extend(b"\nendstream\nendobj\n");
  for kw in [b"stream".as_slice(), b"endstream", b"endobj", b">>"] {
    let at = memchr::memmem::find(&object, kw).unwrap();
    let mut input = b"%PDF-1.4\n%".to_vec();
    input.resize(65_536 - at - kw.len() / 2 - 1, b'x');
    input.push(b'\n');
    input.extend(&object);
    assert_eq!(stream_encode(&input), encode_bytes(&input, &EncodeConfig::default()).unwrap());
    check_both(&input, &[10]);
  }
  for delimiter in *b"(<" {
    let mut input = b"%PDF-1.4\n1 0 obj\n".to_vec();
    input.resize(5 * 65_536, delimiter);
    // A hex string starts with one '<', while '<<' would start a dictionary.
    if delimiter == b'<' {
      input[18] = b'a';
    }
    let mut reader = ReadProbe {
      data: Cursor::new(&input),
      reads: 0,
      fail_at: None,
      size_limit: usize::MAX,
    };
    let mut wire = Vec::new();
    encode_reader(&mut reader, &mut wire, &EncodeConfig::default()).unwrap();
    assert!(reader.reads <= 20, "unclosed delimiter {delimiter} caused {} reads", reader.reads);
    assert_eq!(decode_bytes(&wire, &DecodeConfig::default()).unwrap(), input);
  }
  let mut crowded = b"%PDF-1.4\n".to_vec();
  crowded.extend(&object);
  for i in 2..=17_000 {
    writeln!(&mut crowded, "{i} 0 obj 7 endobj").unwrap();
  }
  check_both(&crowded, &[]);
}

#[test]
fn umd_and_palm_malformed_extents_preserve_all_bytes() {
  let mut umd = 0xDE9A9B89u32.to_le_bytes().to_vec();
  umd.extend(b"$");
  umd.extend(0u32.to_le_bytes());
  umd.extend(u32::MAX.to_le_bytes());
  umd.extend(JPG);
  check_both(&umd, &[]);
  let mut palm = vec![0; 102];
  palm[60..68].copy_from_slice(b"BOOKMOBI");
  palm[76..78].copy_from_slice(&4u16.to_be_bytes());
  check_both(&palm, &[]);
  palm[76..78].copy_from_slice(&2u16.to_be_bytes());
  palm[78..82].copy_from_slice(&102u32.to_be_bytes());
  palm[86..90].copy_from_slice(&101u32.to_be_bytes());
  palm.extend(JPG);
  check_both(&palm, &[]);
}

#[test]
fn fast_check_skips_raw_deflate_base64_and_known_compressed_formats() {
  let mut raw = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::none());
  raw.write_all(b"Headerless deflate payload").unwrap();
  let raw = raw.finish().unwrap();
  let base64 = b"Content-Transfer-Encoding: base64\r\n\r\nQmFzZTY0IGNyb3Nz\r\nLWxhbmd1YWdlIGlu\r\ndGVyb3AgcGF5bG9h\r\nZCBmb3IgUENGMiB2\r\nZXJpZmljYXRpb24u\r\n";

  for fast_check in [false, true] {
    let config = EncodeConfig {
      fast_check,
      ..EncodeConfig::default()
    };
    check_both_with_config(&raw, if fast_check { &[] } else { &[1] }, &config);
    check_both_with_config(base64, if fast_check { &[] } else { &[7] }, &config);
    for prefix in [b"ITSF".as_slice(), b"AT&TFORM"] {
      let mut data = prefix.to_vec();
      data.resize(140_000, b'!');
      let mut source = ReadProbe {
        data: Cursor::new(&data),
        reads: 0,
        fail_at: None,
        size_limit: 65_536,
      };
      let mut wire = Vec::new();
      encode_reader(&mut source, &mut wire, &config).unwrap();
      let file = Pcf2File::decode(wire.as_slice()).unwrap();
      assert!(file.segments.iter().all(|segment| segment.kind == 0 && segment.orig_len <= 65_536));
      assert_eq!(decode_bytes(&wire, &DecodeConfig::default()).unwrap(), data);
      let encoded = encode_bytes(&data, &config).unwrap();
      assert!(
        Pcf2File::decode(encoded.as_slice())
          .unwrap()
          .segments
          .iter()
          .all(|segment| segment.kind == 0)
      );
      assert_eq!(decode_bytes(&encoded, &DecodeConfig::default()).unwrap(), data);
    }
  }
}

#[test]
fn jpeg_switch_applies_to_standalone_zip_palm_and_umd_but_not_pdf_dct() {
  let zip = zip_directory_book(1);
  let mut palm = vec![0; 86];
  palm[60..68].copy_from_slice(b"BOOKMOBI");
  palm[76..78].copy_from_slice(&1u16.to_be_bytes());
  palm[78..82].copy_from_slice(&86u32.to_be_bytes());
  palm.extend_from_slice(JPG);
  let mut umd = b"\x89\x9b\x9a\xde$\0\0\0\0".to_vec();
  umd.extend(((JPG.len() + 9) as u32).to_le_bytes());
  umd.extend_from_slice(JPG);
  let pdf = include_bytes!("../../../fixtures/qpdf/jpeg-qstream.pdf");

  for fast_check in [false, true] {
    for enable_jpeg in [false, true] {
      let config = EncodeConfig {
        fast_check,
        enable_jpeg,
        ..EncodeConfig::default()
      };
      for input in [JPG, &zip, &palm, &umd] {
        check_both_with_config(input, if enable_jpeg { &[5] } else { &[] }, &config);
      }
      check_both_with_config(pdf, &[10], &config);
    }
  }
}

#[test]
fn palm_titles_with_other_magics_keep_bounded_jpeg_transforms() {
  let mut book = vec![0; 70_000];
  book[60..68].copy_from_slice(b"BOOKMOBI");
  book[77] = 2;
  book[78..82].copy_from_slice(&94u32.to_be_bytes());
  book[86..90].copy_from_slice(&70_000u32.to_be_bytes());
  book.extend_from_slice(JPG);
  for title in [b"ITSF Archive".as_slice(), b"CWS Chapter", b"UnityFS"] {
    book[..32].fill(0);
    book[..title.len()].copy_from_slice(title);
    for fast_check in [false, true] {
      for enable_jpeg in [true, false] {
        let config = EncodeConfig {
          fast_check,
          enable_jpeg,
          ..EncodeConfig::default()
        };
        let kinds: &[u8] = if enable_jpeg { &[5] } else { &[] };
        let mut streamed = Vec::new();
        encode_reader_with_limit(Cursor::new(&book), &mut streamed, &config, 512).unwrap();
        check_wire(&book, &streamed, kinds);
        check_wire(&book, &encode_bytes(&book, &config).unwrap(), kinds);
      }
    }
  }
}

#[test]
fn default_mode_keeps_base64_and_raw_deflate_with_other_magics() {
  let mut base64 = b"ITSF".to_vec();
  base64.extend([b'A'; 64]);
  base64.extend(b"\r\n");
  let mut raw = b"\x01\x00\x99\xffftyp".to_vec();
  raw.resize(5 + 0x9900, 0);
  for fast_check in [false, true] {
    let config = EncodeConfig {
      fast_check,
      ..EncodeConfig::default()
    };
    check_both_with_config(&base64, if fast_check { &[] } else { &[7] }, &config);
    check_both_with_config(&raw, if fast_check { &[] } else { &[1] }, &config);
  }
}
