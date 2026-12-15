//! Automatic response body decompression.
//!
//! Mirrors Workers `fetch()` as observed in workerd: a body whose
//! `Content-Encoding` is exactly `gzip` or `br` is decoded transparently;
//! anything else (`deflate`, `zstd`, stacked encodings such as `gzip, br`, ...)
//! is passed through untouched. The `Content-Encoding` and `Content-Length`
//! response headers are left as received (workerd does not rewrite them).

use std::io::Write;

use bytes::Bytes;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("failed to decode {encoding} response body: {message}")]
pub struct DecodeError {
    pub encoding: &'static str,
    pub message: String,
}

/// Incremental (push-based) decoder for one response body.
pub struct ContentDecoder {
    inner: Inner,
    /// Whether any input was fed; an empty body is not a truncated stream.
    saw_input: bool,
}

enum Inner {
    Gzip(flate2::write::MultiGzDecoder<Vec<u8>>),
    Brotli(Box<brotli_decompressor::DecompressorWriter<Vec<u8>>>),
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
            Some(ContentDecoder::new(Inner::Gzip(flate2::write::MultiGzDecoder::new(Vec::new()))))
        } else if value.eq_ignore_ascii_case("br") {
            Some(ContentDecoder::new(Inner::Brotli(Box::new(
                brotli_decompressor::DecompressorWriter::new(Vec::new(), 8 * 1024),
            ))))
        } else {
            None
        }
    }

    fn new(inner: Inner) -> Self {
        ContentDecoder { inner, saw_input: false }
    }

    pub fn for_headers(headers: &http::HeaderMap) -> Option<Self> {
        Self::for_content_encoding(
            headers.get_all(http::header::CONTENT_ENCODING).iter().map(|v| v.as_bytes()),
        )
    }

    pub fn encoding(&self) -> &'static str {
        match self.inner {
            Inner::Gzip(_) => "gzip",
            Inner::Brotli(_) => "br",
        }
    }

    fn error(&self, err: impl std::fmt::Display) -> DecodeError {
        DecodeError { encoding: self.encoding(), message: err.to_string() }
    }

    /// Feed compressed bytes, returning whatever decoded output is available.
    pub fn decode(&mut self, input: &[u8]) -> Result<Bytes, DecodeError> {
        if input.is_empty() {
            return Ok(Bytes::new());
        }
        self.saw_input = true;
        let result = match &mut self.inner {
            Inner::Gzip(d) => d.write_all(input).and_then(|_| d.flush()),
            Inner::Brotli(d) => d.write_all(input).and_then(|_| d.flush()),
        };
        result.map_err(|e| self.error(e))?;
        Ok(self.take_output())
    }

    /// Signal end of input. Fails if the compressed stream is truncated.
    pub fn finish(&mut self) -> Result<Bytes, DecodeError> {
        if !self.saw_input {
            return Ok(Bytes::new());
        }
        let result = match &mut self.inner {
            Inner::Gzip(d) => d.try_finish(),
            Inner::Brotli(d) => d.close(),
        };
        result.map_err(|e| self.error(e))?;
        Ok(self.take_output())
    }

    fn take_output(&mut self) -> Bytes {
        let out = match &mut self.inner {
            Inner::Gzip(d) => d.get_mut(),
            Inner::Brotli(d) => d.get_mut(),
        };
        Bytes::from(std::mem::take(out))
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
    pub(crate) const BROTLI_JSON_PLAIN: &[u8] = br#"{"brotli":true,"hello":"world"}"#;

    fn decoder(value: &str) -> Option<ContentDecoder> {
        ContentDecoder::for_content_encoding(std::iter::once(value.as_bytes()))
    }

    fn decode_all(mut d: ContentDecoder, input: &[u8], chunk: usize) -> Result<Vec<u8>, DecodeError> {
        let mut out = Vec::new();
        for c in input.chunks(chunk) {
            out.extend_from_slice(&d.decode(c)?);
        }
        out.extend_from_slice(&d.finish()?);
        Ok(out)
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
