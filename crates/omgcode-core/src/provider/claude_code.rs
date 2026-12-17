//! Pure building blocks for driving the official Claude Code CLI.
//!
//! Claude Code runs its own model loop as a child process
//! (`claude -p --output-format stream-json --verbose --include-partial-messages`)
//! and calls OMGCode's tools through an MCP server on stdio. Everything the
//! process writes is untrusted data, and neither module performs I/O beyond
//! the reader it is handed:
//!
//! - [`stream`] splits the process's standard output into bounded lines,
//!   parses each line into a typed event, and checks that the session was
//!   launched without built-in tools, plugins, skills, or API-key billing.
//! - [`mcp`] is the I/O-free state machine of the MCP server (JSON-RPC 2.0,
//!   one message per line) that forwards every tool call to the caller.
//!
//! The shapes were observed with Claude Code 2.1.325 on 2026-11-28. A shape
//! this code does not recognise is ignored only where documented; a known
//! message with the wrong shape is an error. Nothing here grants authority.

use std::fmt;

pub mod history;
pub mod launch;
pub mod mcp;
pub mod model;
pub mod stream;
mod watch;

pub use launch::{
    CLAUDE_CODE_EFFORTS, ClaudeCodeClient, ClaudeCodeConfig, RELAY_NONCE_VARIABLE,
    RELAY_SUBCOMMAND, relay,
};
pub use model::ClaudeCodeModel;

/// Why a Claude Code run failed (ADR-0109). No text from the process is
/// kept, except the short identifier a lockdown failure may name (ADR-0166):
/// its output is untrusted.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ClaudeCodeFailure {
    /// The process reported that its sign-in failed or is missing.
    NotSignedIn,
    /// The process offered a tool, MCP server, plugin, skill, slash command,
    /// or API-key source OMGCode did not choose, or named another tool.
    Lockdown(LockdownFailure),
    /// The process's output or MCP traffic did not have the supported shape.
    Protocol,
    /// The process could not start, ended, failed, or timed out before its
    /// result.
    Failed,
    /// A recorded settings change revoked a grant of the connection or
    /// removed it while the turn ran, or the settings could not be checked;
    /// the process was ended.
    Withdrawn,
    /// The turn records of every connection are full, so the turn started
    /// no process.
    TurnRecordsFull,
}

impl ClaudeCodeFailure {
    /// The stable failure code.
    pub const fn code(self) -> &'static str {
        match self {
            Self::NotSignedIn => "claude_code_not_signed_in",
            Self::Lockdown(_) => "claude_code_lockdown",
            Self::Protocol => "claude_code_protocol",
            Self::Failed => "claude_code_failed",
            Self::Withdrawn => "claude_code_withdrawn",
            Self::TurnRecordsFull => "claude_code_turn_records_full",
        }
    }

    /// A fixed description for people.
    pub const fn description(self) -> &'static str {
        match self {
            Self::NotSignedIn => {
                "Claude Code is not signed in for this connection; run `claude auth login` with CLAUDE_CONFIG_DIR set to the connection's sign-in folder"
            }
            Self::Lockdown(_) => {
                "Claude Code started with a tool, MCP server, plugin, skill, slash command, or API-key source OMGCode did not choose, or named another tool; the process was ended"
            }
            Self::Protocol => {
                "Claude Code sent output or MCP traffic OMGCode could not accept; the process was ended"
            }
            Self::Failed => {
                "the Claude Code process could not start, or failed, exited, or timed out before its result"
            }
            Self::Withdrawn => {
                "the settings revoked a grant of this Claude Code connection or removed it during the turn, or could not be checked; the process was ended"
            }
            Self::TurnRecordsFull => {
                "the Claude Code turn records are full, so no process was started; for each connection, check that no `claude` process of it remains, including its MCP relays and their descendants, then run `workspace claude-code-acknowledge <profile id>`; keep a connection's records while that cannot be confirmed"
            }
        }
    }
}

/// The fixed description, and for a lockdown failure the check that failed
/// and the name it reported, when that name is a short identifier.
impl fmt::Display for ClaudeCodeFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.description())?;
        if let Self::Lockdown(lockdown) = self {
            write!(formatter, ". Failed check: {}", lockdown.rule.description())?;
            if let Some(name) = &lockdown.name {
                write!(formatter, ": {}", name.as_str())?;
            }
        }
        Ok(())
    }
}

/// The lockdown check a Claude Code run failed (ADR-0166).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LockdownFailure {
    /// The rule that failed.
    pub rule: LockdownRule,
    /// The tool, server, plugin, skill, command, status, source, or count the
    /// init report gave, when it is a short identifier. A name the model
    /// chose is never kept.
    pub name: Option<ReportedName>,
}

impl LockdownFailure {
    /// A failure of `rule` that names nothing.
    pub const fn unnamed(rule: LockdownRule) -> Self {
        Self { rule, name: None }
    }

    /// A failure of `rule` that names `name` if it is a short identifier.
    pub fn named(rule: LockdownRule, name: &str) -> Self {
        Self {
            rule,
            name: ReportedName::new(name),
        }
    }
}

/// The lockdown rules (ADR-0109).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LockdownRule {
    /// The init report offered a tool OMGCode did not offer, such as a
    /// built-in.
    UnexpectedTool,
    /// The init report lacked a tool OMGCode offered.
    MissingTool,
    /// The init report's tool list repeated a name.
    DuplicateTool,
    /// The init report had another number of MCP servers than expected.
    McpServerCount,
    /// The one MCP server had another name.
    McpServerName,
    /// The one MCP server was not `connected`.
    McpServerStatus,
    /// A plugin was loaded.
    Plugin,
    /// A skill was loaded.
    Skill,
    /// A slash command was available.
    SlashCommand,
    /// The API-key source was not `none`.
    ApiKeySource,
    /// The model called a tool that was not offered, in a tool block or an
    /// MCP call.
    UnofferedCall,
}

impl LockdownRule {
    /// A fixed description for people.
    pub const fn description(self) -> &'static str {
        match self {
            Self::UnexpectedTool => "a tool OMGCode did not offer is available",
            Self::MissingTool => "a tool OMGCode offered is missing",
            Self::DuplicateTool => "the tool list repeats a name",
            Self::McpServerCount => "an unexpected number of MCP servers was reported",
            Self::McpServerName => "the MCP server has another name",
            Self::McpServerStatus => "the MCP server is not connected",
            Self::Plugin => "a plugin is loaded",
            Self::Skill => "a skill is loaded",
            Self::SlashCommand => "a slash command is available",
            Self::ApiKeySource => "an API-key source is in use",
            Self::UnofferedCall => "the model called a tool that was not offered",
        }
    }
}

/// The longest name a lockdown failure keeps.
pub const MAX_REPORTED_NAME_BYTES: usize = 64;

/// A name from Claude Code's init report: 1 to
/// [`MAX_REPORTED_NAME_BYTES`] bytes of ASCII letters, digits, `-`, `_`,
/// `.`, `@`, and `:`. Anything else is not kept, so the name cannot carry
/// markup, control characters, spaces, or a sentence.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct ReportedName {
    bytes: [u8; MAX_REPORTED_NAME_BYTES],
    len: u8,
}

impl ReportedName {
    /// The name, or `None` when `text` is empty, too long, or has another
    /// character.
    pub fn new(text: &str) -> Option<Self> {
        let allowed = |byte: &u8| byte.is_ascii_alphanumeric() || b"-_.@:".contains(byte);
        if text.is_empty() || !text.bytes().all(|byte| allowed(&byte)) {
            return None;
        }
        let len = u8::try_from(text.len())
            .ok()
            .filter(|len| usize::from(*len) <= MAX_REPORTED_NAME_BYTES)?;
        let mut bytes = [0_u8; MAX_REPORTED_NAME_BYTES];
        bytes
            .get_mut(..text.len())?
            .copy_from_slice(text.as_bytes());
        Some(Self { bytes, len })
    }

    /// The name.
    pub fn as_str(&self) -> &str {
        self.bytes
            .get(..usize::from(self.len))
            .and_then(|bytes| std::str::from_utf8(bytes).ok())
            .unwrap_or_default()
    }
}

impl fmt::Debug for ReportedName {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.as_str(), formatter)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ClaudeCodeFailure, LockdownFailure, LockdownRule, MAX_REPORTED_NAME_BYTES, ReportedName,
    };

    #[test]
    fn a_reported_name_keeps_only_a_short_identifier() {
        for name in ["cc-plugin-verbs", "mcp__omgcode__read", "a@b.c:d", "2"] {
            assert_eq!(
                ReportedName::new(name).map(|kept| kept.as_str().to_owned()),
                Some(name.into())
            );
        }
        let longest = "a".repeat(MAX_REPORTED_NAME_BYTES);
        assert!(ReportedName::new(&longest).is_some());
        for name in [
            String::new(),
            "a".repeat(MAX_REPORTED_NAME_BYTES + 1),
            "two words".into(),
            "line\nbreak".into(),
            "<b>".into(),
            "path/name".into(),
            "caf\u{e9}".into(),
        ] {
            assert_eq!(ReportedName::new(&name), None, "{name:?}");
        }
    }

    #[test]
    fn a_lockdown_failure_names_its_check_and_a_short_name() {
        let failure = ClaudeCodeFailure::Lockdown(LockdownFailure::named(
            LockdownRule::Plugin,
            "cc-plugin-verbs",
        ));
        assert_eq!(failure.code(), "claude_code_lockdown");
        assert_eq!(
            failure.to_string(),
            format!(
                "{}. Failed check: a plugin is loaded: cc-plugin-verbs",
                failure.description()
            )
        );
        let unnamed = ClaudeCodeFailure::Lockdown(LockdownFailure::named(
            LockdownRule::ApiKeySource,
            "not an identifier",
        ));
        assert_eq!(
            unnamed.to_string(),
            format!(
                "{}. Failed check: an API-key source is in use",
                unnamed.description()
            )
        );
        assert_eq!(
            ClaudeCodeFailure::Protocol.to_string(),
            ClaudeCodeFailure::Protocol.description()
        );
    }
}
