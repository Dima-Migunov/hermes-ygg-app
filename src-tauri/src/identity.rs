use std::path::Path;

use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};

use crate::errors::AppError;
use crate::hexutil;
use crate::storage::atomic_file;
use crate::ticket;

pub const KEY_HEX_CHARS: usize = 128;

pub const HELLO_PREFIX: &str = "hermes-ygg-hello/1";

#[derive(Clone)]
pub struct Identity {
    key_hex: String,
    signing: SigningKey,
    public_key: String,
    address: String,
}

impl Identity {
    /// Parses the 128-character key: a 32-byte seed followed by its Ed25519
    /// public key. A mismatched tail means a corrupt or foreign key file.
    pub fn from_key_hex(key_hex: &str) -> Result<Self, AppError> {
        let key_hex = key_hex.trim();
        if key_hex.len() != KEY_HEX_CHARS || !key_hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(AppError::identity(
                "The stored Yggdrasil key is not a 128-character hexadecimal key. Restore the key from backup, or remove ygg.key to create a new identity.",
            ));
        }
        let bytes = hexutil::decode(key_hex).ok_or_else(|| {
            AppError::identity("The stored Yggdrasil key is not valid hexadecimal.")
        })?;
        let mut seed = [0u8; 32];
        seed.copy_from_slice(&bytes[..32]);
        let signing = SigningKey::from_bytes(&seed);
        let derived = signing.verifying_key().to_bytes();
        if bytes[32..] != derived {
            return Err(AppError::identity(
                "The stored Yggdrasil key does not match its public key. Restore the key from backup, or remove ygg.key to create a new identity.",
            ));
        }
        let public_key = hexutil::encode(&derived);
        let address = ticket::addr_for_key(&public_key)
            .map_err(|error| AppError::identity(error.message))?
            .to_string();
        Ok(Self {
            key_hex: key_hex.to_ascii_lowercase(),
            signing,
            public_key,
            address,
        })
    }

    pub fn load(path: &Path) -> Result<Self, AppError> {
        let bytes = atomic_file::read_private(path).map_err(|error| {
            AppError::identity(format!(
                "The stored Yggdrasil key could not be read ({}). Fix its permissions, or remove ygg.key to create a new identity.",
                error.kind()
            ))
        })?;
        let text = String::from_utf8(bytes).map_err(|_| {
            AppError::identity(
                "The stored Yggdrasil key is not UTF-8. Restore the key from backup, or remove ygg.key to create a new identity.",
            )
        })?;
        Self::from_key_hex(&text)
    }

    /// Loads the key, or asks `generate` for one on first launch. A corrupt
    /// existing file is never replaced: the error is returned unchanged.
    pub fn load_or_generate(
        path: &Path,
        generate: impl FnOnce() -> Result<String, AppError>,
    ) -> Result<Self, AppError> {
        if path.exists() {
            return Self::load(path);
        }
        let key = generate()?;
        let identity = Self::from_key_hex(&key)?;
        atomic_file::write_private(path, format!("{}\n", identity.key_hex).as_bytes()).map_err(
            |error| {
                AppError::identity(format!(
                    "The Yggdrasil key could not be saved ({}).",
                    error.kind()
                ))
            },
        )?;
        Ok(identity)
    }

    pub fn from_generated_key(key_hex: &str) -> Result<Self, AppError> {
        Self::from_key_hex(key_hex)
    }

    pub fn key_hex(&self) -> &str {
        &self.key_hex
    }

    pub fn public_key(&self) -> &str {
        &self.public_key
    }

    pub fn address(&self) -> &str {
        &self.address
    }

    pub fn sign_hello(&self, nonce: &str) -> String {
        let message = hello_message(nonce, &self.public_key);
        hexutil::encode(&self.signing.sign(message.as_bytes()).to_bytes())
    }

    pub fn verifying_key(&self) -> VerifyingKey {
        self.signing.verifying_key()
    }
}

pub fn hello_message(nonce: &str, public_key: &str) -> String {
    format!("{HELLO_PREFIX} {nonce} {public_key}")
}

pub fn verify_signature(public_key: &str, nonce: &str, signature: &str) -> bool {
    let Some(key_bytes) = hexutil::decode(public_key) else {
        return false;
    };
    let Ok(key_bytes): Result<[u8; 32], _> = key_bytes.try_into() else {
        return false;
    };
    let Ok(verifying) = VerifyingKey::from_bytes(&key_bytes) else {
        return false;
    };
    let Some(signature_bytes) = hexutil::decode(signature) else {
        return false;
    };
    let Ok(signature): Result<[u8; 64], _> = signature_bytes.try_into() else {
        return false;
    };
    let message = hello_message(nonce, public_key);
    verifying
        .verify_strict(message.as_bytes(), &Signature::from_bytes(&signature))
        .is_ok()
}

/// Generates a key in the same 64-byte hex form `yggstack` writes.
pub fn generate_key_hex() -> String {
    let mut seed = [0u8; 32];
    rand::fill(&mut seed);
    let signing = SigningKey::from_bytes(&seed);
    format!(
        "{}{}",
        hexutil::encode(&seed),
        hexutil::encode(&signing.verifying_key().to_bytes())
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const ZERO_KEY: &str = "00000000000000000000000000000000000000000000000000000000000000003b6a27bcceb6a42d62a3a8d02a6f0d73653215771de243a63ac048a18b59da29";

    #[test]
    fn derives_the_public_key_and_address_from_a_key() {
        let identity = Identity::from_key_hex(ZERO_KEY).expect("valid key");
        assert_eq!(
            identity.public_key(),
            "3b6a27bcceb6a42d62a3a8d02a6f0d73653215771de243a63ac048a18b59da29"
        );
        assert_eq!(identity.address(), "202:24ae:c219:8a4a:de94:eae2:b97e:ac87");
    }

    #[test]
    fn signs_the_known_hello_vector() {
        let identity = Identity::from_key_hex(ZERO_KEY).expect("valid key");
        let nonce = "ab".repeat(32);
        assert_eq!(
            identity.sign_hello(&nonce),
            "f7a761b3c79e1eb8edd29ccd9c307e6215933792a78dc5d298666a8739eff2d63aae80906fb44d0813ca0b83df466eb0d8182d6943c494dcb7e74c174e129606"
        );
        assert!(verify_signature(
            identity.public_key(),
            &nonce,
            &identity.sign_hello(&nonce)
        ));
    }

    #[test]
    fn rejects_a_corrupt_key_without_overwriting_it() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("ygg.key");
        let corrupt = "0000000000000000000000000000000000000000000000000000000000000000ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff";
        fs::write(&path, format!("{corrupt}\n")).expect("write corrupt key");

        let error = Identity::load_or_generate(&path, || panic!("must not generate"))
            .err()
            .expect("corrupt key");
        assert_eq!(error.code, crate::errors::ErrorCode::Identity);
        assert_eq!(
            fs::read_to_string(&path).expect("key unchanged"),
            format!("{corrupt}\n")
        );
    }

    #[test]
    fn generates_and_reloads_a_stable_identity() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("ygg.key");
        let first = Identity::load_or_generate(&path, || Ok(generate_key_hex())).expect("generate");
        let second = Identity::load(&path).expect("reload");
        assert_eq!(first.public_key(), second.public_key());
        assert_eq!(first.address(), second.address());
        assert_eq!(path.metadata().expect("metadata").len(), 129);
    }

    #[test]
    fn rejects_wrong_length_and_non_hex_keys() {
        for key in ["00", "zz", &"a".repeat(127), &"a".repeat(129)] {
            assert_eq!(
                Identity::from_key_hex(key).err().expect("bad key").code,
                crate::errors::ErrorCode::Identity
            );
        }
    }
}
