//! The two slots that hold a GitHub sign-in's tokens (ADR-0148).
//!
//! The shape is the ChatGPT sign-in's (ADR-0093). Protected-store items are
//! never overwritten (ADR-0042), and a refresh records nothing in the control
//! journal, so a sign-in's binding names two slots: the bound identifier and
//! a companion derived from it under a GitHub-only domain. Each slot holds one
//! token record with a generation counter. A reader uses the readable record
//! with the higher generation; a writer replaces the other slot, which holds
//! the older, already rotated record. An interrupted write leaves the current
//! record in place. A record names the client ID and the account it was issued
//! for, so a slot of another sign-in is never read as this one's.

use omgcode_platform::credentials::{CredentialError, CredentialId, Secret, Zeroizing};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{GitHubSignInError, GitHubTokens, SignInSlots};
use crate::provider::chatgpt::SlotStore;

/// The token record format version.
const RECORD_VERSION: u8 = 1;
/// Domain separation for the companion slot identifier. It differs from the
/// ChatGPT sign-in's, so the two families never derive the same companion.
const COMPANION_DOMAIN: &[u8] = b"omgcode-github-token-companion-v1\0";

/// The companion slot of a bound identifier: SHA-256 over a fixed domain and
/// the identifier, shaped as a UUIDv4 so the store accepts it.
///
/// # Panics
///
/// Never: a UUID's simple form always parses as a credential identifier.
#[must_use]
pub fn companion_id(id: &CredentialId) -> CredentialId {
    let digest = Sha256::new()
        .chain_update(COMPANION_DOMAIN)
        .chain_update(id.as_str().as_bytes())
        .finalize();
    let mut bytes = [0_u8; 16];
    bytes.copy_from_slice(digest.get(..16).unwrap_or(&[0; 16]));
    let uuid = uuid::Builder::from_random_bytes(bytes).into_uuid();
    CredentialId::parse(&uuid.simple().to_string())
        .expect("a version 4 UUID is a valid credential identifier")
}

/// The persisted record, borrowed for writing.
#[derive(Serialize)]
struct RecordOut<'a> {
    version: u8,
    generation: u64,
    client_id: &'a str,
    account_id: u64,
    access_token: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    refresh_token: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    expires_at: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    refresh_expires_at: Option<u64>,
    scopes: &'a [String],
}

/// The persisted record, owned for reading. Each token moves into zeroing
/// storage as it is read, so a record refused at a later field drops it
/// zeroed.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RecordIn {
    version: u8,
    generation: u64,
    client_id: String,
    account_id: u64,
    #[serde(deserialize_with = "zeroing")]
    access_token: Zeroizing<String>,
    #[serde(default, deserialize_with = "zeroing_option")]
    refresh_token: Option<Zeroizing<String>>,
    #[serde(default)]
    expires_at: Option<u64>,
    #[serde(default)]
    refresh_expires_at: Option<u64>,
    scopes: Vec<String>,
}

fn zeroing<'de, D>(deserializer: D) -> Result<Zeroizing<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    String::deserialize(deserializer).map(Zeroizing::new)
}

fn zeroing_option<'de, D>(deserializer: D) -> Result<Option<Zeroizing<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::<String>::deserialize(deserializer).map(|token| token.map(Zeroizing::new))
}

/// The current record of one sign-in and the slot that holds it.
#[derive(Debug)]
pub struct StoredGitHubTokens {
    slot: CredentialId,
    generation: u64,
    /// The record's tokens.
    pub tokens: GitHubTokens,
}

impl StoredGitHubTokens {
    /// The record's generation; a sign-in stores generation 1.
    #[must_use]
    pub const fn generation(&self) -> u64 {
        self.generation
    }

    /// The slot that holds the record.
    #[must_use]
    pub const fn slot(&self) -> &CredentialId {
        &self.slot
    }
}

fn encode(
    generation: u64,
    client_id: &str,
    account_id: u64,
    tokens: &GitHubTokens,
) -> Result<Secret, CredentialError> {
    let mut bytes = Zeroizing::new(Vec::with_capacity(4 * 1024));
    serde_json::to_writer(
        &mut *bytes,
        &RecordOut {
            version: RECORD_VERSION,
            generation,
            client_id,
            account_id,
            access_token: &tokens.access_token,
            refresh_token: tokens.refresh_token.as_ref().map(|token| token.as_str()),
            expires_at: tokens.expires_at,
            refresh_expires_at: tokens.refresh_expires_at,
            scopes: &tokens.scopes,
        },
    )
    .map_err(|_| {
        CredentialError::Unavailable("the token record could not be encoded".to_owned())
    })?;
    Secret::new(std::mem::take(&mut *bytes))
}

/// Decode one slot. A record for another client or account is unreadable.
fn decode(secret: &Secret, slots: SignInSlots<'_>) -> Option<(u64, GitHubTokens)> {
    let record: RecordIn = serde_json::from_slice(secret.expose()).ok()?;
    let RecordIn {
        version,
        generation,
        client_id,
        account_id,
        access_token,
        refresh_token,
        expires_at,
        refresh_expires_at,
        scopes,
    } = record;
    let tokens = GitHubTokens {
        access_token,
        refresh_token,
        expires_at,
        refresh_expires_at,
        scopes,
    };
    (version == RECORD_VERSION
        && generation > 0
        && client_id == slots.client_id
        && account_id == slots.account_id
        && !tokens.access_token.is_empty()
        && tokens.expires_at.is_some() == tokens.refresh_token.is_some())
    .then_some((generation, tokens))
}

/// The first record of a sign-in, generation 1, for the bound slot.
///
/// # Errors
///
/// A record too large for the protected store.
pub fn initial_record(
    client_id: &str,
    account_id: u64,
    tokens: &GitHubTokens,
) -> Result<Secret, CredentialError> {
    encode(1, client_id, account_id, tokens)
}

/// Load the current record of the sign-in `slots` names.
///
/// # Errors
///
/// [`GitHubSignInError::SignInRequired`] when neither slot holds a record,
/// and [`GitHubSignInError::TokenStore`] when a slot that exists cannot be
/// read or decoded. A newer record that cannot be read is never skipped for
/// an older one, because the older refresh token may already be spent.
pub fn load_current(
    store: &dyn SlotStore,
    slots: SignInSlots<'_>,
) -> Result<StoredGitHubTokens, GitHubSignInError> {
    let mut current: Option<StoredGitHubTokens> = None;
    for slot in [slots.binding_id.clone(), companion_id(slots.binding_id)] {
        let secret = match store.load(&slot) {
            Ok(secret) => secret,
            Err(CredentialError::NotFound) => continue,
            Err(_) => return Err(GitHubSignInError::TokenStore),
        };
        let Some((generation, tokens)) = decode(&secret, slots) else {
            return Err(GitHubSignInError::TokenStore);
        };
        if current
            .as_ref()
            .is_none_or(|known| generation > known.generation)
        {
            current = Some(StoredGitHubTokens {
                slot,
                generation,
                tokens,
            });
        }
    }
    current.ok_or(GitHubSignInError::SignInRequired)
}

/// Store `tokens` as the next generation in the slot `current` does not
/// occupy, deleting that slot's older record first.
///
/// # Errors
///
/// The store's error. The current record is left in place.
pub fn store_next(
    store: &dyn SlotStore,
    slots: SignInSlots<'_>,
    current: &StoredGitHubTokens,
    tokens: &GitHubTokens,
) -> Result<(), CredentialError> {
    let other = if current.slot == *slots.binding_id {
        companion_id(slots.binding_id)
    } else {
        slots.binding_id.clone()
    };
    let secret = encode(
        current.generation.saturating_add(1),
        slots.client_id,
        slots.account_id,
        tokens,
    )?;
    match store.delete(&other) {
        Ok(()) | Err(CredentialError::NotFound) => {}
        Err(error) => return Err(error),
    }
    store.store(&other, &secret)
}
