//! Front-end-neutral application services for OMGCode.
//!
//! The trusted CLI and the desktop shell both call this crate so that they run
//! exactly the same chat turn, session creation, and compaction. The crate
//! grants no authority of its own: every authorization decision (workspace
//! preferences, tool approvals, checkpointed edits, confinement) stays in
//! `omgcode-core`. It does no argument parsing, printing, or process exit, and
//! it reads the process environment only in [`read_lm_token`] (also reached
//! through [`resolve_local_connection`] with [`ConnectionSource::Environment`]), which the caller
//! invokes.
//!
//! The local endpoint and the optional server token come from one source: the command line and
//! the environment, or a selected provider profile (ADR-0048). The token is a credential, read from the environment or
//! from a selected provider profile in protected storage (ADR-0047). It is borrowed per call,
//! used to build a request header and to remove the same text from everything
//! recorded or sent, and never appears in an [`AppError`], a `Debug` string, or
//! serialized output.
#![forbid(unsafe_code)]

mod chat;
mod context;
mod credential_source;
pub mod desktop;
mod error;
mod github_sign_in;
mod model_client;
mod paths;
mod review_close;
mod review_host;
mod secrets;
mod sessions;
mod subscription;
#[cfg(test)]
mod test_support;
mod tool_mode;

pub use chat::{
    ChatClients, ChatHooks, ChatSettings, ChatStreamEvent, ChatTurnInput, ChatTurnOutput,
    DEFAULT_REQUEST_TIMEOUT_SECONDS, DEFAULT_TURN_TIMEOUT_SECONDS, LoadedSkillSummary,
    run_chat_turn, run_chat_turn_with_clients, validate_skill_selection,
};
pub use context::{CompactionMeter, ContextMeter, compact_journal, summary_output_tokens};
pub use credential_source::{
    CLAUDE_CODE_ENDPOINT_PREFIX, ConnectionSource, LmToken, LocalConnection, LocalEndpoint,
    ProfileCheckError, ProfileConnection, TokenSource, check_profile_selectable,
    claude_code_endpoint, profile_selectability, resolve_claude_code, resolve_local_connection,
    resolve_local_endpoint, resolve_profile_connection,
};
pub use error::{AppError, ErrorKind};
pub use github_sign_in::{
    GitHubDeviceFlow, GitHubDotCom, GitHubSignInFailure, GitHubSignedIn, open_verification_page,
    plan_github_sign_in, revoke_page, sign_in_with_github, unrecorded_token_text,
};
pub use model_client::ModelClient;
pub use paths::data_root;
pub use review_close::{
    NoTurns, REMOVAL_INCOMPLETE, ReviewRemoval, ReviewTurns, STOP_WAIT, UnseenTurns, finish_closing,
};
pub use review_host::{ReviewHostRemoved, remove_review_host, remove_review_host_with};
pub use secrets::{StreamRedactor, read_lm_token, redact_known_secret};
pub use sessions::create_session;
pub use subscription::{
    PlanSession, SignInOutcome, SignOutOutcome, list_connection_models, open_system_browser,
    sign_in_with_chatgpt, sign_out_of_chatgpt,
};
pub use tool_mode::{MODEL_TOOLS_SUPPORTED, ToolMode, select, tool_replay_allowed};
