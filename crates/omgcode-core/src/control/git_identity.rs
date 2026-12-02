//! The application's Git commit identity (ADR-0134).
//!
//! One optional name and email that core gives the confined Git worker as both
//! author and committer. It is configuration only and grants nothing: the
//! workspace `git` preference and the turn's own checks decide whether a model
//! call runs. Repository and global Git configuration are never read for it.

use serde::{Deserialize, Serialize};

use super::{Action, ControlError, ControlSnapshot, ControlStore};

/// The longest name, in characters.
pub const MAX_GIT_IDENTITY_NAME_CHARS: usize = 128;
/// The shortest email, in characters.
pub const MIN_GIT_IDENTITY_EMAIL_CHARS: usize = 3;
/// The longest email, in characters.
pub const MAX_GIT_IDENTITY_EMAIL_CHARS: usize = 254;

/// A validated commit name and email.
///
/// The fields are private so that every value passed the checks of
/// [`GitIdentity::new`], including the values replayed from the journal.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct GitIdentity {
    name: String,
    email: String,
}

impl GitIdentity {
    /// Check a name and email and keep them exactly as typed.
    ///
    /// The name has 1 to 128 characters and the email 3 to 254. Neither
    /// contains `<`, `>`, or a control character, and neither starts or ends
    /// with whitespace or with U+FEFF (the byte order mark, which Rust does not
    /// count as whitespace and a browser does); nothing is trimmed.
    ///
    /// # Errors
    ///
    /// `GitIdentity` with a fixed reason for the first rule that fails.
    pub fn new(name: &str, email: &str) -> Result<Self, ControlError> {
        check_text(
            name,
            1..=MAX_GIT_IDENTITY_NAME_CHARS,
            "the name must have 1 to 128 characters",
        )?;
        check_text(
            email,
            MIN_GIT_IDENTITY_EMAIL_CHARS..=MAX_GIT_IDENTITY_EMAIL_CHARS,
            "the email must have 3 to 254 characters",
        )?;
        Ok(Self {
            name: name.to_owned(),
            email: email.to_owned(),
        })
    }

    /// The author and committer name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The author and committer email.
    pub fn email(&self) -> &str {
        &self.email
    }
}

/// Deserializing applies the checks of [`GitIdentity::new`], so a value read
/// from a worker request is as checked as one read from the control store.
impl<'de> Deserialize<'de> for GitIdentity {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Raw {
            name: String,
            email: String,
        }
        let raw = Raw::deserialize(deserializer)?;
        Self::new(&raw.name, &raw.email).map_err(serde::de::Error::custom)
    }
}

fn check_text(
    text: &str,
    length: std::ops::RangeInclusive<usize>,
    length_reason: &'static str,
) -> Result<(), ControlError> {
    if !length.contains(&text.chars().count()) {
        return Err(ControlError::GitIdentity(length_reason));
    }
    if text.chars().any(|c| c == '<' || c == '>' || c.is_control()) {
        return Err(ControlError::GitIdentity(
            "the name and email must not contain `<`, `>`, or a control character",
        ));
    }
    let blank = |c: char| c.is_whitespace() || c == '\u{FEFF}';
    if text.starts_with(blank) || text.ends_with(blank) {
        return Err(ControlError::GitIdentity(
            "the name and email must not start or end with whitespace or U+FEFF",
        ));
    }
    Ok(())
}

impl ControlStore {
    /// The recorded commit identity, if the operator set one.
    pub fn git_identity(&self) -> Option<GitIdentity> {
        self.snapshot.git_identity.clone()
    }

    /// Record the commit identity, replacing any earlier one. This advances
    /// the settings revision and needs no confirmation: it grants nothing.
    ///
    /// # Errors
    ///
    /// `Conflict` for a stale revision, `GitIdentity` for a value that fails
    /// [`GitIdentity::new`], and the append errors.
    pub fn set_git_identity(
        &mut self,
        name: &str,
        email: &str,
        expected_revision: u64,
    ) -> Result<(), ControlError> {
        self.check_revision(expected_revision)?;
        GitIdentity::new(name, email)?;
        self.append(
            Action::GitIdentitySet {
                name: name.to_owned(),
                email: email.to_owned(),
            },
            self.next_revision()?,
        )
    }

    /// Remove the recorded commit identity. This advances the settings
    /// revision.
    ///
    /// # Errors
    ///
    /// `Conflict` for a stale revision, `GitIdentity` when none is recorded,
    /// and the append errors.
    pub fn clear_git_identity(&mut self, expected_revision: u64) -> Result<(), ControlError> {
        self.check_revision(expected_revision)?;
        if self.snapshot.git_identity.is_none() {
            return Err(ControlError::GitIdentity("no commit identity is recorded"));
        }
        self.append(Action::GitIdentityCleared, self.next_revision()?)
    }
}

/// Replay one identity action. Replay applies the same checks as the setter.
pub(super) fn apply(state: &mut ControlSnapshot, action: &Action) -> Result<(), ControlError> {
    match action {
        Action::GitIdentitySet { name, email } => {
            let identity = GitIdentity::new(name, email)
                .map_err(|_| ControlError::Invalid("invalid Git commit identity"))?;
            state.git_identity = Some(identity);
        }
        Action::GitIdentityCleared if state.git_identity.is_none() => {
            return Err(ControlError::Invalid(
                "clearing a Git commit identity that is not recorded",
            ));
        }
        Action::GitIdentityCleared => state.git_identity = None,
        _ => {}
    }
    Ok(())
}
