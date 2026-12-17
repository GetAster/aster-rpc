//! `aster::select`: the selector a `[connect]` section, a target or a call names, and the
//! trust rule for published node fields.
//!
//! A [`Selector`] is a comma-separated list of terms such as `role=orders, !tag=canary`. The
//! parser is the library's. [`FromStr`] puts the text through `aster_config_set_connect`
//! and reads the normalised form back (`aster_config_connect`), so a typo fails where the
//! selector is built, and the text this type holds is the normalised form.
//!
//! # Not in this build
//!
//! There are no term-level builders and no matching engine in this crate: the library applies
//! selection. What a caller needs is to name a selector and to read what selection did with it
//! ([`SelectionReport`](crate::connect::SelectionReport)).
//!
//! The library reports a parse failure as text, so `ParseError` has no `position`.

use std::fmt;
use std::str::FromStr;

use serde_json::{json, Value};

use crate::abi::core::ready;
use crate::abi::generated::{config_connect, config_init, config_set_connect};

/// When published node fields (`node.*` in a selector) count.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TrustPublished {
    /// Only for a node admitted through enrollment (the default).
    #[default]
    Admitted,
    /// Never: a selector that names a published field is refused.
    Never,
    /// Always, without admission (development only).
    Unverified,
}

impl TrustPublished {
    /// The configuration spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Admitted => "admitted",
            Self::Never => "never",
            Self::Unverified => "unverified",
        }
    }

    pub(crate) fn parse(value: &str) -> Option<Self> {
        match value {
            "admitted" => Some(Self::Admitted),
            "never" => Some(Self::Never),
            "unverified" => Some(Self::Unverified),
            _ => None,
        }
    }
}

/// Why a selector did not parse: the library's message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseError {
    pub message: String,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ParseError {}

/// Which nodes a client may call: terms ANDed together. The empty selector matches every
/// candidate. Cheap to clone.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Selector {
    /// The normalised text.
    text: String,
}

impl Selector {
    /// The empty selector (matches every candidate).
    pub fn new() -> Self {
        Self::default()
    }

    /// A selector the library already normalised (read back from its report or its config).
    pub(crate) fn from_normalised(text: impl Into<String>) -> Self {
        Self { text: text.into() }
    }

    /// Whether this selector has no terms.
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// This selector with `other`'s terms added (both must hold).
    pub fn and(mut self, other: Self) -> Self {
        if self.text.is_empty() {
            self.text = other.text;
        } else if !other.text.is_empty() {
            self.text.push_str(", ");
            self.text.push_str(&other.text);
        }
        self
    }
}

impl fmt::Display for Selector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

impl FromStr for Selector {
    type Err = ParseError;

    fn from_str(input: &str) -> Result<Self, ParseError> {
        if input.trim().is_empty() {
            return Ok(Self::new());
        }
        let failed = |message: String| ParseError { message };
        ready().map_err(|e| failed(e.message))?;
        let mut scratch = config_init().map_err(|e| failed(e.message))?;
        let body = serde_json::to_vec(&json!({ "selector": input })).expect("a JSON object");
        config_set_connect(&mut scratch, &body).map_err(|e| failed(e.message))?;
        let back = config_connect(&scratch).map_err(|e| failed(e.message))?;
        let back: Value = serde_json::from_slice(&back)
            .map_err(|e| failed(format!("the library's connect JSON: {e}")))?;
        Ok(Self::from_normalised(
            back.get("selector")
                .and_then(Value::as_str)
                .unwrap_or_default(),
        ))
    }
}

#[cfg(all(test, aster_sdk_linked))]
mod tests {
    use super::*;

    #[test]
    fn a_selector_is_normalised_by_the_library_and_joined_by_and() {
        let a: Selector = "role = orders".parse().expect("parses");
        let b: Selector = "!claim.team".parse().expect("parses");
        assert_eq!(a.to_string(), "role=orders");
        assert_eq!(
            a.clone().and(b.clone()).to_string(),
            "role=orders, !claim.team"
        );
        assert_eq!(Selector::new().and(b.clone()), b);
        assert!("".parse::<Selector>().expect("empty").is_empty());
    }

    #[test]
    fn a_typo_fails_where_the_selector_is_built() {
        let err = "role=(orders"
            .parse::<Selector>()
            .expect_err("unclosed set");
        assert!(!err.message.is_empty());
    }
}
