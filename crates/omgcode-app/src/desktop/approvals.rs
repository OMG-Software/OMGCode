//! Approval commands (ADR-0046).
//!
//! The service decides nothing about authority. Core owns the approval
//! records, the exact-binding review, and the refusals. This module lists
//! records, asks core to review the recorded request an approval is bound to,
//! issues a single-use review token for an exact review, and refuses an
//! approve whose token is missing, expired, or for another approval.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::Ordering;
use std::time::Instant;

use omgcode_core::control::{
    ApprovalOperation, ApprovalState, ApprovalStatus, ControlError, ControlStore, ReviewedHost,
    WebHostPattern, WebHostRefusal, WorkspaceRegistration, now_unix,
};
use omgcode_core::session::{SessionInspection, TranscriptEntryKind};
use omgcode_core::turn::{
    ApprovalReview, RecordedCandidate, RecordedReview, ReviewCandidate, ReviewField,
    ReviewedRequest, display_safe_line, review_approval, review_recorded_approval,
};
use uuid::Uuid;

use super::error::DesktopError;
use super::review_tokens::RedeemError;
use super::settings_changes::{ChangeGuard, Confirmation, SettingsPrompt, confirm};
use super::state::folder_of_directory;
use super::wire::{
    AllowHostView, ApprovalDecideRequest, ApprovalDetail, ApprovalField, ApprovalList,
    ApprovalRequest, ApprovalView, ApprovalsSummary, Binding, Decision,
};
use super::{DesktopService, Inner};

/// Most non-pending approvals `approvals_list` returns, the most recent ones.
const MAX_LISTED_RESOLVED: usize = 50;

/// Core's reviewed fields as the wire carries them.
fn fields_of(fields: Vec<ReviewField>) -> Vec<ApprovalField> {
    fields
        .into_iter()
        .map(|field| ApprovalField {
            label: field.label.to_owned(),
            value: field.value,
            multiline: field.multiline,
        })
        .collect()
}

impl DesktopService {
    /// How many approvals are pending.
    ///
    /// Without a settings store the count is 0. When the store stays busy past
    /// the bounded wait, the last count read is returned: this is an advisory
    /// badge and grants nothing.
    ///
    /// # Errors
    ///
    /// `control` when the settings store is invalid.
    pub fn approvals_summary(&self) -> Result<ApprovalsSummary, DesktopError> {
        let inner = &self.inner;
        let pending = match inner.open_control() {
            Ok(Some(store)) => {
                let statuses = store
                    .approval_statuses(now_unix())
                    .map_err(|error| DesktopError::from_control(&error))?;
                drop(store);
                inner.note_pending(&statuses)
            }
            Ok(None) => {
                inner.pending_cache.store(0, Ordering::Relaxed);
                0
            }
            Err(error) if error.code() == "busy" => inner.pending_cache.load(Ordering::Relaxed),
            Err(error) => return Err(error),
        };
        Ok(ApprovalsSummary { pending })
    }

    /// Every pending approval, then the 50 most recent others, each joined with
    /// its session's title and folder when the index knows the session.
    ///
    /// # Errors
    ///
    /// `busy` or `control` for the settings store, `internal` for service state.
    pub fn approvals_list(&self) -> Result<ApprovalList, DesktopError> {
        let inner = &self.inner;
        let now = now_unix();
        // Statuses first; the store is released before the index is locked.
        let statuses = match inner.open_control()? {
            Some(store) => {
                let statuses = store
                    .approval_statuses(now)
                    .map_err(|error| DesktopError::from_control(&error))?;
                drop(store);
                statuses
            }
            None => Vec::new(),
        };
        inner.note_pending(&statuses);
        let (pending, resolved): (Vec<ApprovalStatus>, Vec<ApprovalStatus>) = statuses
            .into_iter()
            .partition(|status| status.state == ApprovalState::Pending);
        let skip = resolved.len().saturating_sub(MAX_LISTED_RESOLVED);
        let chosen: Vec<ApprovalStatus> = pending
            .into_iter()
            .chain(resolved.into_iter().skip(skip))
            .collect();
        let approvals = inner.views_of(&chosen)?;
        Ok(ApprovalList {
            now_unix: now,
            approvals,
        })
    }

    /// Review the recorded request that one approval is bound to.
    ///
    /// A decided approval is described by [`Self::decided_detail`]. For a pending
    /// one, the session's journal is inspected without the writer lock and core
    /// finds the recorded request whose digest the approval holds. Only an
    /// `exact` result carries the tool, the fields, and a fresh single-use
    /// review token, which replaces any earlier token for this approval.
    ///
    /// # Errors
    ///
    /// `not_found` for an unknown approval, `busy` when a turn runs here for the
    /// session or a store or journal is held, `invalid_journal`, `control`.
    pub fn approval_detail(
        &self,
        request: ApprovalRequest,
    ) -> Result<ApprovalDetail, DesktopError> {
        let inner = &self.inner;
        let status = inner.status_of_approval(request.id)?;
        let not_reviewed = |binding: Binding| -> Result<ApprovalDetail, DesktopError> {
            Ok(ApprovalDetail {
                approval: inner.view_of(&status)?,
                binding,
                tool: None,
                fields: Vec::new(),
                review_token: None,
                waiting: false,
                allow_host: None,
            })
        };
        if status.state != ApprovalState::Pending {
            return self.decided_detail(&status);
        }
        // A running turn holds the session journal. When it is waiting on this
        // approval (ADR-0063), the call it published is the only candidate;
        // core still recomputes the digest from it and the live workspace.
        // A turn running for any other reason makes the review busy.
        let awaited = if inner.is_running(status.session_id)? {
            match inner.awaited_call(status.session_id)? {
                Some(call) if call.approval_id == status.id => Some(call),
                _ => return Err(DesktopError::busy()),
            }
        } else {
            None
        };
        let inspection;
        let candidates: Vec<ReviewCandidate<'_>> = if let Some(call) = &awaited {
            vec![ReviewCandidate {
                tool: &call.tool,
                arguments: &call.arguments,
            }]
        } else {
            let path = match inner.resolve_path(status.session_id) {
                Ok(path) => path,
                Err(error) if error.code() == "not_found" => {
                    return not_reviewed(Binding::NotFound);
                }
                Err(error) => return Err(error),
            };
            inspection = SessionInspection::inspect(&path)
                .map_err(|error| DesktopError::from_session(&error))?;
            inspection
                .entries
                .iter()
                .filter_map(|entry| match &entry.kind {
                    TranscriptEntryKind::ToolRequested {
                        tool, arguments, ..
                    } => Some(ReviewCandidate { tool, arguments }),
                    _ => None,
                })
                .collect()
        };
        // No service lock and no control store is held; core opens its own.
        // A Git write is prepared in the same confined worker program that
        // a turn uses (ADR-0134); this process never opens the repository.
        let review = review_approval(
            &inner.data_root,
            &status,
            &candidates,
            inner.claude_code.relay.as_deref(),
        )
        .map_err(|error| DesktopError::from_review(&error))?;
        match review {
            ApprovalReview::Exact(reviewed) => {
                let (allow_host, offered) = allow_host_view(reviewed.allow_host);
                let token = inner.lock_reviews()?.issue(
                    status.id,
                    &status.request_sha256,
                    offered,
                    Instant::now(),
                );
                Ok(ApprovalDetail {
                    approval: inner.view_of(&status)?,
                    binding: Binding::Exact,
                    tool: Some(reviewed.tool),
                    fields: fields_of(reviewed.fields),
                    review_token: Some(token),
                    waiting: awaited.is_some(),
                    allow_host,
                })
            }
            ApprovalReview::Stale(_) => not_reviewed(Binding::Stale),
            ApprovalReview::NotFound => not_reviewed(Binding::NotFound),
        }
    }

    /// Describe a decided approval's request for reading (ADR-0167).
    ///
    /// Core follows the model action journal's record of the calls that
    /// asked for, were denied, outlived, or consumed the approval to that
    /// call's arguments in the session journal, which is inspected without
    /// the writer lock even while a turn runs there. Nothing live is read or
    /// recomputed, no review token is issued, and `waiting` is false. A
    /// session the index no longer knows gives `not_found`.
    ///
    /// # Errors
    ///
    /// `busy` when a writer's lock blocks a journal read, `invalid_journal`
    /// for a session journal that fails validation, `action_journal` for an
    /// action journal that cannot be read.
    fn decided_detail(&self, status: &ApprovalStatus) -> Result<ApprovalDetail, DesktopError> {
        let inner = &self.inner;
        let detail = |binding: Binding, reviewed: Option<ReviewedRequest>| {
            let (tool, fields) = reviewed.map_or((None, Vec::new()), |reviewed| {
                (Some(reviewed.tool), fields_of(reviewed.fields))
            });
            Ok(ApprovalDetail {
                approval: inner.view_of(status)?,
                binding,
                tool,
                fields,
                review_token: None,
                waiting: false,
                allow_host: None,
            })
        };
        let path = match inner.resolve_path(status.session_id) {
            Ok(path) => path,
            Err(error) if error.code() == "not_found" => return detail(Binding::NotFound, None),
            Err(error) => return Err(error),
        };
        let inspection = SessionInspection::inspect(&path)
            .map_err(|error| DesktopError::from_session(&error))?;
        let candidates: Vec<RecordedCandidate<'_>> = inspection
            .entries
            .iter()
            .filter_map(|entry| match &entry.kind {
                TranscriptEntryKind::ToolRequested {
                    call_id,
                    tool,
                    arguments,
                    ..
                } => Some(RecordedCandidate {
                    call_id,
                    tool,
                    arguments,
                }),
                _ => None,
            })
            .collect();
        let review = review_recorded_approval(&inner.data_root, status, &candidates)
            .map_err(|error| DesktopError::from_review(&error))?;
        match review {
            RecordedReview::Recorded(reviewed) => detail(Binding::Recorded, Some(reviewed)),
            RecordedReview::Ambiguous => detail(Binding::Ambiguous, None),
            RecordedReview::NotFound => detail(Binding::NotFound, None),
        }
    }

    /// Approve or deny one pending approval, or approve a web fetch and list
    /// its host.
    ///
    /// Deny needs no token. Approve first redeems the review token against the
    /// approval's current digest, read from the store in the same hold as the
    /// decision. The token is consumed by every attempt, so a refused approve
    /// needs a fresh `approval_detail`. A `file_write` approve also needs
    /// `writers_stopped` and calls core's acknowledgement path; other
    /// operations ignore the field. Core still refuses the wrong combination.
    /// `allow_host` is described at [`Self::approval_allow_host`]; only it
    /// uses `prompt`.
    ///
    /// # Errors
    ///
    /// `not_found`, `not_pending`, `review_expired`, `review_mismatch`,
    /// `writers_stopped_required`, `busy`, or `control` with core's refusal,
    /// and for `allow_host` also the errors listed there.
    pub fn approval_decide(
        &self,
        request: ApprovalDecideRequest,
        prompt: &dyn SettingsPrompt,
    ) -> Result<ApprovalView, DesktopError> {
        let approve = match request.decision {
            Decision::Deny => false,
            Decision::Approve => true,
            Decision::AllowHost => return self.approval_allow_host(&request, prompt),
        };
        let inner = &self.inner;
        let mut store = inner
            .open_control()?
            .ok_or_else(|| DesktopError::not_found("approval"))?;
        let now = now_unix();
        let status = store
            .approval_status(request.id, now)
            .map_err(|error| DesktopError::from_control(&error))?
            .ok_or_else(|| DesktopError::not_found("approval"))?;
        if status.state != ApprovalState::Pending {
            return Err(DesktopError::not_pending());
        }
        let decided = if approve {
            // Only the redeem takes the reviews lock; the store stays open so
            // the record cannot change between the check and the decision. A
            // host the review offered is not used by a plain approve.
            inner.redeem(
                request.id,
                request.review_token.as_deref(),
                &status.request_sha256,
            )?;
            if status.operation == ApprovalOperation::FileWrite {
                if !request.writers_stopped {
                    return Err(DesktopError::writers_stopped_required());
                }
                store.approve_with_writers_stopped(request.id, now)
            } else {
                store.decide_approval(request.id, true, now)
            }
        } else {
            store.decide_approval(request.id, false, now)
        };
        decided.map_err(|error| DesktopError::from_control(&error))?;
        inner.finish_decision(store, request.id, now)
    }

    /// `approval_decide` with `allow_host` (ADR-0110): approve one pending web
    /// fetch and add the exact host core's review found to the workspace's
    /// `web_fetch` allowlist, after a native confirmation that names the host
    /// and the workspace folder.
    ///
    /// The host is the one kept with the review token, which core's review
    /// derived from the request that reproduced the approval's digest; the
    /// webview sends no host. The token is redeemed in the first hold of the
    /// settings store, before the dialog, so a declined confirmation needs a
    /// fresh review. The store is released while the dialog is open. The
    /// second hold checks the record and the offer again, and core appends
    /// the approval and the host together. As for every settings change from
    /// this application, one change runs at a time.
    ///
    /// # Errors
    ///
    /// `settings_change_running`; `not_found`; `not_pending`;
    /// `review_expired` or `review_mismatch` for a missing, spent, or foreign
    /// token, and `review_mismatch` when the settings changed after the
    /// request; `allow_host_unavailable` when the review offered no host;
    /// `web_host_fetch_not_allow`, `web_host_duplicate`, or
    /// `web_host_too_many`; `cancelled`; `busy`; `control`. If the host
    /// cannot be recorded after the approval was, the approval stands and
    /// `control` is returned.
    fn approval_allow_host(
        &self,
        request: &ApprovalDecideRequest,
        prompt: &dyn SettingsPrompt,
    ) -> Result<ApprovalView, DesktopError> {
        let inner = &self.inner;
        let _guard = ChangeGuard::take(&inner.settings_change)?;
        let (host, confirmation) = {
            let store = inner
                .open_control()?
                .ok_or_else(|| DesktopError::not_found("approval"))?;
            let status = pending_status(&store, request.id, now_unix())?;
            let host = inner
                .redeem(
                    request.id,
                    request.review_token.as_deref(),
                    &status.request_sha256,
                )?
                .ok_or_else(DesktopError::allow_host_unavailable)?;
            check_host_offer(&store, &status, &host)?;
            // A worktree workspace's hosts are its parent's, so the
            // confirmation names the parent and how many worktrees share
            // them (ADR-0164).
            let owner = store.settings_owner(status.workspace_id);
            let folder = folder_of_directory(
                store
                    .workspace(owner)
                    .and_then(WorkspaceRegistration::directory_path),
            );
            let sharing = store
                .worktrees()
                .filter(|worktree| worktree.parent_id() == owner)
                .count();
            let confirmation = allow_host_confirmation(&folder, sharing, host.pattern());
            (host, confirmation)
        };
        confirm(prompt, &confirmation)?;
        let mut store = inner
            .open_control()?
            .ok_or_else(|| DesktopError::not_found("approval"))?;
        let now = now_unix();
        let status = pending_status(&store, request.id, now)?;
        check_host_offer(&store, &status, &host)?;
        store
            .approve_and_allow_web_host(&host, now)
            .map_err(|error| DesktopError::from_control(&error))?;
        inner.finish_decision(store, request.id, now)
    }
}

/// The status of a pending approval, or the error a decision returns.
fn pending_status(
    store: &ControlStore,
    id: Uuid,
    now: u64,
) -> Result<ApprovalStatus, DesktopError> {
    let status = store
        .approval_status(id, now)
        .map_err(|error| DesktopError::from_control(&error))?
        .ok_or_else(|| DesktopError::not_found("approval"))?;
    if status.state == ApprovalState::Pending {
        Ok(status)
    } else {
        Err(DesktopError::not_pending())
    }
}

/// Check that Allow host still applies, before the dialog and again before
/// the change. A settings change since the request makes the review out of
/// date, so it is `review_mismatch` and the window reviews again. Core
/// repeats every check when it appends.
fn check_host_offer(
    store: &ControlStore,
    status: &ApprovalStatus,
    host: &ReviewedHost,
) -> Result<(), DesktopError> {
    if store.revision() != status.settings_revision {
        return Err(DesktopError::review_mismatch());
    }
    match store.allow_host_refusal(status.workspace_id, host.pattern()) {
        Some(refusal) => Err(DesktopError::from_control(&ControlError::WebHost(refusal))),
        None => Ok(()),
    }
}

/// The wire view of core's Allow host offer, and the host to keep with the
/// review token when it is offered.
fn allow_host_view(
    offer: Option<Result<ReviewedHost, WebHostRefusal>>,
) -> (Option<AllowHostView>, Option<ReviewedHost>) {
    match offer {
        None => (None, None),
        Some(Ok(host)) => {
            let view = AllowHostView::Offered {
                host: display_safe_line(host.pattern().as_str()),
            };
            (Some(view), Some(host))
        }
        Some(Err(WebHostRefusal::FetchNotAllow)) => (Some(AllowHostView::NotAllow), None),
        Some(Err(WebHostRefusal::TooMany)) => (Some(AllowHostView::Full), None),
        Some(Err(_)) => (Some(AllowHostView::Unavailable), None),
    }
}

/// The native confirmation for Allow host. It names the exact host and the
/// workspace folder that owns the list, says how many session worktrees
/// share that list, and says that a listed host covers every URL on it.
fn allow_host_confirmation(
    workspace_folder: &str,
    worktrees: usize,
    host: &WebHostPattern,
) -> Confirmation {
    let host = display_safe_line(host.as_str());
    let shared = match worktrees {
        0 => String::new(),
        1 => "\n\nThe list is shared with the workspace's 1 session worktree.".to_owned(),
        count => format!("\n\nThe list is shared with the workspace's {count} session worktrees."),
    };
    Confirmation {
        title: "Allow a web host",
        message: format!(
            "Approve this fetch and add the host {host} to the allowed web hosts of the workspace\n{workspace_folder}?{shared}\n\nWhile web fetch is allow, the model's later fetches from {host} run without asking you, whatever their path or query. Its subdomains are not included. Other pending approvals go out of date, because the settings change.\n\nRemove the host in Settings to be asked again."
        ),
    }
}

impl Inner {
    /// Cache and return how many of `statuses` are pending.
    fn note_pending(&self, statuses: &[ApprovalStatus]) -> u64 {
        let pending = statuses
            .iter()
            .filter(|status| status.state == ApprovalState::Pending)
            .count();
        let pending = u64::try_from(pending).unwrap_or(u64::MAX);
        self.pending_cache.store(pending, Ordering::Relaxed);
        pending
    }

    /// The status of one approval; the store is released before returning.
    fn status_of_approval(&self, id: Uuid) -> Result<ApprovalStatus, DesktopError> {
        let store = self
            .open_control()?
            .ok_or_else(|| DesktopError::not_found("approval"))?;
        let status = store.approval_status(id, now_unix());
        drop(store);
        status
            .map_err(|error| DesktopError::from_control(&error))?
            .ok_or_else(|| DesktopError::not_found("approval"))
    }

    /// Record the pending count after a decision and return the decided view.
    /// The store is released before the index is locked for the view.
    fn finish_decision(
        &self,
        store: ControlStore,
        id: Uuid,
        now: u64,
    ) -> Result<ApprovalView, DesktopError> {
        let updated = store
            .approval_status(id, now)
            .map_err(|error| DesktopError::from_control(&error))?
            .ok_or_else(|| DesktopError::not_found("approval"))?;
        let statuses = store
            .approval_statuses(now)
            .map_err(|error| DesktopError::from_control(&error))?;
        drop(store);
        self.note_pending(&statuses);
        self.view_of(&updated)
    }

    /// Use the review token for an approval. On success, returns the host the
    /// review offered for Allow host, if any.
    fn redeem(
        &self,
        approval: Uuid,
        presented: Option<&str>,
        digest: &str,
    ) -> Result<Option<ReviewedHost>, DesktopError> {
        let outcome = self
            .lock_reviews()?
            .redeem(approval, presented, digest, Instant::now());
        outcome.map_err(|error| match error {
            RedeemError::Expired => DesktopError::review_expired(),
            RedeemError::Mismatch => DesktopError::review_mismatch(),
        })
    }

    fn view_of(&self, status: &ApprovalStatus) -> Result<ApprovalView, DesktopError> {
        let mut views = self.views_of(std::slice::from_ref(status))?;
        views
            .pop()
            .ok_or_else(|| DesktopError::internal("The approval could not be shown."))
    }

    /// Join statuses with session labels from the index, which is locked once.
    ///
    /// A label the index cannot supply is `null`: it is cosmetic, and the
    /// record itself comes from the settings store.
    fn views_of(&self, statuses: &[ApprovalStatus]) -> Result<Vec<ApprovalView>, DesktopError> {
        let labels: HashMap<Uuid, (String, String)> = self.with_index(|state| {
            let mut labels = HashMap::new();
            for status in statuses {
                if labels.contains_key(&status.session_id) {
                    continue;
                }
                if let Ok(Some(session)) = state.index.session(status.session_id) {
                    // Only the title is used, so no review mark is needed.
                    let title = super::state::summary_of(
                        &session,
                        &HashSet::new(),
                        &super::state::ReviewMarks::none(),
                    )
                    .title;
                    labels.insert(
                        status.session_id,
                        (title, super::state::folder_of(&session)),
                    );
                }
            }
            Ok(labels)
        })?;
        Ok(statuses
            .iter()
            .map(|status| {
                let label = labels.get(&status.session_id);
                ApprovalView {
                    id: status.id,
                    session_id: status.session_id,
                    session_title: label.map(|(title, _)| title.clone()),
                    folder_display: label.map(|(_, folder)| folder.clone()),
                    operation: status.operation.into(),
                    summary: display_safe_line(&status.summary),
                    state: status.state.into(),
                    created_unix: status.created_unix,
                    expires_unix: status.expires_unix,
                    request_sha256: status.request_sha256.clone(),
                    writers_stopped: status.writers_stopped,
                }
            })
            .collect())
    }
}
