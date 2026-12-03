//! The review skill a session binds when it is created (ADR-0142).
//!
//! `session.started` records the binding: the skill's registry identifier,
//! its name, and the SHA-256 of the `SKILL.md` that was verified when the
//! session was created. The record is descriptive metadata. It grants
//! nothing and loads nothing by itself: each turn looks the skill up in the
//! current registry, which must still hold the same review skill, enabled,
//! with the same identifier and digest, or the turn ends with
//! `skill_withdrawn`. A session cannot bind another skill later.

use serde::{Deserialize, Serialize};
use uuid::{Uuid, Version};

use super::SessionError;
use crate::skills::SkillName;

const DIGEST_HEX_CHARS: usize = 64;

/// The review skill bound to a session. Construct one with
/// [`ReviewSkillBinding::new`]; a recorded one is validated when the journal
/// is opened.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewSkillBinding {
    skill_id: Uuid,
    name: SkillName,
    skill_md_sha256: String,
}

impl ReviewSkillBinding {
    /// Bind the skill with this registry identifier, name, and `SKILL.md`
    /// digest. The caller takes all three from a registry record and a
    /// verified load; see `ControlStore::review_skill_binding`.
    ///
    /// # Errors
    ///
    /// [`SessionError::InvalidValue`] when the identifier is not a version 4
    /// UUID or the digest is not 64 lowercase hexadecimal characters.
    pub fn new(
        skill_id: Uuid,
        name: SkillName,
        skill_md_sha256: String,
    ) -> Result<Self, SessionError> {
        let binding = Self {
            skill_id,
            name,
            skill_md_sha256,
        };
        binding.validate().map_err(SessionError::InvalidValue)?;
        Ok(binding)
    }

    /// The registry identifier of the bound package.
    #[must_use]
    pub const fn skill_id(&self) -> Uuid {
        self.skill_id
    }

    /// The bound skill's registered name.
    #[must_use]
    pub const fn name(&self) -> &SkillName {
        &self.name
    }

    /// The lowercase SHA-256 of the `SKILL.md` verified at binding.
    #[must_use]
    pub fn skill_md_sha256(&self) -> &str {
        &self.skill_md_sha256
    }

    /// Check the fields a hand-edited journal could change. The name was
    /// already checked when it was decoded.
    pub(super) fn validate(&self) -> Result<(), &'static str> {
        if self.skill_id.is_nil() || self.skill_id.get_version() != Some(Version::Random) {
            return Err("review skill identifier must be a version 4 UUID");
        }
        if self.skill_md_sha256.len() != DIGEST_HEX_CHARS
            || !self
                .skill_md_sha256
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        {
            return Err("review skill digest must be 64 lowercase hexadecimal characters");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name() -> SkillName {
        SkillName::new("pull-request-review").expect("name")
    }

    #[test]
    fn given_valid_fields_when_bound_then_they_are_kept() {
        let id = Uuid::new_v4();
        let binding = ReviewSkillBinding::new(id, name(), "a".repeat(64)).expect("binding");
        assert_eq!(binding.skill_id(), id);
        assert_eq!(binding.name(), &name());
        assert_eq!(binding.skill_md_sha256(), "a".repeat(64));
    }

    #[test]
    fn given_a_bad_identifier_or_digest_when_bound_then_it_is_refused() {
        for (id, digest) in [
            (Uuid::nil(), "a".repeat(64)),
            (Uuid::from_u128(1), "a".repeat(64)),
            (Uuid::new_v4(), "A".repeat(64)),
            (Uuid::new_v4(), "a".repeat(63)),
            (Uuid::new_v4(), "g".repeat(64)),
        ] {
            assert!(matches!(
                ReviewSkillBinding::new(id, name(), digest),
                Err(SessionError::InvalidValue(_))
            ));
        }
    }

    #[test]
    fn given_an_unknown_field_or_bad_name_when_decoded_then_it_is_refused() {
        let id = Uuid::new_v4();
        let digest = "b".repeat(64);
        let good = serde_json::json!({
            "skill_id": id, "name": "pull-request-review", "skill_md_sha256": digest
        });
        let decoded: ReviewSkillBinding = serde_json::from_value(good).expect("decoded");
        assert!(decoded.validate().is_ok());
        let extra = serde_json::json!({
            "skill_id": id, "name": "pull-request-review", "skill_md_sha256": digest,
            "purpose": "review"
        });
        assert!(serde_json::from_value::<ReviewSkillBinding>(extra).is_err());
        let bad_name = serde_json::json!({
            "skill_id": id, "name": "Bad Name", "skill_md_sha256": digest
        });
        assert!(serde_json::from_value::<ReviewSkillBinding>(bad_name).is_err());
    }
}
