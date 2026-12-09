//! Review hosts and their token bindings in the control journal. See ADR-0143
//! and `docs/reviews.md`.
//!
//! A review host record holds an immutable identifier, a name, a kind, and the
//! endpoint fields the kind needs (the endpoint rule is
//! [`ReviewHostEndpoint`]). Its token lives only in the platform credential
//! store, bound to the record by an opaque identifier. The journal never holds
//! a token, and a token is never overwritten: setting a new one stores a new
//! item, records the binding, and only then deletes the old item, with the
//! recovery rules of provider credentials (ADR-0042).
//!
//! Three events exist. `review_host_added` records the host and its binding in
//! one event, after the token was stored. `review_host_token_bound` replaces
//! the binding. `review_host_removed` ends the host and its binding and names
//! the reviews it closes ([`ReviewHostUnbinding::closed_reviews`], always
//! empty until review folders exist). The token's native item is deleted only
//! after the removal is recorded ([`ReviewHostUnbinding::finish`]), so no
//! record ever names an item OMGCode deleted, and an item that cannot be
//! deleted is inert: no record names it, so nothing sends it.
//!
//! Only [`ControlStore::load_review_host`] reads a token, and it hands it back
//! only inside a [`LoadedReviewHost`], whose single use is to build the client
//! that sends it to the host's REST origin. A review binds the host's
//! identifier and REST origin, never its name.
//!
//! A review host record is also a source control account (ADR-0149). An
//! account holds a pasted token, a GitHub sign-in, or a Git Credential
//! Manager login ([`CredentialManagerLogin`]). A GCM login names the account
//! GCM returned and binds no item: GCM keeps the token, and a load takes a
//! token read from GCM beforehand ([`CredentialManagerToken`]), because GCM is
//! an external process that never runs under this journal's lock. Several
//! accounts may share a kind and endpoint; their names, and a GCM login's
//! username on one endpoint, stay unique.
//!
//! A `github` host can hold a GitHub sign-in instead of a pasted token
//! (ADR-0148). Its binding then carries a [`GitHubSignIn`]: the OAuth app's
//! client ID and the account, never a token. The bound item and a companion
//! hold the token record in two slots that a refresh rotates without a journal
//! event (`provider::github_device::record`). A load reads the current slot
//! under the sign-in's session lock and never refreshes: a refresh is a
//! network request, which never runs under this journal's lock. Replacing or
//! removing a signed-in binding ends its slots once the change is recorded.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use super::credential::{
    CredentialBackend, CredentialBinding, CredentialError, CredentialId, CredentialStore,
    OrphanedCredential, ProviderCredentialError, Secret, Zeroizing, binding_write_uncertain,
    delete_github_slots, delete_unbound_credential, store_failure,
};
use super::{Action, ControlError, ControlSnapshot, ControlStore, valid_uuid};
use crate::provider::github_device::{
    self, GitHubSignInError, SignInSlots, valid_client_id, valid_login, valid_scope,
};
use crate::review_host::{
    EndpointRefusal, ReviewHostClient, ReviewHostEndpoint, ReviewHostError, ReviewHostKind,
    TokenRefusal, TokenScheme, valid_review_host_name, validate_review_token,
};

/// The most review hosts one data root records.
pub const MAX_REVIEW_HOSTS: usize = 16;

/// A `review_host_removed` event with no closed reviews is about 400 bytes.
/// Each recorded host keeps one such event free, so a full journal can always
/// withdraw it (`review_host_reserve_tests` checks the bound).
pub(super) const REVIEW_HOST_REMOVAL_RESERVE_BYTES: usize = 512;

/// The journal shape of one review host.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewHostRecord {
    pub(super) id: Uuid,
    pub(super) name: String,
    pub(super) kind: ReviewHostKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) base_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) organization: Option<String>,
}

impl ReviewHostRecord {
    /// The validated endpoint this record names.
    fn endpoint(&self) -> Result<ReviewHostEndpoint, ControlError> {
        ReviewHostEndpoint::from_record(
            self.kind,
            self.base_url.as_deref(),
            self.organization.as_deref(),
        )
        .map_err(|_| ControlError::Invalid("invalid review host endpoint"))
    }
}

/// The journal shape of a GitHub sign-in that a `github` host's binding holds
/// (ADR-0148). It names who issued and who approved the token, never the
/// token itself. Configuration, never authority.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct GitHubSignIn {
    /// The OAuth app's client ID, which a refresh sends. Not a secret.
    client_id: String,
    /// GitHub's numeric identifier of the account that approved the sign-in.
    account_id: u64,
    /// That account's login at the time of the sign-in, for display.
    login: String,
    /// The scopes GitHub reported as granted.
    scopes: Vec<String>,
}

/// The most scopes a recorded sign-in names.
const MAX_SIGN_IN_SCOPES: usize = 32;

impl GitHubSignIn {
    /// A sign-in record, checked as replay checks it.
    ///
    /// # Errors
    ///
    /// [`ControlError::ReviewHostRefused`] for a client ID, login, or scope
    /// list that is not the documented shape, or an account identifier of 0.
    pub fn new(
        client_id: &str,
        account_id: u64,
        login: &str,
        scopes: &[String],
    ) -> Result<Self, ControlError> {
        let sign_in = Self {
            client_id: client_id.to_owned(),
            account_id,
            login: login.to_owned(),
            scopes: scopes.to_vec(),
        };
        if sign_in.valid() {
            Ok(sign_in)
        } else {
            Err(refused(
                "the GitHub sign-in's client ID, account, or scopes are not valid",
            ))
        }
    }

    fn valid(&self) -> bool {
        valid_client_id(&self.client_id)
            && self.account_id > 0
            && valid_login(&self.login)
            && self.scopes.len() <= MAX_SIGN_IN_SCOPES
            && self.scopes.iter().all(|scope| valid_scope(scope))
    }

    /// The OAuth app's client ID.
    pub fn client_id(&self) -> &str {
        &self.client_id
    }

    /// The account's numeric identifier.
    pub const fn account_id(&self) -> u64 {
        self.account_id
    }

    /// The account's login at the time of the sign-in.
    pub fn login(&self) -> &str {
        &self.login
    }

    /// The granted scopes.
    pub fn scopes(&self) -> &[String] {
        &self.scopes
    }

    /// The slots a binding with this sign-in names.
    pub(crate) const fn slots<'a>(&'a self, binding: &'a CredentialBinding) -> SignInSlots<'a> {
        SignInSlots {
            binding_id: binding.id(),
            client_id: self.client_id.as_str(),
            account_id: self.account_id,
        }
    }
}

/// The journal shape of a Git Credential Manager login (ADR-0149): the
/// account GCM returned when the operator logged in. GCM keeps the token and
/// OMGCode stores no copy. Configuration, never authority.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CredentialManagerLogin {
    username: String,
}

impl CredentialManagerLogin {
    /// A login record, checked as replay checks it.
    ///
    /// # Errors
    ///
    /// [`ControlError::ReviewHostRefused`] for a username
    /// [`valid_git_username`] refuses.
    pub fn new(username: &str) -> Result<Self, ControlError> {
        if valid_git_username(username) {
            Ok(Self {
                username: username.to_owned(),
            })
        } else {
            Err(refused(USERNAME_REFUSED))
        }
    }

    /// The account's username, as GCM returned it.
    pub fn username(&self) -> &str {
        &self.username
    }
}

/// The most characters a recorded Git username holds.
const MAX_GIT_USERNAME: usize = 256;

const USERNAME_REFUSED: &str =
    "a username is 1 to 256 characters with no colon, control character, or surrounding space";

/// Whether `username` is one Git's HTTPS sign-in and GCM's protocol can
/// carry: 1 to 256 characters, no control character (the protocol is one
/// line per field), no colon (Basic authentication's separator), and no
/// surrounding space.
pub fn valid_git_username(username: &str) -> bool {
    !username.is_empty()
        && username.chars().count() <= MAX_GIT_USERNAME
        && username.trim() == username
        && !username
            .chars()
            .any(|character| character.is_control() || character == ':')
}

/// A token read from Git Credential Manager for one account, before the
/// settings store is opened (ADR-0149). Only the GCM client makes one. A load
/// takes it only for the account and username it was read for. It zeroes
/// itself on drop and `Debug` redacts it.
pub struct CredentialManagerToken {
    host_id: Uuid,
    username: String,
    secret: Secret,
}

impl CredentialManagerToken {
    /// A token GCM returned for the account `host_id`, logged in as
    /// `username`.
    pub(crate) const fn new(host_id: Uuid, username: String, secret: Secret) -> Self {
        Self {
            host_id,
            username,
            secret,
        }
    }

    /// The account the token was read for.
    pub const fn host_id(&self) -> Uuid {
        self.host_id
    }
}

impl std::fmt::Debug for CredentialManagerToken {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("CredentialManagerToken")
            .field("host_id", &self.host_id)
            .field("username", &self.username)
            .field("secret", &"<redacted>")
            .finish()
    }
}

/// One recorded review host, which is also a source control account, with
/// the credential it holds. Configuration, never authority.
#[derive(Clone, Debug, Serialize)]
pub struct ReviewHostStatus {
    #[serde(flatten)]
    record: ReviewHostRecord,
    /// The origin a token is sent to, derived from the endpoint.
    rest_origin: String,
    /// The stored token's binding. `None` for a GCM login.
    #[serde(skip_serializing_if = "Option::is_none")]
    binding: Option<CredentialBinding>,
    /// The GitHub sign-in the binding holds, if it is not a pasted token.
    #[serde(skip_serializing_if = "Option::is_none")]
    sign_in: Option<GitHubSignIn>,
    /// The GCM login, when GCM holds the token (ADR-0149).
    #[serde(skip_serializing_if = "Option::is_none")]
    credential_manager: Option<CredentialManagerLogin>,
    /// The username a stored token signs in to Git with. `None` uses the
    /// kind's default.
    #[serde(skip_serializing_if = "Option::is_none")]
    username: Option<String>,
    #[serde(skip)]
    endpoint: ReviewHostEndpoint,
}

impl ReviewHostStatus {
    /// The host's immutable identifier. A review binds this, never the name.
    pub const fn id(&self) -> Uuid {
        self.record.id
    }

    /// The host's name, 1 to 32 characters of `[a-z0-9-]`.
    pub fn name(&self) -> &str {
        &self.record.name
    }

    /// The host's kind.
    pub const fn kind(&self) -> ReviewHostKind {
        self.record.kind
    }

    /// The validated endpoint.
    pub const fn endpoint(&self) -> &ReviewHostEndpoint {
        &self.endpoint
    }

    /// The origin a token is sent to.
    pub fn rest_origin(&self) -> &str {
        &self.rest_origin
    }

    /// The stored token's opaque identifier and backend, or `None` for a
    /// GCM login.
    pub const fn binding(&self) -> Option<&CredentialBinding> {
        self.binding.as_ref()
    }

    /// The GitHub sign-in the binding holds, or `None` for a pasted token.
    pub const fn sign_in(&self) -> Option<&GitHubSignIn> {
        self.sign_in.as_ref()
    }

    /// The GCM login, or `None` when OMGCode stores the token.
    pub const fn credential_manager(&self) -> Option<&CredentialManagerLogin> {
        self.credential_manager.as_ref()
    }

    /// The username Git's HTTPS sign-in sends with the token: the GCM login's,
    /// the one recorded with a stored token, or the kind's default.
    pub fn git_username(&self) -> &str {
        self.credential_manager
            .as_ref()
            .map(CredentialManagerLogin::username)
            .or(self.username.as_deref())
            .unwrap_or_else(|| self.record.kind.default_git_username())
    }
}

/// What the operator typed for a new host, before any check.
#[derive(Clone, Copy, Debug)]
pub struct NewReviewHost<'a> {
    /// The host's name.
    pub name: &'a str,
    /// The host's kind.
    pub kind: ReviewHostKind,
    /// The base URL of a self-hosted kind.
    pub base_url: Option<&'a str>,
    /// The organization of an Azure DevOps Services host.
    pub organization: Option<&'a str>,
}

/// The outcome of adding a host.
#[derive(Debug)]
#[must_use]
pub struct ReviewHostAdded {
    /// The new host's identifier.
    pub host_id: Uuid,
    /// The new token binding.
    pub binding: CredentialBinding,
}

/// The outcome of logging an account in through GCM again, or of replacing
/// a stored token with a GCM login.
#[derive(Debug)]
#[must_use]
pub struct AccountLoggedIn {
    /// The account that now holds the login.
    pub host_id: Uuid,
    /// The stored token the login replaced, if the account held one.
    pub replaced: Option<CredentialId>,
    /// The replaced token, when its native item could not be deleted.
    pub orphan: Option<OrphanedCredential>,
    /// The companion slot of a replaced GitHub sign-in, when it could not be
    /// deleted.
    pub slot_orphan: Option<OrphanedCredential>,
}

/// The outcome of setting a new token.
#[derive(Debug)]
#[must_use]
pub struct ReviewHostTokenSet {
    /// The host that now holds the binding.
    pub host_id: Uuid,
    /// The new binding.
    pub binding: CredentialBinding,
    /// The token this binding replaced, or `None` when the account held a
    /// GCM login.
    pub replaced: Option<CredentialId>,
    /// The replaced token, when its native item could not be deleted.
    pub orphan: Option<OrphanedCredential>,
    /// The companion slot of a replaced GitHub sign-in, when it could not be
    /// deleted (ADR-0148).
    pub slot_orphan: Option<OrphanedCredential>,
}

/// Delete the native items of a binding that is no longer recorded: one item
/// for a pasted token, and both slots of a GitHub sign-in, after its session
/// is ended under its lock so no refresh writes a slot again. Returns the
/// bound item and the companion slot that could not be deleted, in that
/// order.
fn retire_binding(
    storage_root: Option<&Path>,
    credentials: &CredentialStore,
    binding: Option<&CredentialBinding>,
    sign_in: Option<&GitHubSignIn>,
) -> (Option<OrphanedCredential>, Option<OrphanedCredential>) {
    // A GCM login binds no item: GCM keeps its token.
    let Some(binding) = binding else {
        return (None, None);
    };
    if sign_in.is_none() {
        return (delete_unbound_credential(credentials, binding), None);
    }
    // Held until both slots are deleted. Without the lock and a written
    // signed-out marker a refresh that is waiting could write a new token
    // after the deletion, so both slots are kept and reported instead: no
    // record names them, so nothing loads them, and their identifiers cover
    // every slot such a refresh could write.
    let Some(_session) =
        storage_root.and_then(|root| github_device::end_session(root, binding.id()).ok())
    else {
        let kept = |id: CredentialId| OrphanedCredential {
            id,
            error: CredentialError::Io(std::io::Error::other(
                "the sign-in could not be ended under its session lock, so its token slot was kept",
            )),
        };
        return (
            Some(kept(binding.id().clone())),
            Some(kept(github_device::record::companion_id(binding.id()))),
        );
    };
    let mut bound = None;
    let mut companion = None;
    for orphan in delete_github_slots(credentials, binding) {
        if orphan.id == *binding.id() {
            bound = Some(orphan);
        } else {
            companion = Some(orphan);
        }
    }
    (bound, companion)
}

/// A host whose removal is recorded and whose token item still exists.
///
/// This is the hook for closing reviews: the record is written, the host can
/// no longer be used, and `closed_reviews` names the reviews the same record
/// closed. The caller closes them (ends their turns, deletes their folders)
/// after releasing the journal, then calls [`Self::finish`], which deletes the
/// native item. Dropping this without calling `finish` leaves an item that no
/// record names; the operator deletes it by its identifier.
#[derive(Debug)]
#[must_use = "call finish to delete the token's native item"]
pub struct ReviewHostUnbinding {
    host_id: Uuid,
    name: String,
    binding: Option<CredentialBinding>,
    sign_in: Option<GitHubSignIn>,
    /// The data directory, for a sign-in's session lock. `None` when it could
    /// not be resolved; the slots are then deleted without the lock.
    storage_root: Option<PathBuf>,
    closed_reviews: Vec<Uuid>,
}

impl ReviewHostUnbinding {
    /// The removed host's identifier.
    pub const fn host_id(&self) -> Uuid {
        self.host_id
    }

    /// The removed host's name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The stored token's identifier, or `None` for a GCM login.
    pub fn credential_id(&self) -> Option<&CredentialId> {
        self.binding.as_ref().map(CredentialBinding::id)
    }

    /// The reviews the removal record closed. The caller stops their turns and
    /// deletes their folders before [`Self::finish`].
    pub fn closed_reviews(&self) -> &[Uuid] {
        &self.closed_reviews
    }

    /// Delete the token's native item, or both slots of a GitHub sign-in. An
    /// item that cannot be deleted is returned as an orphan, never as an error
    /// that hides the removal.
    pub fn finish(self, credentials: &CredentialStore) -> ReviewHostRemoval {
        let (orphan, slot_orphan) = retire_binding(
            self.storage_root.as_deref(),
            credentials,
            self.binding.as_ref(),
            self.sign_in.as_ref(),
        );
        ReviewHostRemoval {
            host_id: self.host_id,
            name: self.name,
            removed: self.binding.as_ref().map(|binding| binding.id().clone()),
            closed_reviews: self.closed_reviews,
            orphan,
            slot_orphan,
        }
    }
}

/// The outcome of removing a host and its token.
#[derive(Debug)]
#[must_use]
pub struct ReviewHostRemoval {
    /// The removed host's identifier.
    pub host_id: Uuid,
    /// The removed host's name.
    pub name: String,
    /// The removed token's identifier, or `None` for a GCM login.
    pub removed: Option<CredentialId>,
    /// The reviews the removal closed.
    pub closed_reviews: Vec<Uuid>,
    /// The token, when its native item could not be deleted.
    pub orphan: Option<OrphanedCredential>,
    /// The companion slot of a GitHub sign-in, when it could not be deleted.
    pub slot_orphan: Option<OrphanedCredential>,
}

/// A review host command failure. Journal and native-store categories stay
/// distinct, and no message contains token bytes.
#[derive(Debug, Error)]
pub enum ReviewHostCredentialError {
    /// The settings journal refused or failed the change.
    #[error(transparent)]
    Control(#[from] ControlError),
    /// The native store refused or failed. Nothing was recorded.
    #[error(transparent)]
    Credential(#[from] CredentialError),
    /// The new token was stored, its binding was not recorded, and the new
    /// native item could not be deleted. It is an unbound orphan.
    #[error(
        "the binding was not recorded ({error}), and the new credential {credential_id} could not be deleted: {cleanup}"
    )]
    Unrecorded {
        /// Why the binding was not recorded.
        #[source]
        error: ControlError,
        /// The orphaned credential's identifier.
        credential_id: CredentialId,
        /// Why it could not be deleted.
        cleanup: CredentialError,
    },
    /// The native store failed after it may have created an item for the new
    /// identifier, and that item could not be deleted or confirmed absent.
    #[error(
        "the credential was not stored ({error}), and an item for the new credential {credential_id} may remain and could not be deleted: {cleanup}"
    )]
    Unstored {
        /// Why the store failed.
        #[source]
        error: CredentialError,
        /// The identifier any remaining item has.
        credential_id: CredentialId,
        /// Why it could not be deleted.
        cleanup: CredentialError,
    },
    /// The new token was stored, but the binding's journal write or sync
    /// failed after it began, so the binding may or may not be recorded. The
    /// new item is kept and any replaced token was not deleted.
    #[error(
        "the binding of the new credential {credential_id} may or may not be recorded ({error}); the credential was kept. Run review-host list: if it shows this identifier, keep it or replace it with review-host set-token; otherwise delete the unbound item by hand"
    )]
    BindingUncertain {
        /// Why the binding write is uncertain.
        #[source]
        error: ControlError,
        /// The kept credential's identifier.
        credential_id: CredentialId,
        /// The token that was bound before, if any. If the new binding is
        /// recorded, it is no longer bound and was not deleted.
        replaced: Option<CredentialId>,
    },
    /// The removal's journal write or sync failed after it began, so the host
    /// may or may not be removed. The token's item was not touched. If replay
    /// removes the host, nothing names the item any more and `review-host list`
    /// no longer shows its identifier, so this error is the only place that
    /// does.
    #[error(
        "the removal of the review host that names credential {credential_id} may or may not be recorded ({error}); the credential was kept. Run review-host list: if the host is still listed, remove it again; if it is gone, delete the item {credential_id} by hand"
    )]
    RemovalUncertain {
        /// Why the removal write is uncertain.
        #[source]
        error: ControlError,
        /// The identifier of the token the removed host named.
        credential_id: CredentialId,
    },
}

impl From<ProviderCredentialError> for ReviewHostCredentialError {
    fn from(error: ProviderCredentialError) -> Self {
        match error {
            ProviderCredentialError::Control(error) => Self::Control(error),
            ProviderCredentialError::Credential(error) => Self::Credential(error),
            ProviderCredentialError::Unrecorded {
                error,
                credential_id,
                cleanup,
            } => Self::Unrecorded {
                error,
                credential_id,
                cleanup,
            },
            ProviderCredentialError::Unstored {
                error,
                credential_id,
                cleanup,
            } => Self::Unstored {
                error,
                credential_id,
                cleanup,
            },
            ProviderCredentialError::BindingUncertain {
                error,
                credential_id,
                replaced,
            } => Self::BindingUncertain {
                error,
                credential_id,
                replaced,
            },
        }
    }
}

/// A refusal or failure to read a host's token for a review.
///
/// No message contains token bytes. Both categories mean the operation stops:
/// there is no fallback to another token or to none.
#[derive(Debug, Error)]
pub enum ReviewHostUseError {
    /// The settings store cannot be used.
    #[error("the settings store cannot be used: {0}")]
    Settings(#[source] ControlError),
    /// No record has this identifier, or its REST origin is not the one the
    /// review recorded.
    #[error("the review host was removed or changed")]
    Changed,
    /// The token was stored by a different backend than the one this host
    /// opened.
    #[error(
        "credential {credential_id} was stored by {}, not {}",
        .stored.as_str(),
        .current.as_str()
    )]
    OtherBackend {
        /// The bound credential's identifier.
        credential_id: CredentialId,
        /// The backend recorded in the binding.
        stored: CredentialBackend,
        /// The backend of the open credential store.
        current: CredentialBackend,
    },
    /// The native store could not return the token.
    #[error("credential {credential_id} could not be read: {error}")]
    Store {
        /// The bound credential's identifier.
        credential_id: CredentialId,
        /// The native failure, with its category.
        #[source]
        error: CredentialError,
    },
    /// A GitHub sign-in's token cannot be used: the sign-in ended, its token
    /// expired before a refresh, or its slots cannot be read (ADR-0148).
    #[error(transparent)]
    SignIn(GitHubSignInError),
    /// A GCM login's token was not read from GCM for this account and
    /// username before the load (ADR-0149).
    #[error(
        "log in to the source control account again: Git Credential Manager returned no token for it"
    )]
    CredentialManager,
}

impl ReviewHostUseError {
    /// The stable code: `review_host_changed` when the record is gone or
    /// moved, `review_host_unavailable` when the token cannot be used, and
    /// the sign-in's own code (`signin_required`, `github_token_expired`, or
    /// `token_store_unavailable`) for a GitHub sign-in.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Changed => "review_host_changed",
            Self::SignIn(error) => error.code(),
            Self::CredentialManager => "signin_required",
            Self::Settings(_) | Self::OtherBackend { .. } | Self::Store { .. } => {
                "review_host_unavailable"
            }
        }
    }
}

/// A review host and its token, read for one operation. The token zeroes
/// itself on drop and `Debug` redacts it. It cannot be read back out: its one
/// use is [`Self::client`], which sends it to the host's REST origin.
pub struct LoadedReviewHost {
    host_id: Uuid,
    name: String,
    endpoint: ReviewHostEndpoint,
    /// The stored token's identifier, or `None` for a GCM login.
    credential_id: Option<CredentialId>,
    /// How the REST client sends the token.
    scheme: TokenScheme,
    /// The username Git's HTTPS sign-in sends with the token.
    git_username: String,
    secret: Secret,
}

impl LoadedReviewHost {
    /// The host's identifier.
    pub const fn host_id(&self) -> Uuid {
        self.host_id
    }

    /// The host's endpoint.
    pub const fn endpoint(&self) -> &ReviewHostEndpoint {
        &self.endpoint
    }

    /// The account's name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The stored token's opaque identifier, or `None` for a GCM login.
    pub const fn credential_id(&self) -> Option<&CredentialId> {
        self.credential_id.as_ref()
    }

    /// The HTTPS client that sends this host's token to its REST origin.
    ///
    /// # Errors
    ///
    /// [`ReviewHostError::TokenUnusable`] when the token cannot be a header
    /// value.
    pub fn client(&self) -> Result<ReviewHostClient, ReviewHostError> {
        ReviewHostClient::with_scheme(
            &self.endpoint,
            &self.secret,
            self.scheme,
            &self.git_username,
        )
    }

    /// The username Git's HTTPS sign-in sends with the token.
    pub(crate) fn git_username(&self) -> &str {
        &self.git_username
    }

    /// The token's bytes, for the credentialed run that sends them to Git
    /// (ADR-0149). Crate-only: no caller outside the runner reads a token.
    pub(crate) fn token_bytes(&self) -> &[u8] {
        self.secret.expose()
    }

    /// The token as text for a credentialed `gh` run's `GH_TOKEN` (ADR-0149),
    /// and only for a `github` account, whose token `gh` sends to `github.com`.
    /// `None` for another kind or a token that is not UTF-8 text.
    pub(crate) fn gh_token(&self) -> Option<Zeroizing<String>> {
        if self.endpoint.kind() != ReviewHostKind::GitHub {
            return None;
        }
        std::str::from_utf8(self.secret.expose())
            .ok()
            .map(|token| Zeroizing::new(token.to_owned()))
    }
}

impl std::fmt::Debug for LoadedReviewHost {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("LoadedReviewHost")
            .field("host_id", &self.host_id)
            .field("name", &self.name)
            .field("credential_id", &self.credential_id)
            .field("secret", &"<redacted>")
            .finish_non_exhaustive()
    }
}

impl ControlSnapshot {
    /// The recorded review hosts, in the order they were added.
    pub fn review_hosts(&self) -> &[ReviewHostStatus] {
        &self.review_hosts
    }

    /// Whether a review host holds the credential `id`.
    pub(super) fn review_host_binds_credential(&self, id: &CredentialId) -> bool {
        self.review_hosts.iter().any(|status| {
            status
                .binding
                .as_ref()
                .is_some_and(|binding| binding.id() == id)
        })
    }

    /// Whether any provider profile, package origin, or review host holds the
    /// credential `id`.
    fn credential_is_bound(&self, id: &CredentialId) -> bool {
        self.review_host_binds_credential(id)
            || self
                .provider_profiles
                .iter()
                .any(|status| status.credential().is_some_and(|other| other.id() == id))
            || self
                .package_profiles
                .iter()
                .any(|status| status.binds_credential(id))
    }
}

impl ControlStore {
    /// The recorded review hosts.
    pub fn review_hosts(&self) -> &[ReviewHostStatus] {
        &self.snapshot.review_hosts
    }

    /// The host with this exact name.
    pub fn review_host(&self, name: &str) -> Option<&ReviewHostStatus> {
        self.snapshot
            .review_hosts
            .iter()
            .find(|status| status.record.name == name)
    }

    /// Run every check [`Self::add_review_host`] applies to `host`, except the
    /// revision and the token, without recording anything. A caller uses it to
    /// show what a confirmation will name.
    ///
    /// # Errors
    ///
    /// [`ControlError::ReviewHostRefused`] with a fixed reason, or
    /// [`ControlError::Poisoned`].
    pub fn plan_review_host(
        &self,
        host: &NewReviewHost<'_>,
    ) -> Result<ReviewHostEndpoint, ControlError> {
        self.ensure_healthy()?;
        self.prepare_review_host(host).map(|(_, endpoint)| endpoint)
    }

    /// Validate `host` against the recorded hosts and build its record.
    fn prepare_review_host(
        &self,
        host: &NewReviewHost<'_>,
    ) -> Result<(ReviewHostRecord, ReviewHostEndpoint), ControlError> {
        if !valid_review_host_name(host.name) {
            return Err(refused(
                "a host name is 1 to 32 characters of a-z, 0-9 and hyphens, starting with a letter or digit",
            ));
        }
        let endpoint = ReviewHostEndpoint::new(host.kind, host.base_url, host.organization)
            .map_err(endpoint_refused)?;
        if self.snapshot.review_hosts.len() >= MAX_REVIEW_HOSTS {
            return Err(refused("at most 16 review hosts can be recorded"));
        }
        if self.review_host(host.name).is_some() {
            return Err(refused("an account with this name is already recorded"));
        }
        let record = ReviewHostRecord {
            id: Uuid::new_v4(),
            name: host.name.to_owned(),
            kind: host.kind,
            base_url: endpoint.base_url().map(str::to_owned),
            organization: endpoint.organization().map(str::to_owned),
        };
        Ok((record, endpoint))
    }

    /// Store `token` as a new credential and record the host with its binding.
    ///
    /// The order and the recovery rules are those of
    /// [`ControlStore::set_provider_credential`]: the native store, then one
    /// journal event, so a record never names an item OMGCode deleted.
    ///
    /// - A failed store that may have created an item tries to delete it. If
    ///   that fails, [`ReviewHostCredentialError::Unstored`] names the item.
    /// - A record refused before any journal write deletes the new item. If
    ///   that fails, [`ReviewHostCredentialError::Unrecorded`] names the item.
    /// - A record whose journal write or sync failed may still be recorded, so
    ///   the new item is kept and
    ///   [`ReviewHostCredentialError::BindingUncertain`] names it.
    ///
    /// # Errors
    ///
    /// The revision, name, endpoint, uniqueness, limit, and token checks run
    /// before any native I/O and return [`ReviewHostCredentialError::Control`].
    pub fn add_review_host(
        &mut self,
        credentials: &CredentialStore,
        host: &NewReviewHost<'_>,
        token: &Secret,
        expected_revision: u64,
    ) -> Result<ReviewHostAdded, ReviewHostCredentialError> {
        self.add_token_account(credentials, host, token, None, expected_revision)
    }

    /// [`Self::add_review_host`] with the username Git's HTTPS sign-in sends
    /// with the token (ADR-0149). `None` uses the kind's default.
    ///
    /// # Errors
    ///
    /// As [`Self::add_review_host`], and a username [`valid_git_username`]
    /// refuses.
    pub fn add_token_account(
        &mut self,
        credentials: &CredentialStore,
        host: &NewReviewHost<'_>,
        token: &Secret,
        username: Option<&str>,
        expected_revision: u64,
    ) -> Result<ReviewHostAdded, ReviewHostCredentialError> {
        self.check_revision(expected_revision)?;
        let (record, _) = self.prepare_review_host(host)?;
        validate_review_token(token).map_err(token_refused)?;
        let username = checked_username(username)?;
        self.store_and_add(credentials, record, token, None, username)
    }

    /// Record a new account whose token Git Credential Manager keeps
    /// (ADR-0149). Nothing is stored: the event names the login GCM
    /// returned. A login whose username an account of the same endpoint
    /// already holds is refused.
    ///
    /// # Errors
    ///
    /// The checks of [`Self::plan_review_host`], a stale revision, and a
    /// duplicate login.
    pub fn add_credential_manager_account(
        &mut self,
        host: &NewReviewHost<'_>,
        login: CredentialManagerLogin,
        expected_revision: u64,
    ) -> Result<Uuid, ControlError> {
        self.check_revision(expected_revision)?;
        let (record, endpoint) = self.prepare_review_host(host)?;
        self.check_login_unique(&endpoint, &login, None)?;
        let host_id = record.id;
        self.append(
            Action::ReviewHostAdded {
                host: record,
                binding: None,
                sign_in: None,
                credential_manager: Some(login),
                username: None,
            },
            self.next_revision()?,
        )?;
        Ok(host_id)
    }

    /// Refuse a GCM login that another account of `endpoint` holds.
    fn check_login_unique(
        &self,
        endpoint: &ReviewHostEndpoint,
        login: &CredentialManagerLogin,
        except: Option<Uuid>,
    ) -> Result<(), ControlError> {
        if login_taken(&self.snapshot, endpoint, login, except) {
            return Err(refused(
                "another account of this provider and endpoint is already logged in as this user",
            ));
        }
        Ok(())
    }

    /// Bind the GCM login `login` to the named account, replacing its stored
    /// token or its earlier login (ADR-0149). A login equal to the recorded
    /// one records nothing. A replaced token's items are deleted once the
    /// change is recorded.
    ///
    /// # Errors
    ///
    /// A stale revision, an unknown account, and a duplicate login are
    /// [`ReviewHostCredentialError::Control`].
    pub fn log_in_account(
        &mut self,
        credentials: &CredentialStore,
        name: &str,
        login: CredentialManagerLogin,
        expected_revision: u64,
    ) -> Result<AccountLoggedIn, ReviewHostCredentialError> {
        self.check_revision(expected_revision)?;
        let status = self
            .review_host(name)
            .ok_or(ControlError::UnknownReviewHost)?;
        let host_id = status.id();
        if status.credential_manager.as_ref() == Some(&login) {
            return Ok(AccountLoggedIn {
                host_id,
                replaced: None,
                orphan: None,
                slot_orphan: None,
            });
        }
        let endpoint = status.endpoint.clone();
        let (replaced, replaced_sign_in) = (status.binding.clone(), status.sign_in.clone());
        self.check_login_unique(&endpoint, &login, Some(host_id))?;
        self.append(
            Action::ReviewHostTokenBound {
                host_id,
                binding: None,
                sign_in: None,
                credential_manager: Some(login),
                username: None,
            },
            self.next_revision()?,
        )?;
        let storage_root = self.data_directory.live_path().ok();
        let (orphan, slot_orphan) = retire_binding(
            storage_root.as_deref(),
            credentials,
            replaced.as_ref(),
            replaced_sign_in.as_ref(),
        );
        Ok(AccountLoggedIn {
            host_id,
            replaced: replaced.map(|binding| binding.id().clone()),
            orphan,
            slot_orphan,
        })
    }

    /// Check that `name` can hold a GitHub sign-in, without recording
    /// anything: an existing `github` host, or a name a new `github` host may
    /// take. Returns whether the host exists. A caller runs it before the
    /// device flow, so the operator never approves a sign-in that would then
    /// be refused.
    ///
    /// # Errors
    ///
    /// [`ControlError::ReviewHostRefused`] for a host of another kind, or the
    /// refusals of [`Self::plan_review_host`] for a new one.
    pub fn plan_github_sign_in(&self, name: &str) -> Result<bool, ControlError> {
        self.ensure_healthy()?;
        match self.review_host(name) {
            Some(status) if status.kind() == ReviewHostKind::GitHub => Ok(true),
            Some(_) => Err(refused(
                "only a GitHub (github.com) review host can sign in with GitHub",
            )),
            None => self.prepare_review_host(&github_host(name)).map(|_| false),
        }
    }

    /// Record a new `github` host named `name` whose binding holds a GitHub
    /// sign-in (ADR-0148). `first_record` is the sign-in's first token record,
    /// stored as the bound slot. The order and recovery rules are those of
    /// [`Self::add_review_host`].
    ///
    /// # Errors
    ///
    /// As [`Self::add_review_host`].
    pub fn add_signed_in_review_host(
        &mut self,
        credentials: &CredentialStore,
        name: &str,
        first_record: &Secret,
        sign_in: GitHubSignIn,
        expected_revision: u64,
    ) -> Result<ReviewHostAdded, ReviewHostCredentialError> {
        self.check_revision(expected_revision)?;
        let (record, _) = self.prepare_review_host(&github_host(name))?;
        self.store_and_add(credentials, record, first_record, Some(sign_in), None)
    }

    fn store_and_add(
        &mut self,
        credentials: &CredentialStore,
        record: ReviewHostRecord,
        item: &Secret,
        sign_in: Option<GitHubSignIn>,
        username: Option<String>,
    ) -> Result<ReviewHostAdded, ReviewHostCredentialError> {
        let id = CredentialId::parse(&Uuid::new_v4().simple().to_string())?;
        if let Err(error) = credentials.store(&id, item) {
            return Err(store_failure(credentials, id, error).into());
        }
        let binding = CredentialBinding::new(id.clone(), credentials.backend());
        let host_id = record.id;
        let appended = self.next_revision().and_then(|revision| {
            self.append(
                Action::ReviewHostAdded {
                    host: record,
                    binding: Some(binding.clone()),
                    sign_in,
                    credential_manager: None,
                    username,
                },
                revision,
            )
        });
        if let Err(error) = appended {
            return Err(discard_unrecorded(credentials, id, error, None));
        }
        Ok(ReviewHostAdded { host_id, binding })
    }

    /// Store `token` as a new credential for the named host and bind it, then
    /// delete the token it replaces. The recovery rules are those of
    /// [`Self::add_review_host`].
    ///
    /// # Errors
    ///
    /// The revision, host, and token checks run before any native I/O and
    /// return [`ReviewHostCredentialError::Control`].
    pub fn set_review_host_token(
        &mut self,
        credentials: &CredentialStore,
        name: &str,
        token: &Secret,
        expected_revision: u64,
    ) -> Result<ReviewHostTokenSet, ReviewHostCredentialError> {
        self.set_account_token(credentials, name, token, None, expected_revision)
    }

    /// [`Self::set_review_host_token`] with the username Git's HTTPS sign-in
    /// sends with the token (ADR-0149). It also replaces a GCM login.
    ///
    /// # Errors
    ///
    /// As [`Self::set_review_host_token`], and a username
    /// [`valid_git_username`] refuses.
    pub fn set_account_token(
        &mut self,
        credentials: &CredentialStore,
        name: &str,
        token: &Secret,
        username: Option<&str>,
        expected_revision: u64,
    ) -> Result<ReviewHostTokenSet, ReviewHostCredentialError> {
        self.check_revision(expected_revision)?;
        self.review_host(name)
            .ok_or(ControlError::UnknownReviewHost)?;
        validate_review_token(token).map_err(token_refused)?;
        let username = checked_username(username)?;
        self.store_and_rebind(credentials, name, token, None, username)
    }

    /// Bind a GitHub sign-in to the recorded `github` host `name`, replacing
    /// its pasted token or its earlier sign-in (ADR-0148). `first_record` is
    /// the sign-in's first token record. The replaced binding's items are
    /// deleted once the new one is recorded, and an earlier sign-in's session
    /// is ended first, so no refresh writes its slots again.
    ///
    /// # Errors
    ///
    /// As [`Self::set_review_host_token`], and
    /// [`ControlError::ReviewHostRefused`] for a host of another kind.
    pub fn sign_in_review_host(
        &mut self,
        credentials: &CredentialStore,
        name: &str,
        first_record: &Secret,
        sign_in: GitHubSignIn,
        expected_revision: u64,
    ) -> Result<ReviewHostTokenSet, ReviewHostCredentialError> {
        self.check_revision(expected_revision)?;
        if !self.plan_github_sign_in(name)? {
            return Err(ControlError::UnknownReviewHost.into());
        }
        self.store_and_rebind(credentials, name, first_record, Some(sign_in), None)
    }

    fn store_and_rebind(
        &mut self,
        credentials: &CredentialStore,
        name: &str,
        item: &Secret,
        sign_in: Option<GitHubSignIn>,
        username: Option<String>,
    ) -> Result<ReviewHostTokenSet, ReviewHostCredentialError> {
        let status = self
            .review_host(name)
            .ok_or(ControlError::UnknownReviewHost)?;
        let (host_id, replaced, replaced_sign_in) =
            (status.id(), status.binding.clone(), status.sign_in.clone());
        let id = CredentialId::parse(&Uuid::new_v4().simple().to_string())?;
        if let Err(error) = credentials.store(&id, item) {
            return Err(store_failure(credentials, id, error).into());
        }
        let binding = CredentialBinding::new(id.clone(), credentials.backend());
        let appended = self.next_revision().and_then(|revision| {
            self.append(
                Action::ReviewHostTokenBound {
                    host_id,
                    binding: Some(binding.clone()),
                    sign_in,
                    credential_manager: None,
                    username,
                },
                revision,
            )
        });
        if let Err(error) = appended {
            return Err(discard_unrecorded(
                credentials,
                id,
                error,
                replaced.as_ref().map(|binding| binding.id().clone()),
            ));
        }
        let storage_root = self.data_directory.live_path().ok();
        let (orphan, slot_orphan) = retire_binding(
            storage_root.as_deref(),
            credentials,
            replaced.as_ref(),
            replaced_sign_in.as_ref(),
        );
        Ok(ReviewHostTokenSet {
            host_id,
            binding,
            replaced: replaced.map(|binding| binding.id().clone()),
            orphan,
            slot_orphan,
        })
    }

    /// Record that the named host is removed, with its binding and every
    /// review bound to it. The token's native item still exists: the caller
    /// closes [`ReviewHostUnbinding::closed_reviews`] and then calls
    /// [`ReviewHostUnbinding::finish`].
    ///
    /// # Errors
    ///
    /// Refuses a stale revision or an unknown host before anything is
    /// recorded, as [`ReviewHostCredentialError::Control`]. A journal write or
    /// sync that failed after it began may have recorded the removal, and is
    /// [`ReviewHostCredentialError::RemovalUncertain`], which names the token's
    /// item so the operator can still find it.
    pub fn unbind_review_host(
        &mut self,
        name: &str,
        expected_revision: u64,
    ) -> Result<ReviewHostUnbinding, ReviewHostCredentialError> {
        self.check_revision(expected_revision)?;
        let status = self
            .review_host(name)
            .ok_or(ControlError::UnknownReviewHost)?;
        let (host_id, binding, sign_in) =
            (status.id(), status.binding.clone(), status.sign_in.clone());
        let closed_reviews = self.reviews_bound_to_review_host(host_id);
        let revision = self.next_revision()?;
        let appended = self.append(
            Action::ReviewHostRemoved {
                host_id,
                credential_id: binding.as_ref().map(|binding| binding.id().clone()),
                closed_reviews: closed_reviews.clone(),
            },
            revision,
        );
        if let Err(error) = appended {
            // A GCM login names no item, so an uncertain write leaves nothing
            // to find: the error is the journal's own.
            return Err(match &binding {
                Some(binding) if binding_write_uncertain(&error) => {
                    ReviewHostCredentialError::RemovalUncertain {
                        error,
                        credential_id: binding.id().clone(),
                    }
                }
                _ => ReviewHostCredentialError::Control(error),
            });
        }
        Ok(ReviewHostUnbinding {
            host_id,
            name: name.to_owned(),
            binding,
            sign_in,
            storage_root: self.data_directory.live_path().ok(),
            closed_reviews,
        })
    }

    /// Read the token of the host with this identifier for one operation.
    ///
    /// `expected_rest_origin` is the REST origin the operation recorded when
    /// it started. A host whose record is gone, or whose origin differs, is
    /// [`ReviewHostUseError::Changed`] and nothing is read, so a host removed
    /// and added again under the same name is never mistaken for the old one.
    ///
    /// The caller must keep this `ControlStore` open across the call, so a
    /// removal (which needs `&mut self` and the journal lock) cannot delete
    /// the item between the lookup and the load, and must drop it before any
    /// network I/O. A read records nothing.
    ///
    /// # Errors
    ///
    /// See [`ReviewHostUseError`]. A token that cannot be read is an error:
    /// the caller must not send an unauthenticated request in its place.
    ///
    /// A GCM login's token is `fetched`, which the caller read from GCM for
    /// this account before it opened the store (ADR-0149). A token read for
    /// another account or username is not used, and a GCM login with none is
    /// [`ReviewHostUseError::CredentialManager`].
    pub fn load_review_host(
        &self,
        credentials: &CredentialStore,
        host_id: Uuid,
        expected_rest_origin: &str,
        fetched: Option<&CredentialManagerToken>,
    ) -> Result<LoadedReviewHost, ReviewHostUseError> {
        self.ensure_healthy()
            .map_err(ReviewHostUseError::Settings)?;
        let status = self
            .snapshot
            .review_hosts
            .iter()
            .find(|status| status.id() == host_id)
            .filter(|status| status.rest_origin == expected_rest_origin)
            .ok_or(ReviewHostUseError::Changed)?;
        let Some(binding) = &status.binding else {
            return load_credential_manager(status, fetched);
        };
        if binding.backend() != credentials.backend() {
            return Err(ReviewHostUseError::OtherBackend {
                credential_id: binding.id().clone(),
                stored: binding.backend(),
                current: credentials.backend(),
            });
        }
        let secret = match &status.sign_in {
            None => credentials
                .load(binding.id())
                .map_err(|error| ReviewHostUseError::Store {
                    credential_id: binding.id().clone(),
                    error,
                })?,
            // A sign-in's current slot, read under its session lock (taken
            // after this journal's lock, never before it) with no request.
            Some(sign_in) => {
                let root = self
                    .data_directory
                    .live_path()
                    .map_err(|_| ReviewHostUseError::SignIn(GitHubSignInError::TokenStore))?;
                github_device::stored_access_token(&root, credentials, sign_in.slots(binding))
                    .map_err(ReviewHostUseError::SignIn)?
            }
        };
        Ok(LoadedReviewHost {
            host_id,
            name: status.name().to_owned(),
            endpoint: status.endpoint.clone(),
            credential_id: Some(binding.id().clone()),
            scheme: status.kind().token_scheme(),
            git_username: status.git_username().to_owned(),
            secret,
        })
    }

    /// Whether the named host's token can be read now. The token is read and
    /// dropped at once; nothing is returned from it. A Git Credential Manager
    /// login has no stored token and passes: GCM is never started under the
    /// settings lock, so its token is read, and a failure reported, only when
    /// the account is used.
    ///
    /// # Errors
    ///
    /// [`ReviewHostUseError::Changed`] for an unknown host, otherwise the
    /// failure [`Self::load_review_host`] would give.
    pub fn check_review_host_token(
        &self,
        credentials: &CredentialStore,
        name: &str,
    ) -> Result<(), ReviewHostUseError> {
        let status = self.review_host(name).ok_or(ReviewHostUseError::Changed)?;
        if status.credential_manager.is_some() {
            // GCM holds the token and is never started under this lock.
            return Ok(());
        }
        self.load_review_host(credentials, status.id(), &status.rest_origin, None)
            .map(drop)
    }
}

/// Refresh the GitHub sign-in of the review host `host_id`, if it has one
/// and its token has less than an hour left (ADR-0148). A review start calls
/// this for the host its address names, so the token it loads has at least
/// that long to run. See [`refresh_github_sign_ins_for_workspace`].
pub fn refresh_github_sign_in_of_host(
    data_directory: &Path,
    host_id: Uuid,
    cancel: &crate::turn::CancelToken,
) -> Vec<(String, GitHubSignInError)> {
    refresh_github_sign_ins_at(
        data_directory,
        &github_device::DeviceEndpoints::github(),
        &|_, status| status.id() == host_id,
        cancel,
    )
}

/// Refresh the GitHub sign-ins a turn in `workspace_id` can load: the hosts
/// bound to the workspace's `gh` profiles (ADR-0147) while its preferences
/// let it run `gh`, and, for a review workspace, its own host. Hosts the
/// workspace cannot use are not contacted.
///
/// The settings store is opened only to list the sign-ins and is released
/// before any request: each refresh runs under its own session lock alone. A
/// sign-in whose replacement or removal has written its signed-out marker
/// sends nothing. A refresh that listed the sign-in before a removal was
/// recorded, and takes the lock before the removal writes the marker, can
/// still send one refresh request and store the new pair; the removal then
/// waits for the lock and deletes both slots, so nothing loads that pair,
/// and a slot it cannot delete is reported. Failures are returned and stop
/// nothing else; an operation that then loads an expired token is refused
/// with `github_token_expired`.
pub fn refresh_github_sign_ins_for_workspace(
    data_directory: &Path,
    workspace_id: crate::policy::WorkspaceId,
    cancel: &crate::turn::CancelToken,
) -> Vec<(String, GitHubSignInError)> {
    refresh_github_sign_ins_at(
        data_directory,
        &github_device::DeviceEndpoints::github(),
        &|store, status| workspace_can_load(store, workspace_id, status),
        cancel,
    )
}

/// Whether a turn in `workspace_id` can load `host`'s token: a review
/// workspace's own host, or an account the workspace selects while it can
/// run a credentialed command at all (ADR-0149). A credentialed run needs
/// `execute`, `read`, `write`, and `task_network` enabled.
pub(crate) fn workspace_can_load(
    store: &ControlStore,
    workspace_id: crate::policy::WorkspaceId,
    host: &ReviewHostStatus,
) -> bool {
    if store
        .review_workspace(workspace_id)
        .is_some_and(|review| review.host_id() == host.id())
    {
        return true;
    }
    let runs_gh = store.workspace(workspace_id).is_some_and(|workspace| {
        let permissions = workspace.permissions();
        permissions.execute.permits()
            && permissions.read.permits()
            && permissions.write.permits()
            && permissions.task_network.permits()
    });
    runs_gh
        && store.source_control_selections().iter().any(|selection| {
            selection.workspace_id() == workspace_id && selection.host_id() == host.id()
        })
}

/// Refresh the recorded sign-ins `select` picks, one after another, against
/// `endpoints`; tests give a loopback one.
///
/// Only a `github` host can sign in, and a second host with its kind and
/// endpoint is refused, so at most one sign-in exists and a call sends at
/// most one refresh: no refresh waits behind another's request on settings
/// it read before that request. The settings are read for the selection and
/// released before the request, because no request is sent under them.
pub(crate) fn refresh_github_sign_ins_at(
    data_directory: &Path,
    endpoints: &github_device::DeviceEndpoints,
    select: &dyn Fn(&ControlStore, &ReviewHostStatus) -> bool,
    cancel: &crate::turn::CancelToken,
) -> Vec<(String, GitHubSignInError)> {
    let signed_in: Vec<(String, CredentialBinding, GitHubSignIn)> =
        match ControlStore::open_existing_waiting(data_directory) {
            Ok(Some(store)) => store
                .review_hosts()
                .iter()
                .filter(|status| select(&store, status))
                .filter_map(|status| {
                    let sign_in = status.sign_in.clone()?;
                    let binding = status.binding.clone()?;
                    Some((status.name().to_owned(), binding, sign_in))
                })
                .collect(),
            // No settings, or settings that cannot be read: nothing to
            // refresh here, and the operation reports the settings itself.
            Ok(None) | Err(_) => return Vec::new(),
        };
    if signed_in.is_empty() {
        return Vec::new();
    }
    let Ok(credentials) = CredentialStore::open(data_directory) else {
        return signed_in
            .into_iter()
            .map(|(name, _, _)| (name, GitHubSignInError::TokenStore))
            .collect();
    };
    let mut failures = Vec::new();
    for (name, binding, sign_in) in signed_in {
        if binding.backend() != credentials.backend() {
            failures.push((name, GitHubSignInError::TokenStore));
            continue;
        }
        if let Err(error) = github_device::refresh_if_due(
            data_directory,
            &credentials,
            endpoints,
            sign_in.slots(&binding),
            cancel,
        ) {
            failures.push((name, error));
        }
    }
    failures
}

/// Handle a journal append that did not record a new binding: keep the new
/// item when the write may have happened, and delete it otherwise.
fn discard_unrecorded(
    credentials: &CredentialStore,
    id: CredentialId,
    error: ControlError,
    replaced: Option<CredentialId>,
) -> ReviewHostCredentialError {
    if binding_write_uncertain(&error) {
        return ReviewHostCredentialError::BindingUncertain {
            error,
            credential_id: id,
            replaced,
        };
    }
    match credentials.delete(&id) {
        Ok(()) | Err(CredentialError::NotFound) => ReviewHostCredentialError::Control(error),
        Err(cleanup) => ReviewHostCredentialError::Unrecorded {
            error,
            credential_id: id,
            cleanup,
        },
    }
}

fn refused(reason: &'static str) -> ControlError {
    ControlError::ReviewHostRefused(reason)
}

fn endpoint_refused(refusal: EndpointRefusal) -> ControlError {
    refused(refusal.reason())
}

fn token_refused(refusal: TokenRefusal) -> ControlError {
    refused(refusal.reason())
}

/// A typed username for a stored token, checked; `None` keeps the kind's
/// default.
fn checked_username(username: Option<&str>) -> Result<Option<String>, ControlError> {
    match username {
        None => Ok(None),
        Some(username) if valid_git_username(username) => Ok(Some(username.to_owned())),
        Some(_) => Err(refused(USERNAME_REFUSED)),
    }
}

/// Whether an account of `endpoint` other than `except` holds `login`.
fn login_taken(
    state: &ControlSnapshot,
    endpoint: &ReviewHostEndpoint,
    login: &CredentialManagerLogin,
    except: Option<Uuid>,
) -> bool {
    state.review_hosts.iter().any(|status| {
        Some(status.id()) != except
            && status.endpoint == *endpoint
            && status.credential_manager.as_ref() == Some(login)
    })
}

/// The load of a GCM login: the token the caller read from GCM for this
/// account and username, or a refusal.
fn load_credential_manager(
    status: &ReviewHostStatus,
    fetched: Option<&CredentialManagerToken>,
) -> Result<LoadedReviewHost, ReviewHostUseError> {
    let login = status
        .credential_manager
        .as_ref()
        .ok_or(ReviewHostUseError::CredentialManager)?;
    let fetched = fetched
        .filter(|token| token.host_id == status.id() && token.username == login.username)
        .ok_or(ReviewHostUseError::CredentialManager)?;
    let secret = Secret::new(fetched.secret.expose().to_vec())
        .map_err(|_| ReviewHostUseError::CredentialManager)?;
    Ok(LoadedReviewHost {
        host_id: status.id(),
        name: status.name().to_owned(),
        endpoint: status.endpoint.clone(),
        credential_id: None,
        scheme: status.kind().credential_manager_scheme(),
        git_username: login.username.clone(),
        secret,
    })
}

/// Replay's check of an account's credential: a stored binding (with an
/// optional GitHub sign-in and username) or a GCM login, never both.
fn check_credential(
    kind: ReviewHostKind,
    binding: Option<&CredentialBinding>,
    sign_in: Option<&GitHubSignIn>,
    credential_manager: Option<&CredentialManagerLogin>,
    username: Option<&str>,
) -> Result<(), ControlError> {
    check_sign_in(kind, sign_in)?;
    let valid = match (binding, credential_manager) {
        (Some(_), None) => username.is_none_or(valid_git_username),
        (None, Some(login)) => {
            sign_in.is_none() && username.is_none() && valid_git_username(&login.username)
        }
        _ => false,
    };
    if valid {
        Ok(())
    } else {
        Err(ControlError::Invalid(
            "an account credential that is neither a stored token nor a GCM login",
        ))
    }
}

/// What a new `github` host named `name` is: GitHub's fixed endpoint.
const fn github_host(name: &str) -> NewReviewHost<'_> {
    NewReviewHost {
        name,
        kind: ReviewHostKind::GitHub,
        base_url: None,
        organization: None,
    }
}

/// Replay's check of a binding's sign-in: only a `github` host holds one, and
/// it must be the shape the commands record.
fn check_sign_in(kind: ReviewHostKind, sign_in: Option<&GitHubSignIn>) -> Result<(), ControlError> {
    match sign_in {
        None => Ok(()),
        Some(sign_in) if kind == ReviewHostKind::GitHub && sign_in.valid() => Ok(()),
        Some(_) => Err(ControlError::Invalid(
            "a GitHub sign-in on a host that is not GitHub, or with an invalid shape",
        )),
    }
}

/// The events and bytes the recorded hosts keep free so each can be removed.
pub(super) fn removal_reserve(snapshot: &ControlSnapshot) -> (usize, usize) {
    let events = snapshot.review_hosts.len();
    (
        events,
        events.saturating_mul(REVIEW_HOST_REMOVAL_RESERVE_BYTES),
    )
}

/// Validate and apply one review host action during replay or append preflight.
pub(super) fn apply(state: &mut ControlSnapshot, action: &Action) -> Result<(), ControlError> {
    match action {
        Action::ReviewHostAdded {
            host,
            binding,
            sign_in,
            credential_manager,
            username,
        } => {
            let endpoint = host.endpoint()?;
            check_credential(
                host.kind,
                binding.as_ref(),
                sign_in.as_ref(),
                credential_manager.as_ref(),
                username.as_deref(),
            )?;
            if !valid_uuid(host.id)
                || !valid_review_host_name(&host.name)
                || state.review_hosts.len() >= MAX_REVIEW_HOSTS
                || state.review_hosts.iter().any(|existing| {
                    existing.record.id == host.id || existing.record.name == host.name
                })
                || credential_manager
                    .as_ref()
                    .is_some_and(|login| login_taken(state, &endpoint, login, None))
            {
                return Err(ControlError::Invalid(
                    "invalid or duplicate review host record",
                ));
            }
            if binding
                .as_ref()
                .is_some_and(|binding| state.credential_is_bound(binding.id()))
            {
                return Err(ControlError::Invalid(
                    "a credential is already bound to a review host, a provider profile, or a package origin",
                ));
            }
            state.review_hosts.push(ReviewHostStatus {
                rest_origin: endpoint.rest_origin(),
                record: host.clone(),
                binding: binding.clone(),
                sign_in: sign_in.clone(),
                credential_manager: credential_manager.clone(),
                username: username.clone(),
                endpoint,
            });
        }
        Action::ReviewHostTokenBound {
            host_id,
            binding,
            sign_in,
            credential_manager,
            username,
        } => {
            if binding
                .as_ref()
                .is_some_and(|binding| state.credential_is_bound(binding.id()))
            {
                return Err(ControlError::Invalid(
                    "a credential is already bound to a review host, a provider profile, or a package origin",
                ));
            }
            let (kind, endpoint) = state
                .review_hosts
                .iter()
                .find(|status| status.record.id == *host_id)
                .map(|status| (status.record.kind, status.endpoint.clone()))
                .ok_or(ControlError::Invalid(
                    "token binding for an unknown review host",
                ))?;
            check_credential(
                kind,
                binding.as_ref(),
                sign_in.as_ref(),
                credential_manager.as_ref(),
                username.as_deref(),
            )?;
            if credential_manager
                .as_ref()
                .is_some_and(|login| login_taken(state, &endpoint, login, Some(*host_id)))
            {
                return Err(ControlError::Invalid(
                    "a GCM login that another account of its endpoint holds",
                ));
            }
            let status = state
                .review_hosts
                .iter_mut()
                .find(|status| status.record.id == *host_id)
                .ok_or(ControlError::Invalid(
                    "token binding for an unknown review host",
                ))?;
            status.binding = binding.clone();
            status.sign_in = sign_in.clone();
            status.credential_manager = credential_manager.clone();
            status.username = username.clone();
        }
        Action::ReviewHostRemoved {
            host_id,
            credential_id,
            closed_reviews,
        } => {
            let index = state
                .review_hosts
                .iter()
                .position(|status| status.record.id == *host_id)
                .ok_or(ControlError::Invalid("removal of an unknown review host"))?;
            let matches_binding = state.review_hosts.get(index).is_some_and(|status| {
                status.binding.as_ref().map(CredentialBinding::id) == credential_id.as_ref()
            });
            if !matches_binding {
                return Err(ControlError::Invalid(
                    "review host removal does not match the recorded binding",
                ));
            }
            // The record closes every open review bound to the host and
            // names exactly those reviews (ADR-0144).
            super::review_workspace::close_for_removed_host(state, *host_id, closed_reviews)?;
            state.review_hosts.remove(index);
        }
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests;
