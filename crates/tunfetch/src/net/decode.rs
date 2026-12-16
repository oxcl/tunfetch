//! Automatic response body decompression.
//!
//! Mirrors Workers `fetch()` as observed in workerd: a body whose
//! `Content-Encoding` is exactly `gzip` or `br` is decoded transparently;
//! anything else (`deflate`, `zstd`, stacked encodings such as `gzip, br`, ...)
//! is passed through untouched. The `Content-Encoding` and `Content-Length`
//! response headers are left as received (workerd does not rewrite them).

use bytes::{Buf, Bytes, BytesMut};
use flate2::{Crc, Decompress, FlushDecompress, Status};

/// Upper bound on the size of one decoded chunk. Decoding is pull-based so a
/// small, highly compressed input (a "zip bomb") never materialises more than
/// this much output at once.
pub const MAX_DECODED_CHUNK: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("failed to decode {encoding} response body: {message}")]
pub struct DecodeError {
    pub encoding: &'static str,
    pub message: String,
}

/// Incremental decoder for one response body.
///
/// Compressed bytes are queued with [`push`](Self::push) (and end of input is
/// signalled with [`finish_input`](Self::finish_input)); decoded output is then
/// pulled with [`next_chunk`](Self::next_chunk), at most
/// [`MAX_DECODED_CHUNK`] bytes at a time.
pub struct ContentDecoder {
    codec: Codec,
    /// Compressed bytes not consumed yet.
    input: Bytes,
    /// Whether any input was fed; an empty body is not a truncated stream.
    saw_input: bool,
    /// No more input will be pushed.
    eof: bool,
    /// The stream ended (successfully or not); nothing more to emit.
    done: bool,
    scratch: Box<[u8]>,
}

type BrotliState = brotli_decompressor::BrotliState<
    brotli_decompressor::StandardAlloc,
    brotli_decompressor::StandardAlloc,
    brotli_decompressor::StandardAlloc,
>;

enum Codec {
    Gzip(Box<Gzip>),
    Brotli(Box<BrotliState>),
}

/// Outcome of one `fill` call on a codec.
#[derive(Debug, PartialEq, Eq)]
enum Progress {
    /// The output buffer is full; call again.
    Full,
    /// The input is exhausted in the middle of the stream.
    NeedInput,
    /// The input is exhausted at a gzip member boundary: a valid end of
    /// stream, though another member may follow.
    Boundary,
    /// The stream is complete (brotli); no further input is allowed.
    Finished,
}

impl std::fmt::Debug for ContentDecoder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.encoding())
    }
}

impl ContentDecoder {
    /// Pick a decoder for the given `Content-Encoding` header values, if the
    /// encoding is one Workers `fetch()` decodes.
    pub fn for_content_encoding<'a>(mut values: impl Iterator<Item = &'a [u8]>) -> Option<Self> {
        let first = values.next()?;
        if values.next().is_some() {
            return None; // several Content-Encoding headers = stacked encodings
        }
        let value = std::str::from_utf8(first).ok()?.trim();
        if value.eq_ignore_ascii_case("gzip") {
            Some(ContentDecoder::new(Codec::Gzip(Box::new(Gzip::new()))))
        } else if value.eq_ignore_ascii_case("br") {
            // Standard (RFC 7932) windows only: "large window" streams could
            // ask for a 1 GiB ring buffer.
            let alloc = brotli_decompressor::StandardAlloc::default;
            Some(ContentDecoder::new(Codec::Brotli(Box::new(BrotliState::new_strict(
                alloc(),
                alloc(),
                alloc(),
            )))))
        } else {
            None
        }
    }

    fn new(codec: Codec) -> Self {
        ContentDecoder {
            codec,
            input: Bytes::new(),
            saw_input: false,
            eof: false,
            done: false,
            scratch: vec![0; MAX_DECODED_CHUNK].into_boxed_slice(),
        }
    }

    pub fn for_headers(headers: &http::HeaderMap) -> Option<Self> {
        Self::for_content_encoding(
            headers.get_all(http::header::CONTENT_ENCODING).iter().map(|v| v.as_bytes()),
        )
    }

    pub fn encoding(&self) -> &'static str {
        match self.codec {
            Codec::Gzip(_) => "gzip",
            Codec::Brotli(_) => "br",
        }
    }

    fn error(&mut self, message: impl Into<String>) -> DecodeError {
        self.done = true;
        self.input = Bytes::new();
        DecodeError { encoding: self.encoding(), message: message.into() }
    }

    /// Queue compressed bytes.
    pub fn push(&mut self, data: Bytes) {
        if data.is_empty() || self.done {
            return;
        }
        self.saw_input = true;
        if self.input.is_empty() {
            self.input = data;
        } else {
            let mut joined = BytesMut::with_capacity(self.input.len() + data.len());
            joined.extend_from_slice(&self.input);
            joined.extend_from_slice(&data);
            self.input = joined.freeze();
        }
    }

    /// Signal that no more input will be pushed.
    pub fn finish_input(&mut self) {
        self.eof = true;
    }

    /// Whether the stream ended: no further output will be produced.
    pub fn is_done(&self) -> bool {
        self.done
    }

    /// Pull the next decoded chunk (at most [`MAX_DECODED_CHUNK`] bytes).
    ///
    /// `Ok(None)` means more input is needed or, once [`is_done`](Self::is_done),
    /// that the stream is complete. A truncated stream is an error once
    /// [`finish_input`](Self::finish_input) has been called.
    pub fn next_chunk(&mut self) -> Result<Option<Bytes>, DecodeError> {
        if self.done {
            return Ok(None);
        }
        let result = match &mut self.codec {
            Codec::Gzip(gz) => gz.fill(&mut self.input, &mut self.scratch),
            Codec::Brotli(state) => brotli_fill(state, &mut self.input, &mut self.scratch),
        };
        let (produced, progress) = match result {
            Ok(r) => r,
            Err(message) => return Err(self.error(message)),
        };
        if produced > 0 {
            return Ok(Some(Bytes::copy_from_slice(&self.scratch[..produced])));
        }
        match progress {
            Progress::Full => Err(self.error("decoder made no progress")),
            Progress::Finished if !self.input.is_empty() => {
                Err(self.error("unexpected data after the end of the compressed stream"))
            }
            // Wait for the end of input so trailing data is still rejected.
            Progress::Finished | Progress::Boundary | Progress::NeedInput if !self.eof => Ok(None),
            Progress::Finished | Progress::Boundary => {
                self.done = true;
                Ok(None)
            }
            Progress::NeedInput if !self.saw_input => {
                self.done = true; // empty body
                Ok(None)
            }
            Progress::NeedInput => Err(self.error("unexpected end of compressed stream")),
        }
    }
}

fn brotli_fill(
    state: &mut BrotliState,
    input: &mut Bytes,
    out: &mut [u8],
) -> Result<(usize, Progress), String> {
    use brotli_decompressor::BrotliResult;
    let (mut avail_in, mut in_off) = (input.len(), 0);
    let (mut avail_out, mut out_off, mut total_out) = (out.len(), 0, 0);
    let result = brotli_decompressor::BrotliDecompressStream(
        &mut avail_in,
        &mut in_off,
        input,
        &mut avail_out,
        &mut out_off,
        out,
        &mut total_out,
        state,
    );
    input.advance(in_off);
    let progress = match result {
        BrotliResult::ResultSuccess => Progress::Finished,
        BrotliResult::NeedsMoreInput => Progress::NeedInput,
        BrotliResult::NeedsMoreOutput => Progress::Full,
        BrotliResult::ResultFailure => return Err("invalid brotli data".into()),
    };
    Ok((out_off, progress))
}

// ---------------------------------------------------------------------------
// gzip (RFC 1952): incremental member framing around raw deflate
// ---------------------------------------------------------------------------

const FHCRC: u8 = 0x02;
const FEXTRA: u8 = 0x04;
const FNAME: u8 = 0x08;
const FCOMMENT: u8 = 0x10;
const FRESERVED: u8 = 0xe0;

enum GzState {
    Header { buf: [u8; 10], len: usize },
    ExtraLen { buf: [u8; 2], len: usize },
    Extra { remaining: usize },
    Name,
    Comment,
    HeaderCrc { buf: [u8; 2], len: usize },
    Body,
    Trailer { buf: [u8; 8], len: usize },
    /// A member was fully decoded; another may follow.
    MemberEnd,
}

struct Gzip {
    state: GzState,
    flags: u8,
    /// CRC of the header bytes, kept only when the header carries FHCRC.
    header_crc: Option<Crc>,
    inflate: Decompress,
    crc: Crc,
}

/// Copy as many bytes as fit from `input` into `buf[*len..]`; returns the
/// copied bytes.
fn fill_buf(input: &mut Bytes, buf: &mut [u8], len: &mut usize) -> Bytes {
    let n = (buf.len() - *len).min(input.len());
    let taken = input.split_to(n);
    buf[*len..*len + n].copy_from_slice(&taken);
    *len += n;
    taken
}

impl Gzip {
    fn new() -> Self {
        Gzip {
            state: GzState::Header { buf: [0; 10], len: 0 },
            flags: 0,
            header_crc: None,
            inflate: Decompress::new(false),
            crc: Crc::new(),
        }
    }

    fn hash_header(&mut self, bytes: &[u8]) {
        if let Some(crc) = self.header_crc.as_mut() {
            crc.update(bytes);
        }
    }

    /// State that follows the optional header field(s) before `next`.
    fn after_extra(&self) -> GzState {
        if self.flags & FNAME != 0 {
            GzState::Name
        } else {
            self.after_name()
        }
    }

    fn after_name(&self) -> GzState {
        if self.flags & FCOMMENT != 0 {
            GzState::Comment
        } else {
            self.after_comment()
        }
    }

    fn after_comment(&self) -> GzState {
        if self.flags & FHCRC != 0 {
            GzState::HeaderCrc { buf: [0; 2], len: 0 }
        } else {
            GzState::Body
        }
    }

    /// Decode from `input` into `out` until `out` is full or `input` runs out.
    fn fill(&mut self, input: &mut Bytes, out: &mut [u8]) -> Result<(usize, Progress), String> {
        let mut produced = 0;
        loop {
            if produced == out.len() {
                return Ok((produced, Progress::Full));
            }
            match &mut self.state {
                GzState::MemberEnd => {
                    if input.is_empty() {
                        return Ok((produced, Progress::Boundary));
                    }
                    self.state = GzState::Header { buf: [0; 10], len: 0 };
                }
                GzState::Body => {
                    let (before_in, before_out) = (self.inflate.total_in(), self.inflate.total_out());
                    let status = self
                        .inflate
                        .decompress(input, &mut out[produced..], FlushDecompress::None)
                        .map_err(|e| e.to_string())?;
                    let consumed = (self.inflate.total_in() - before_in) as usize;
                    let written = (self.inflate.total_out() - before_out) as usize;
                    input.advance(consumed);
                    self.crc.update(&out[produced..produced + written]);
                    produced += written;
                    if status == Status::StreamEnd {
                        self.state = GzState::Trailer { buf: [0; 8], len: 0 };
                    } else if consumed == 0 && written == 0 {
                        return Ok((produced, Progress::NeedInput));
                    }
                }
                _ if input.is_empty() => return Ok((produced, Progress::NeedInput)),
                GzState::Header { buf, len } => {
                    fill_buf(input, buf, len);
                    if *len < buf.len() {
                        continue;
                    }
                    let buf = *buf;
                    if buf[0] != 0x1f || buf[1] != 0x8b || buf[2] != 8 {
                        return Err("invalid gzip header".into());
                    }
                    if buf[3] & FRESERVED != 0 {
                        return Err("invalid gzip header flags".into());
                    }
                    self.flags = buf[3];
                    self.header_crc = (self.flags & FHCRC != 0).then(Crc::new);
                    self.hash_header(&buf);
                    self.state = if self.flags & FEXTRA != 0 {
                        GzState::ExtraLen { buf: [0; 2], len: 0 }
                    } else {
                        self.after_extra()
                    };
                }
                GzState::ExtraLen { buf, len } => {
                    let taken = fill_buf(input, buf, len);
                    let complete = (*len == buf.len()).then(|| u16::from_le_bytes(*buf));
                    self.hash_header(&taken);
                    if let Some(xlen) = complete {
                        self.state = GzState::Extra { remaining: xlen as usize };
                    }
                }
                GzState::Extra { remaining } => {
                    let taken = input.split_to((*remaining).min(input.len()));
                    *remaining -= taken.len();
                    let complete = *remaining == 0;
                    self.hash_header(&taken);
                    if complete {
                        self.state = self.after_extra();
                    }
                }
                GzState::Name | GzState::Comment => {
                    let is_name = matches!(self.state, GzState::Name);
                    let nul = input.iter().position(|&b| b == 0);
                    let taken = input.split_to(nul.map_or(input.len(), |i| i + 1));
                    self.hash_header(&taken);
                    if nul.is_some() {
                        self.state = if is_name { self.after_name() } else { self.after_comment() };
                    }
                }
                GzState::HeaderCrc { buf, len } => {
                    fill_buf(input, buf, len);
                    if *len < buf.len() {
                        continue;
                    }
                    let expected = u16::from_le_bytes(*buf);
                    let actual = self.header_crc.take().map_or(0, |c| c.sum() as u16);
                    if expected != actual {
                        return Err("gzip header checksum mismatch".into());
                    }
                    self.state = GzState::Body;
                }
                GzState::Trailer { buf, len } => {
                    fill_buf(input, buf, len);
                    if *len < buf.len() {
                        continue;
                    }
                    let crc = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]);
                    let size = u32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]);
                    if crc != self.crc.sum() || size != self.crc.amount() {
                        return Err("corrupt gzip stream does not have a matching checksum".into());
                    }
                    self.inflate.reset(false);
                    self.crc.reset();
                    self.state = GzState::MemberEnd;
                }
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::Write;

    pub(crate) fn gzip(data: &[u8]) -> Vec<u8> {
        let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        e.write_all(data).unwrap();
        e.finish().unwrap()
    }

    pub(crate) fn deflate(data: &[u8]) -> Vec<u8> {
        let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        e.write_all(data).unwrap();
        e.finish().unwrap()
    }

    // Pre-computed with `zlib.brotliCompressSync('{"brotli":true,"hello":"world"}')`.
    pub(crate) const BROTLI_JSON: &[u8] = &[
        0x0b, 0x0f, 0x80, 0x7b, 0x22, 0x62, 0x72, 0x6f, 0x74, 0x6c, 0x69, 0x22, 0x3a, 0x74, 0x72,
        0x75, 0x65, 0x2c, 0x22, 0x68, 0x65, 0x6c, 0x6c, 0x6f, 0x22, 0x3a, 0x22, 0x77, 0x6f, 0x72,
        0x6c, 0x64, 0x22, 0x7d, 0x03,
    ];
    // `zlib.brotliCompressSync(Buffer.alloc(4 << 20, 0x61))`: 14 bytes -> 4 MiB of 'a'.
    pub(crate) const BROTLI_4MIB_OF_A: &[u8] =
        &[0x9b, 0xff, 0xff, 0x3f, 0xf8, 0x25, 0xc2, 0xe2, 0xb1, 0x40, 0x20, 0xf7, 0xfe, 0x07];
    pub(crate) const BROTLI_JSON_PLAIN: &[u8] = br#"{"brotli":true,"hello":"world"}"#;

    fn decoder(value: &str) -> Option<ContentDecoder> {
        ContentDecoder::for_content_encoding(std::iter::once(value.as_bytes()))
    }

    /// Pull every available chunk, checking the size cap.
    fn drain(d: &mut ContentDecoder, out: &mut Vec<u8>) -> Result<(), DecodeError> {
        while let Some(chunk) = d.next_chunk()? {
            assert!(!chunk.is_empty() && chunk.len() <= MAX_DECODED_CHUNK);
            out.extend_from_slice(&chunk);
        }
        Ok(())
    }

    fn decode_all(mut d: ContentDecoder, input: &[u8], chunk: usize) -> Result<Vec<u8>, DecodeError> {
        let mut out = Vec::new();
        for c in input.chunks(chunk.max(1)) {
            d.push(Bytes::copy_from_slice(c));
            drain(&mut d, &mut out)?;
        }
        d.finish_input();
        drain(&mut d, &mut out)?;
        assert!(d.is_done());
        Ok(out)
    }

    fn gzip_with_header(data: &[u8]) -> Vec<u8> {
        let mut e = flate2::GzBuilder::new()
            .filename("file.txt")
            .comment("a comment")
            .extra(vec![1, 2, 3, 4, 5])
            .write(Vec::new(), flate2::Compression::default());
        e.write_all(data).unwrap();
        let mut out = e.finish().unwrap();
        // Add an FHCRC field (CRC-16 of the header) by hand.
        let header_len = 10 + 2 + 5 + b"file.txt\0".len() + b"a comment\0".len();
        out[3] |= FHCRC;
        let mut crc = Crc::new();
        crc.update(&out[..header_len]);
        let hcrc = (crc.sum() as u16).to_le_bytes();
        out.splice(header_len..header_len, hcrc);
        out
    }

    #[test]
    fn gzip_bomb_output_is_bounded() {
        let plain = vec![0u8; 8 << 20];
        let compressed = gzip(&plain);
        let out = decode_all(decoder("gzip").unwrap(), &compressed, compressed.len()).unwrap();
        assert_eq!(out.len(), plain.len());
    }

    #[test]
    fn brotli_bomb_output_is_bounded() {
        let out = decode_all(decoder("br").unwrap(), BROTLI_4MIB_OF_A, 64).unwrap();
        assert_eq!(out.len(), 4 << 20);
        assert!(out.iter().all(|&b| b == b'a'));
    }

    #[test]
    fn complete_stream_is_fully_available_before_end_of_input() {
        // No output may be held back waiting for more input (streaming bodies).
        let plain: Vec<u8> = (0..200_000u32).flat_map(|i| (i % 7).to_le_bytes()).collect();
        let cases = [
            ("gzip", gzip(&plain), plain.len()),
            ("gzip", gzip(&vec![b'x'; 1 << 20]), 1 << 20),
            ("br", BROTLI_4MIB_OF_A.to_vec(), 4 << 20),
        ];
        for (encoding, compressed, expected) in cases {
            let mut d = decoder(encoding).unwrap();
            d.push(Bytes::from(compressed));
            let mut out = Vec::new();
            drain(&mut d, &mut out).unwrap();
            assert_eq!(out.len(), expected, "{encoding}");
        }
    }

    #[test]
    fn decodes_gzip_with_optional_header_fields() {
        let data = b"header fields ".repeat(40);
        let compressed = gzip_with_header(&data);
        assert_eq!(decode_all(decoder("gzip").unwrap(), &compressed, 1).unwrap(), data);
        assert_eq!(decode_all(decoder("gzip").unwrap(), &compressed, 1000).unwrap(), data);
    }

    #[test]
    fn gzip_header_crc_mismatch_is_an_error() {
        let mut compressed = gzip_with_header(b"x");
        let header_len = 10 + 2 + 5 + 9 + 10;
        compressed[header_len] ^= 0xff;
        assert!(decode_all(decoder("gzip").unwrap(), &compressed, 100).is_err());
    }

    #[test]
    fn gzip_body_crc_mismatch_is_an_error() {
        let mut compressed = gzip(b"checksum me");
        let n = compressed.len();
        compressed[n - 8] ^= 0x01;
        assert!(decode_all(decoder("gzip").unwrap(), &compressed, 3).is_err());
        let mut compressed = gzip(b"size me");
        let n = compressed.len();
        compressed[n - 1] ^= 0x01;
        assert!(decode_all(decoder("gzip").unwrap(), &compressed, 3).is_err());
    }

    #[test]
    fn trailing_garbage_is_an_error() {
        let mut compressed = gzip(b"payload");
        compressed.extend_from_slice(b"garbage!!!!!");
        assert!(decode_all(decoder("gzip").unwrap(), &compressed, 5).is_err());
        let mut br = BROTLI_JSON.to_vec();
        br.extend_from_slice(b"junk");
        assert!(decode_all(decoder("br").unwrap(), &br, 64).is_err());
    }

    #[test]
    fn trailing_data_in_a_later_chunk_is_an_error() {
        for (encoding, compressed) in [("gzip", gzip(b"payload")), ("br", BROTLI_JSON.to_vec())] {
            let mut d = decoder(encoding).unwrap();
            let mut out = Vec::new();
            d.push(Bytes::from(compressed));
            drain(&mut d, &mut out).unwrap();
            assert!(!d.is_done());
            d.push(Bytes::from_static(b"trailing junk"));
            assert!(drain(&mut d, &mut out).is_err(), "{encoding}");
        }
    }

    #[test]
    fn truncated_gzip_member_header_is_an_error() {
        let mut compressed = gzip(b"one");
        compressed.extend_from_slice(&gzip(b"two")[..4]);
        assert!(decode_all(decoder("gzip").unwrap(), &compressed, 2).is_err());
    }

    #[test]
    fn errors_are_sticky() {
        let mut d = decoder("gzip").unwrap();
        d.push(Bytes::from_static(b"definitely not gzip"));
        assert!(d.next_chunk().is_err());
        assert!(d.is_done());
        assert_eq!(d.next_chunk(), Ok(None));
    }

    #[test]
    fn selects_gzip_and_br_only() {
        assert_eq!(decoder("gzip").unwrap().encoding(), "gzip");
        assert_eq!(decoder(" GZIP ").unwrap().encoding(), "gzip");
        assert_eq!(decoder("br").unwrap().encoding(), "br");
        for other in ["deflate", "deflate-raw", "identity", "zstd", "gzip, br", "x-gzip", ""] {
            assert!(decoder(other).is_none(), "{other} must not be decoded");
        }
    }

    #[test]
    fn no_header_no_decoder() {
        assert!(ContentDecoder::for_headers(&http::HeaderMap::new()).is_none());
    }

    #[test]
    fn repeated_content_encoding_headers_are_not_decoded() {
        let mut h = http::HeaderMap::new();
        h.append("content-encoding", "gzip".parse().unwrap());
        h.append("content-encoding", "br".parse().unwrap());
        assert!(ContentDecoder::for_headers(&h).is_none());
    }

    #[test]
    fn decodes_gzip_in_one_chunk_and_byte_by_byte() {
        let data = b"hello gzip world ".repeat(100);
        let compressed = gzip(&data);
        assert_eq!(decode_all(decoder("gzip").unwrap(), &compressed, compressed.len()).unwrap(), data);
        assert_eq!(decode_all(decoder("gzip").unwrap(), &compressed, 1).unwrap(), data);
    }

    #[test]
    fn decodes_concatenated_gzip_members() {
        let mut compressed = gzip(b"one ");
        compressed.extend(gzip(b"two"));
        assert_eq!(decode_all(decoder("gzip").unwrap(), &compressed, 7).unwrap(), b"one two");
    }

    #[test]
    fn decodes_brotli() {
        assert_eq!(decode_all(decoder("br").unwrap(), BROTLI_JSON, 64).unwrap(), BROTLI_JSON_PLAIN);
        assert_eq!(decode_all(decoder("br").unwrap(), BROTLI_JSON, 1).unwrap(), BROTLI_JSON_PLAIN);
    }

    #[test]
    fn invalid_gzip_is_an_error() {
        assert!(decode_all(decoder("gzip").unwrap(), b"definitely not gzip data", 100).is_err());
    }

    #[test]
    fn truncated_gzip_is_an_error() {
        let compressed = gzip(&b"truncate me please ".repeat(50));
        let cut = &compressed[..compressed.len() / 2];
        assert!(decode_all(decoder("gzip").unwrap(), cut, 100).is_err());
    }

    #[test]
    fn truncated_brotli_is_an_error() {
        let cut = &BROTLI_JSON[..BROTLI_JSON.len() - 3];
        assert!(decode_all(decoder("br").unwrap(), cut, 100).is_err());
    }

    #[test]
    fn invalid_brotli_is_an_error() {
        assert!(decode_all(decoder("br").unwrap(), &[0xff; 32], 100).is_err());
    }

    #[test]
    fn empty_gzip_body_is_an_error_free_empty_output() {
        // A gzip-labelled but empty body (e.g. HEAD-like) decodes to nothing.
        let d = decoder("gzip").unwrap();
        assert_eq!(decode_all(d, b"", 1).unwrap(), b"");
    }
}
