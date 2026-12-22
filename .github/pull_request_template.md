## Summary

<!-- One or two sentences. -->

## What changed

## Why it changed

## Tests

### Updated

### New

<!-- For documentation-only changes, say that application tests were not
applicable and list the documentation checks that actually ran. -->

## Security baseline

<!-- Follow "Security baseline gate" in AGENTS.md and fill in its report. If
the change affects no ID, say why. A pull request that leaves this empty is
sent back. -->

```text
Security baseline: PASS | BLOCKED | INCOMPLETE
DASA affected:
LOCAL affected:
Checks run:
Not verified:
Existing gaps:
```

- [ ] I raised this pull request and checked the full change against
      `docs/security/baseline.md` before opening it. No PASS became FAIL or
      UNKNOWN, unless an accepted exception already on `main` covers it, no
      FAIL got worse, and no named evidence, test, or CI check was weakened. The baseline is updated in this pull request where
      evidence moved, a status changed, or a new surface needs a row.
