use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use serde::Deserialize;

use crate::errors::AppError;
use crate::protocol::{
    validate_attachments, Attachment, MAX_ATTACHMENTS, MAX_ATTACHMENT_BYTES,
    MAX_ATTACHMENT_TOTAL_BYTES, MAX_FILE_MIME_CHARS, MAX_FILE_NAME_CHARS,
};

/// One attachment as sent by the renderer: metadata plus standard base64 bytes.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AttachmentPayload {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub mime: String,
    pub size: u64,
    pub data: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedAttachment {
    pub meta: Attachment,
    pub kind: String,
    pub bytes: Vec<u8>,
}

pub fn is_safe_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && name.chars().count() <= MAX_FILE_NAME_CHARS
        && !name.contains('/')
        && !name.contains('\\')
        && !name
            .chars()
            .any(|character| character == '\0' || character.is_control())
}

/// Validates and decodes the renderer's attachment list before any bytes are
/// written or a prompt is sent.
pub fn decode(payloads: Vec<AttachmentPayload>) -> Result<Vec<DecodedAttachment>, AppError> {
    if payloads.len() > MAX_ATTACHMENTS {
        return Err(AppError::configuration(format!(
            "Too many attachments: at most {MAX_ATTACHMENTS} files per prompt."
        )));
    }

    let mut seen = std::collections::HashSet::new();
    let mut total = 0u64;
    let mut decoded = Vec::with_capacity(payloads.len());
    for payload in payloads {
        if payload.id.is_empty()
            || payload.id.len() > 64
            || !payload
                .id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
            || !seen.insert(payload.id.clone())
        {
            return Err(AppError::configuration(
                "Invalid attachment: the id is invalid or duplicated.",
            ));
        }
        if payload.kind != "image" && payload.kind != "file" {
            return Err(AppError::configuration(
                "Invalid attachment: the kind must be image or file.",
            ));
        }
        if !is_safe_name(&payload.name) {
            return Err(AppError::configuration(
                "Invalid attachment: the file name is not safe.",
            ));
        }
        if payload.mime.is_empty() || payload.mime.chars().count() > MAX_FILE_MIME_CHARS {
            return Err(AppError::configuration(
                "Invalid attachment: the MIME type is invalid.",
            ));
        }
        if payload.size == 0 || payload.size > MAX_ATTACHMENT_BYTES {
            return Err(AppError::configuration(format!(
                "Invalid attachment: each file must be 1 byte to {} MiB.",
                MAX_ATTACHMENT_BYTES / (1024 * 1024)
            )));
        }
        total = total.checked_add(payload.size).ok_or_else(|| {
            AppError::configuration("Invalid attachment: the total size overflowed.")
        })?;
        if total > MAX_ATTACHMENT_TOTAL_BYTES {
            return Err(AppError::configuration(format!(
                "The attachments exceed the {} MiB total limit.",
                MAX_ATTACHMENT_TOTAL_BYTES / (1024 * 1024)
            )));
        }
        // Reject an oversized base64 string before allocating the decoded bytes.
        let encoded_limit = payload.size.saturating_add(2) / 3 * 4 + 4;
        if payload.data.len() as u64 > encoded_limit {
            return Err(AppError::configuration(
                "Invalid attachment: the encoded data is larger than declared.",
            ));
        }
        let bytes = STANDARD.decode(&payload.data).map_err(|_| {
            AppError::configuration("Invalid attachment: the data is not valid base64.")
        })?;
        if bytes.len() as u64 != payload.size {
            return Err(AppError::configuration(
                "Invalid attachment: the declared size does not match the data.",
            ));
        }
        decoded.push(DecodedAttachment {
            meta: Attachment {
                id: payload.id,
                name: payload.name,
                mime: payload.mime,
                size: payload.size,
            },
            kind: payload.kind,
            bytes,
        });
    }

    let metadata: Vec<Attachment> = decoded.iter().map(|entry| entry.meta.clone()).collect();
    validate_attachments(&metadata)?;
    Ok(decoded)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn payload(id: &str, size: usize, data: &[u8]) -> AttachmentPayload {
        AttachmentPayload {
            id: id.to_owned(),
            kind: "file".to_owned(),
            name: "notes.txt".to_owned(),
            mime: "text/plain".to_owned(),
            size: size as u64,
            data: STANDARD.encode(data),
        }
    }

    #[test]
    fn decodes_a_valid_attachment() {
        let decoded = decode(vec![payload("a1", 5, b"hello")]).expect("decoded");
        assert_eq!(decoded.len(), 1);
        assert_eq!(decoded[0].bytes, b"hello");
        assert_eq!(decoded[0].meta.size, 5);
    }

    #[test]
    fn rejects_duplicate_invalid_and_unsafe_entries() {
        for entry in [
            AttachmentPayload {
                id: "../x".to_owned(),
                ..payload("a1", 1, b"x")
            },
            AttachmentPayload {
                name: "../x".to_owned(),
                ..payload("a1", 1, b"x")
            },
            AttachmentPayload {
                mime: String::new(),
                ..payload("a1", 1, b"x")
            },
            AttachmentPayload {
                kind: "video".to_owned(),
                ..payload("a1", 1, b"x")
            },
            AttachmentPayload {
                size: 2,
                ..payload("a1", 1, b"x")
            },
            AttachmentPayload {
                data: "not base64!".to_owned(),
                ..payload("a1", 1, b"x")
            },
        ] {
            assert!(decode(vec![entry]).is_err());
        }

        assert!(decode(vec![payload("a1", 1, b"x"), payload("a1", 1, b"y")]).is_err());
    }

    #[test]
    fn rejects_the_eleventh_attachment() {
        let entries = (0..=MAX_ATTACHMENTS)
            .map(|index| payload(&format!("a{index}"), 1, b"x"))
            .collect();
        assert!(decode(entries).is_err());
    }

    #[test]
    fn rejects_an_oversized_attachment() {
        let mut entry = payload("a1", 1, b"x");
        entry.size = MAX_ATTACHMENT_BYTES + 1;
        assert!(decode(vec![entry]).is_err());
    }
}
