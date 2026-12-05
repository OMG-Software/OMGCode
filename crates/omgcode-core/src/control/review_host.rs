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

use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use super::credential::{
    CredentialBackend, CredentialBinding, CredentialError, CredentialId, CredentialStore,
    OrphanedCredential, ProviderCredentialError, Secret, Zeroizing, binding_write_uncertain,
    delete_unbound_credential, store_failure,
};
use super::{Action, ControlError, ControlSnapshot, ControlStore, valid_uuid};
use crate::review_host::{
    EndpointRefusal, ReviewHostClient, ReviewHostEndpoint, ReviewHostError, ReviewHostKind,
    TokenRefusal, valid_review_host_name, validate_review_token,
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

/// One recorded review host, with the token binding it holds. Configuration,
/// never authority.
#[derive(Clone, Debug, Serialize)]
pub struct ReviewHostStatus {
    #[serde(flatten)]
    record: ReviewHostRecord,
    /// The origin a token is sent to, derived from the endpoint.
    rest_origin: String,
    binding: CredentialBinding,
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

    /// The token's opaque identifier and backend.
    pub const fn binding(&self) -> &CredentialBinding {
        &self.binding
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

/// The outcome of setting a new token.
#[derive(Debug)]
#[must_use]
pub struct ReviewHostTokenSet {
    /// The host that now holds the binding.
    pub host_id: Uuid,
    /// The new binding.
    pub binding: CredentialBinding,
    /// The token this binding replaced.
    pub replaced: CredentialId,
    /// The replaced token, when its native item could not be deleted.
    pub orphan: Option<OrphanedCredential>,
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
    binding: CredentialBinding,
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

    /// The token's identifier.
    pub const fn credential_id(&self) -> &CredentialId {
        self.binding.id()
    }

    /// The reviews the removal record closed. The caller stops their turns and
    /// deletes their folders before [`Self::finish`].
    pub fn closed_reviews(&self) -> &[Uuid] {
        &self.closed_reviews
    }

    /// Delete the token's native item. An item that cannot be deleted is
    /// returned as an orphan, never as an error that hides the removal.
    pub fn finish(self, credentials: &CredentialStore) -> ReviewHostRemoval {
        let orphan = delete_unbound_credential(credentials, &self.binding);
        ReviewHostRemoval {
            host_id: self.host_id,
            name: self.name,
            removed: self.binding.id().clone(),
            closed_reviews: self.closed_reviews,
            orphan,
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
    /// The removed token's identifier.
    pub removed: CredentialId,
    /// The reviews the removal closed.
    pub closed_reviews: Vec<Uuid>,
    /// The token, when its native item could not be deleted.
    pub orphan: Option<OrphanedCredential>,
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
}

impl ReviewHostUseError {
    /// The stable code: `review_host_changed` when the record is gone or
    /// moved, and `review_host_unavailable` when the token cannot be used.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Changed => "review_host_changed",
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
    endpoint: ReviewHostEndpoint,
    credential_id: CredentialId,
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

    /// The token's opaque identifier.
    pub const fn credential_id(&self) -> &CredentialId {
        &self.credential_id
    }

    /// The HTTPS client that sends this host's token to its REST origin.
    ///
    /// # Errors
    ///
    /// [`ReviewHostError::TokenUnusable`] when the token cannot be a header
    /// value.
    pub fn client(&self) -> Result<ReviewHostClient, ReviewHostError> {
        ReviewHostClient::new(&self.endpoint, &self.secret)
    }

    /// The token as text for a bound `gh` run's `GH_TOKEN` (ADR-0147), and
    /// only for a `github` host, whose token `gh` sends to `github.com`.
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
        self.review_hosts
            .iter()
            .any(|status| status.binding.id() == id)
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
            return Err(refused("a review host with this name is already recorded"));
        }
        if self
            .snapshot
            .review_hosts
            .iter()
            .any(|status| status.endpoint == endpoint)
        {
            return Err(refused(
                "a review host with this kind and endpoint is already recorded",
            ));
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
        self.check_revision(expected_revision)?;
        let (record, _) = self.prepare_review_host(host)?;
        validate_review_token(token).map_err(token_refused)?;
        let id = CredentialId::parse(&Uuid::new_v4().simple().to_string())?;
        if let Err(error) = credentials.store(&id, token) {
            return Err(store_failure(credentials, id, error).into());
        }
        let binding = CredentialBinding::new(id.clone(), credentials.backend());
        let host_id = record.id;
        let appended = self.next_revision().and_then(|revision| {
            self.append(
                Action::ReviewHostAdded {
                    host: record,
                    binding: binding.clone(),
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
        self.check_revision(expected_revision)?;
        let status = self
            .review_host(name)
            .ok_or(ControlError::UnknownReviewHost)?;
        let (host_id, replaced) = (status.id(), status.binding.clone());
        validate_review_token(token).map_err(token_refused)?;
        let id = CredentialId::parse(&Uuid::new_v4().simple().to_string())?;
        if let Err(error) = credentials.store(&id, token) {
            return Err(store_failure(credentials, id, error).into());
        }
        let binding = CredentialBinding::new(id.clone(), credentials.backend());
        let appended = self.next_revision().and_then(|revision| {
            self.append(
                Action::ReviewHostTokenBound {
                    host_id,
                    binding: binding.clone(),
                },
                revision,
            )
        });
        if let Err(error) = appended {
            return Err(discard_unrecorded(
                credentials,
                id,
                error,
                Some(replaced.id().clone()),
            ));
        }
        let orphan = delete_unbound_credential(credentials, &replaced);
        Ok(ReviewHostTokenSet {
            host_id,
            binding,
            replaced: replaced.id().clone(),
            orphan,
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
        let (host_id, binding) = (status.id(), status.binding.clone());
        let closed_reviews = self.reviews_bound_to_review_host(host_id);
        let revision = self.next_revision()?;
        let appended = self.append(
            Action::ReviewHostRemoved {
                host_id,
                credential_id: binding.id().clone(),
                closed_reviews: closed_reviews.clone(),
            },
            revision,
        );
        if let Err(error) = appended {
            return Err(if binding_write_uncertain(&error) {
                ReviewHostCredentialError::RemovalUncertain {
                    error,
                    credential_id: binding.id().clone(),
                }
            } else {
                ReviewHostCredentialError::Control(error)
            });
        }
        Ok(ReviewHostUnbinding {
            host_id,
            name: name.to_owned(),
            binding,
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
    pub fn load_review_host(
        &self,
        credentials: &CredentialStore,
        host_id: Uuid,
        expected_rest_origin: &str,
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
        let binding = &status.binding;
        if binding.backend() != credentials.backend() {
            return Err(ReviewHostUseError::OtherBackend {
                credential_id: binding.id().clone(),
                stored: binding.backend(),
                current: credentials.backend(),
            });
        }
        let secret = credentials
            .load(binding.id())
            .map_err(|error| ReviewHostUseError::Store {
                credential_id: binding.id().clone(),
                error,
            })?;
        Ok(LoadedReviewHost {
            host_id,
            endpoint: status.endpoint.clone(),
            credential_id: binding.id().clone(),
            secret,
        })
    }

    /// Whether the named host's token can be read now. The token is read and
    /// dropped at once; nothing is returned from it.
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
        self.load_review_host(credentials, status.id(), &status.rest_origin)
            .map(drop)
    }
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
        Action::ReviewHostAdded { host, binding } => {
            let endpoint = host.endpoint()?;
            if !valid_uuid(host.id)
                || !valid_review_host_name(&host.name)
                || state.review_hosts.len() >= MAX_REVIEW_HOSTS
                || state.review_hosts.iter().any(|existing| {
                    existing.record.id == host.id
                        || existing.record.name == host.name
                        || existing.endpoint == endpoint
                })
            {
                return Err(ControlError::Invalid(
                    "invalid or duplicate review host record",
                ));
            }
            if state.credential_is_bound(binding.id()) {
                return Err(ControlError::Invalid(
                    "a credential is already bound to a review host, a provider profile, or a package origin",
                ));
            }
            state.review_hosts.push(ReviewHostStatus {
                rest_origin: endpoint.rest_origin(),
                record: host.clone(),
                binding: binding.clone(),
                endpoint,
            });
        }
        Action::ReviewHostTokenBound { host_id, binding } => {
            if state.credential_is_bound(binding.id()) {
                return Err(ControlError::Invalid(
                    "a credential is already bound to a review host, a provider profile, or a package origin",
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
            let matches_binding = state
                .review_hosts
                .get(index)
                .is_some_and(|status| status.binding.id() == credential_id);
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
