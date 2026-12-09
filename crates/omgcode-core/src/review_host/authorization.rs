//! The header that carries a review host's token, and the check a token
//! passes before it is stored.
//!
//! The header value is marked sensitive, so `Debug` and HTTP/2 header
//! compression treat it as such. The buffers that build it zero themselves,
//! and the copy inside the HTTP stack is outside this module's control (the
//! same limit as the registry credential header, ADR-0056).

use reqwest::header::{AUTHORIZATION, HeaderName, HeaderValue};

use super::TokenScheme;
use crate::control::{PackageAuth, Secret};
use crate::packages::authorization::header_value;

/// The longest token, in bytes. Servers refuse a larger header, and no
/// documented token comes near it.
pub const MAX_TOKEN_BYTES: usize = 4096;

/// Why a token was refused before it was stored. Each reason is fixed text
/// that never contains the token.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TokenRefusal {
    /// The token is empty.
    Empty,
    /// The token is longer than [`MAX_TOKEN_BYTES`].
    TooLong,
    /// The token has a space, a control character, or a non-ASCII byte.
    InvalidCharacter,
}

impl TokenRefusal {
    /// The fixed reason.
    pub const fn reason(self) -> &'static str {
        match self {
            Self::Empty => "a review host token must not be empty",
            Self::TooLong => "a review host token is too long",
            Self::InvalidCharacter => {
                "a review host token must be visible ASCII without spaces or line breaks"
            }
        }
    }
}

impl std::fmt::Display for TokenRefusal {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.reason())
    }
}

impl std::error::Error for TokenRefusal {}

/// Check a token before anything is stored: 1 to [`MAX_TOKEN_BYTES`] bytes of
/// visible ASCII, with no space. Every documented host token is such text, so
/// a trailing newline or a pasted label is refused instead of sent.
///
/// # Errors
///
/// The [`TokenRefusal`] for the first rule the token breaks.
pub fn validate_review_token(secret: &Secret) -> Result<(), TokenRefusal> {
    let bytes = secret.expose();
    if bytes.is_empty() {
        return Err(TokenRefusal::Empty);
    }
    if bytes.len() > MAX_TOKEN_BYTES {
        return Err(TokenRefusal::TooLong);
    }
    if !bytes.iter().all(|byte| (0x21..=0x7e).contains(byte)) {
        return Err(TokenRefusal::InvalidCharacter);
    }
    Ok(())
}

/// The header that sends `secret` to a host of `kind`.
///
/// Returns `None` when the bytes are not a legal header value, which
/// [`validate_review_token`] already rules out; this is the second check.
pub(super) fn token_header(
    scheme: TokenScheme,
    username: &str,
    secret: &Secret,
) -> Option<(HeaderName, HeaderValue)> {
    match scheme {
        TokenScheme::Bearer => {
            header_value(PackageAuth::Bearer, secret).map(|value| (AUTHORIZATION, value))
        }
        TokenScheme::PrivateToken => {
            let mut value = HeaderValue::from_bytes(secret.expose()).ok()?;
            value.set_sensitive(true);
            Some((HeaderName::from_static("private-token"), value))
        }
        TokenScheme::BasicEmptyUser => basic(b"", secret),
        TokenScheme::BasicWithUser => basic(username.as_bytes(), secret),
    }
}

/// `Basic` carries `user:password`, so the secret is the user name, `:`, and
/// the token. `Secret` zeroes the joined bytes when it drops.
fn basic(username: &[u8], secret: &Secret) -> Option<(HeaderName, HeaderValue)> {
    let length = username
        .len()
        .checked_add(1)?
        .checked_add(secret.expose().len())?;
    let mut joined = Vec::with_capacity(length);
    joined.extend_from_slice(username);
    joined.push(b':');
    joined.extend_from_slice(secret.expose());
    let joined = Secret::new(joined).ok()?;
    header_value(PackageAuth::Basic, &joined).map(|value| (AUTHORIZATION, value))
}

#[cfg(test)]
mod tests;
