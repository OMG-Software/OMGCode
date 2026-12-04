//! `main`-window handlers for pull request reviews (ADR-0144): listing the
//! enabled review skills, starting a review and following its progress,
//! cancelling a start, reading what a review is about, and removing a review.
//!
//! The webview names an address and a skill, never a host, a token, or a path.
//! Rust parses the address against the recorded hosts, sends every request, and
//! writes the review folder. Removing a review is confirmed in a native dialog
//! that Rust shows.

use omgcode_app::desktop::{
    ReviewInfoView, ReviewOperation, ReviewOperationRequest, ReviewProgressView,
    ReviewRemoveResult, ReviewSkillList, ReviewStartRequest, SessionRequest, SessionSetupChoice,
};
use tauri::Webview;
use uuid::Uuid;

use super::{Service, blocking};
use crate::dialogs::NativePrompt;
use crate::error::CommandError;
use crate::policy::{Command, authorize};

/// `main` only. Lists the enabled review skills a start can bind.
///
/// # Errors
///
/// `forbidden_window`, or the service's error.
#[tauri::command(rename_all = "snake_case")]
pub async fn review_skills(
    webview: Webview,
    state: Service<'_>,
) -> Result<ReviewSkillList, CommandError> {
    authorize(Command::ReviewSkills, webview.label())?;
    blocking(&state, |service| service.review_skills()).await
}

/// `main` only. Starts fetching a review on its own thread and answers at
/// once with the operation to follow. No confirmation is shown: the host's
/// token was confirmed for its one origin when the host was added.
///
/// # Errors
///
/// `forbidden_window`, or the service's error (`busy` while two starts run).
#[tauri::command(rename_all = "snake_case")]
pub async fn review_start(
    webview: Webview,
    state: Service<'_>,
    address: String,
    skill: String,
    setup: Option<SessionSetupChoice>,
) -> Result<ReviewOperation, CommandError> {
    authorize(Command::ReviewStart, webview.label())?;
    let request = ReviewStartRequest {
        address,
        skill,
        setup,
    };
    blocking(&state, move |service| service.review_start(request)).await
}

/// `main` only. Where a review start stands.
///
/// # Errors
///
/// `forbidden_window`, or the service's error (`not_found` for an operation it
/// no longer holds).
#[tauri::command(rename_all = "snake_case")]
pub async fn review_progress(
    webview: Webview,
    state: Service<'_>,
    operation_id: Uuid,
) -> Result<ReviewProgressView, CommandError> {
    authorize(Command::ReviewProgress, webview.label())?;
    let request = ReviewOperationRequest { operation_id };
    blocking(&state, move |service| service.review_progress(request)).await
}

/// `main` only. Asks a running start to stop and reports where it stands.
///
/// # Errors
///
/// `forbidden_window`, or the service's error.
#[tauri::command(rename_all = "snake_case")]
pub async fn review_cancel(
    webview: Webview,
    state: Service<'_>,
    operation_id: Uuid,
) -> Result<ReviewProgressView, CommandError> {
    authorize(Command::ReviewCancel, webview.label())?;
    let request = ReviewOperationRequest { operation_id };
    blocking(&state, move |service| service.review_cancel(request)).await
}

/// `main` only. Reads what a review session reviews. Every text in the reply
/// came from a host or a pull request and is untrusted.
///
/// # Errors
///
/// `forbidden_window`, or the service's error (`invalid_request` for a session
/// that is not a review).
#[tauri::command(rename_all = "snake_case")]
pub async fn review_info(
    webview: Webview,
    state: Service<'_>,
    session_id: Uuid,
) -> Result<ReviewInfoView, CommandError> {
    authorize(Command::ReviewInfo, webview.label())?;
    let request = SessionRequest { session_id };
    blocking(&state, move |service| service.review_info(request)).await
}

/// `main` only. Closes a review and deletes its folder, after a native
/// confirmation that Rust shows. The session stays.
///
/// # Errors
///
/// `forbidden_window`, or the service's error (`cancelled` when the operator
/// does not confirm).
#[tauri::command(rename_all = "snake_case")]
pub async fn review_remove(
    webview: Webview,
    state: Service<'_>,
    session_id: Uuid,
) -> Result<ReviewRemoveResult, CommandError> {
    authorize(Command::ReviewRemove, webview.label())?;
    let request = SessionRequest { session_id };
    let prompt = NativePrompt::new(webview.window());
    blocking(&state, move |service| {
        service.review_remove(request, &prompt)
    })
    .await
}
