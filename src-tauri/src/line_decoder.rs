use crate::errors::AppError;

pub const DEFAULT_MAX_LINE_BYTES: usize = 65_536;

pub struct LineDecoder {
    pending: Vec<u8>,
    scanned: usize,
    max_line_bytes: usize,
}

impl LineDecoder {
    pub fn new() -> Self {
        Self::with_max_line_bytes(DEFAULT_MAX_LINE_BYTES)
    }

    pub fn with_max_line_bytes(max_line_bytes: usize) -> Self {
        Self {
            pending: Vec::new(),
            scanned: 0,
            max_line_bytes,
        }
    }

    pub fn set_max_line_bytes(&mut self, max_line_bytes: usize) {
        self.max_line_bytes = max_line_bytes;
    }

    /// Removes and returns bytes not yet terminated by a newline, for
    /// callers switching the stream to counted raw reads.
    pub fn take_pending(&mut self) -> Vec<u8> {
        self.scanned = 0;
        std::mem::take(&mut self.pending)
    }

    pub fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    pub fn push(&mut self, chunk: &[u8]) -> Result<Vec<String>, AppError> {
        self.pending.extend_from_slice(chunk);

        let mut lines = Vec::new();
        let mut start = 0usize;

        for index in self.scanned..self.pending.len() {
            if self.pending[index] != b'\n' {
                continue;
            }
            let line_bytes = &self.pending[start..index];
            if line_bytes.len() > self.max_line_bytes {
                return Err(self.line_too_long());
            }
            lines.push(self.decode(line_bytes)?);
            start = index + 1;
        }

        if start > 0 {
            self.pending.drain(..start);
            self.scanned = 0;
        } else {
            self.scanned = self.pending.len();
        }

        if self.pending.len() > self.max_line_bytes {
            return Err(self.line_too_long());
        }

        Ok(lines)
    }

    pub fn end(&mut self) -> Result<Vec<String>, AppError> {
        if self.pending.is_empty() {
            return Ok(Vec::new());
        }
        if self.pending.len() > self.max_line_bytes {
            return Err(self.line_too_long());
        }
        let line = self.decode(&self.pending)?;
        self.pending.clear();
        self.scanned = 0;
        Ok(vec![line])
    }

    fn decode(&self, bytes: &[u8]) -> Result<String, AppError> {
        let mut end = bytes.len();
        if end > 0 && bytes[end - 1] == b'\r' {
            end -= 1;
        }
        std::str::from_utf8(&bytes[..end])
            .map(ToOwned::to_owned)
            .map_err(|_| AppError::protocol("The server sent invalid UTF-8."))
    }

    fn line_too_long(&self) -> AppError {
        AppError::protocol(format!(
            "A frame exceeded the {}-byte limit.",
            self.max_line_bytes
        ))
    }
}

impl Default for LineDecoder {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::errors::ErrorCode;

    #[test]
    fn decodes_frames_split_across_reads_in_order() {
        let mut decoder = LineDecoder::new();
        assert!(decoder
            .push(br#"{"type":"del"#)
            .expect("partial")
            .is_empty());
        assert_eq!(
            decoder.push(b"ta\",\"content\":\"hi\"}\n").expect("rest"),
            vec![r#"{"type":"delta","content":"hi"}"#]
        );

        let mut decoder = LineDecoder::new();
        assert_eq!(
            decoder
                .push(b"{\"type\":\"start\"}\n{\"type\":\"done\"}\n")
                .expect("lines"),
            vec![r#"{"type":"start"}"#, r#"{"type":"done"}"#]
        );
    }

    #[test]
    fn decodes_multibyte_characters_split_across_reads() {
        let mut decoder = LineDecoder::new();
        let bytes = "héllo\n".as_bytes();
        assert!(decoder.push(&bytes[..2]).expect("partial").is_empty());
        assert_eq!(decoder.push(&bytes[2..]).expect("rest"), vec!["héllo"]);
    }

    #[test]
    fn strips_a_trailing_carriage_return() {
        let mut decoder = LineDecoder::new();
        assert_eq!(
            decoder.push(b"{\"a\":1}\r\n").expect("line"),
            vec!["{\"a\":1}"]
        );
    }

    #[test]
    fn rejects_a_line_over_the_cap() {
        let mut decoder = LineDecoder::new();
        let error = decoder
            .push(&vec![b'a'; DEFAULT_MAX_LINE_BYTES + 1])
            .expect_err("too long");
        assert_eq!(error.code, ErrorCode::Protocol);
    }

    #[test]
    fn flushes_a_trailing_line_at_eof() {
        let mut decoder = LineDecoder::new();
        decoder.push(b"{\"a\":").expect("partial");
        assert_eq!(decoder.end().expect("eof"), vec!["{\"a\":"]);
    }

    #[test]
    fn rejects_invalid_utf8() {
        let mut decoder = LineDecoder::new();
        let error = decoder
            .push(&[0xff, 0xfe, 0x0a])
            .expect_err("invalid utf-8");
        assert!(error.message.to_lowercase().contains("invalid utf-8"));
    }
}
