//! Identifiers: a peer's [`NodeId`] and [`NodeAddr`], a document [`NamespaceId`], and the secret
//! key a node's identity comes from.

use std::fmt;
use std::str::FromStr;

use crate::error::{Error, Result};

/// A peer / endpoint identifier (an ed25519 public key, hex-encoded).
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct NodeId(pub(crate) String);

/// A content-addressed blob hash (BLAKE3, hex-encoded).
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Hash(pub(crate) String);

/// A document author identifier (hex-encoded).
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct AuthorId(pub(crate) String);

macro_rules! hex_string_id {
    ($name:ident) => {
        impl $name {
            /// Wrap a hex string without validation (the library validates on use).
            pub fn from_hex(s: impl Into<String>) -> Self {
                Self(s.into())
            }
            /// The hex representation.
            pub fn as_str(&self) -> &str {
                &self.0
            }
            /// Consume into the owned hex string.
            pub fn into_string(self) -> String {
                self.0
            }
        }
        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, concat!(stringify!($name), "({})"), &self.0)
            }
        }
        impl FromStr for $name {
            type Err = Error;
            fn from_str(s: &str) -> Result<Self> {
                Ok(Self(s.to_string()))
            }
        }
        impl From<String> for $name {
            fn from(s: String) -> Self {
                Self(s)
            }
        }
        impl From<$name> for String {
            fn from(v: $name) -> String {
                v.0
            }
        }
    };
}

hex_string_id!(NodeId);
hex_string_id!(Hash);
hex_string_id!(AuthorId);

/// The public identifier of a document namespace (32 bytes).
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct NamespaceId(pub(crate) [u8; 32]);

impl NamespaceId {
    /// The raw 32 bytes.
    pub fn to_bytes(&self) -> [u8; 32] {
        self.0
    }
    /// Construct from raw bytes.
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }
    /// The hex representation (64 chars).
    pub fn to_hex(&self) -> String {
        hex::encode(self.0)
    }
    /// Parse from a 64-char hex string.
    pub fn from_hex(s: &str) -> Result<Self> {
        let bytes = hex::decode(s).map_err(|e| Error::InvalidArgument(e.to_string()))?;
        bytes
            .try_into()
            .map(Self)
            .map_err(|_| Error::InvalidArgument("namespace id must be 32 bytes".into()))
    }
}

impl fmt::Debug for NamespaceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "NamespaceId({})", self.to_hex())
    }
}

/// Writable capability material for a namespace (a 32-byte secret). A deterministic value used
/// with [`Docs::open_or_import_write_namespace`](crate::docs::Docs::open_or_import_write_namespace)
/// yields a stable namespace across peers and restarts; the public [`NamespaceId`] derives from
/// it with [`id`](NamespaceSecret::id). Its bytes are overwritten when it is dropped, and `Debug` never prints them.
#[derive(Clone, PartialEq, Eq)]
pub struct NamespaceSecret(pub(crate) [u8; 32]);

impl NamespaceSecret {
    /// Construct from raw 32 bytes.
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }
    /// The raw 32 bytes.
    pub fn to_bytes(&self) -> [u8; 32] {
        self.0
    }
    /// The public [`NamespaceId`] derived from this secret. Pure: it opens no document.
    ///
    /// # Panics
    ///
    /// If the Aster library cannot be used: it was not found, or its ABI or struct layouts
    /// differ from the ones this crate was built for. The message says which.
    pub fn id(&self) -> NamespaceId {
        NamespaceId(crate::abi::core::infallible(
            crate::abi::generated::namespace_secret_id(&self.0),
            "aster_namespace_secret_id",
        ))
    }
}

impl fmt::Debug for NamespaceSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("NamespaceSecret(<redacted>)")
    }
}

impl Drop for NamespaceSecret {
    fn drop(&mut self) {
        for byte in self.0.iter_mut() {
            // SAFETY: a valid, aligned, exclusive reference to a byte of `self`. Volatile so the
            // overwrite is not optimised away as a dead store.
            unsafe { std::ptr::write_volatile(byte, 0) };
        }
    }
}

/// A peer's address: its [`NodeId`] plus the relay / direct addresses we know.
#[derive(Clone, Debug)]
pub struct NodeAddr {
    /// The peer's endpoint id.
    pub node_id: NodeId,
    /// The peer's home relay URL, if known.
    pub relay_url: Option<String>,
    /// Known direct socket addresses.
    pub direct_addresses: Vec<String>,
}

/// A 32-byte Ed25519 public key (a root, issuer or node identity).
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct PublicKey(pub(crate) [u8; 32]);

impl PublicKey {
    /// Construct from raw 32 bytes.
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }
    /// The raw 32 bytes.
    pub fn to_bytes(&self) -> [u8; 32] {
        self.0
    }
    /// The hex representation (64 chars).
    pub fn to_hex(&self) -> String {
        hex::encode(self.0)
    }
    /// Parse from a 64-char hex string.
    pub fn from_hex(s: &str) -> Result<Self> {
        let bytes = hex::decode(s).map_err(|e| Error::InvalidArgument(e.to_string()))?;
        bytes
            .try_into()
            .map(Self)
            .map_err(|_| Error::InvalidArgument("public key must be 32 bytes".into()))
    }
}

impl fmt::Display for PublicKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

impl fmt::Debug for PublicKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PublicKey({})", self.to_hex())
    }
}

/// A node's secret key: the 32-byte Ed25519 seed its [`NodeId`] derives from. Its bytes are
/// overwritten when it is dropped, and `Debug` never prints them.
#[derive(Clone, PartialEq, Eq)]
pub struct SecretKey(pub(crate) [u8; 32]);

impl SecretKey {
    /// Generate a fresh random identity with the library (`aster_secret_key_generate`).
    pub fn generate() -> Result<Self> {
        let bytes = crate::abi::generated::secret_key_generate().map_err(Error::from)?;
        let bytes: [u8; 32] = bytes.try_into().map_err(|_| {
            Error::InvalidArgument("the library returned a key that is not 32 bytes".into())
        })?;
        Ok(Self(bytes))
    }
    /// Construct from raw 32 bytes.
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }
    /// The raw 32 bytes.
    pub fn to_bytes(&self) -> [u8; 32] {
        self.0
    }
    /// The Ed25519 public key for this secret: the value peers see as the [`NodeId`].
    ///
    /// # Panics
    ///
    /// If the Aster library cannot be used: it was not found, or its ABI or struct layouts
    /// differ from the ones this crate was built for. The message says which.
    pub fn public_key(&self) -> PublicKey {
        PublicKey(crate::abi::core::infallible(
            crate::abi::manual::secret_key_public_key(&self.0),
            "aster_secret_key_public_key",
        ))
    }
    /// The canonical text form: 64 lowercase hex characters, the content of a secret key file.
    pub fn to_hex(&self) -> String {
        hex::encode(self.0)
    }
    /// Parse 64 hex characters (either case; surrounding whitespace ignored).
    pub fn from_hex(s: &str) -> Result<Self> {
        let s = s.trim();
        if s.len() != 64 {
            return Err(Error::InvalidArgument(format!(
                "secret key must be 64 hex characters, got {}",
                s.len()
            )));
        }
        let bytes = hex::decode(s)
            .map_err(|e| Error::InvalidArgument(format!("secret key is not hex: {e}")))?;
        bytes
            .try_into()
            .map(Self)
            .map_err(|_| Error::InvalidArgument("secret key must be 32 bytes".into()))
    }
}

impl fmt::Debug for SecretKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretKey(<redacted>)")
    }
}

impl Drop for SecretKey {
    fn drop(&mut self) {
        for byte in self.0.iter_mut() {
            // SAFETY: a valid, aligned, exclusive reference to a byte of `self`. Volatile so the
            // overwrite is not optimised away as a dead store.
            unsafe { std::ptr::write_volatile(byte, 0) };
        }
    }
}
