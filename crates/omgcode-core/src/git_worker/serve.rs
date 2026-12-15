//! The worker side of the protocol (ADR-0133, ADR-0134).

use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::AtomicBool;

use crate::git_read::read_repository_in;
use crate::git_write::{self, WorktreeAddRequest, WorktreeRemoveRequest};

use super::GitWorkerError;
use super::wire::{WireAction, WireReply, WireRequest};

/// Serve one request: read it from `input`, run the read or the write, write
/// one reply to `output`, and return. This is the whole of the hidden
/// `omgcode git-worker` subcommand.
///
/// The worker reads no environment variable, no control store, and no data
/// root. It touches only the folders the request names, which the host's
/// sandbox has already limited. A read never writes a file. A write changes
/// only the repository's own files (the index, objects, and references)
/// through `gix`, and starts no program.
///
/// A read or write that fails is still a served request: the error is written
/// as the reply and this returns `Ok`. A request the worker cannot use (too
/// large, malformed, an unsupported version, a byte limit out of range, a
/// folder that is not absolute) gets an error reply when it can be written and
/// returns [`GitWorkerError::Failed`], so the process exits non-zero.
///
/// # Errors
///
/// [`GitWorkerError::Failed`] for an unusable request or an output that
/// cannot be written.
pub fn serve(input: impl Read, mut output: impl Write) -> Result<(), GitWorkerError> {
    let request = match WireRequest::read(input) {
        Ok(request) => request,
        Err(reason) => return refuse(&mut output, reason),
    };
    if let Err(reason) = request.check() {
        return refuse(&mut output, reason);
    }
    let worktree = Path::new(&request.worktree);
    let boundary = Path::new(&request.boundary);
    let common = request.common.as_deref().map(Path::new);
    let reply = match &request.action {
        WireAction::Read(_) => {
            let Some(read) = request.read_request() else {
                return refuse(&mut output, "the request is malformed");
            };
            WireReply::of(read_repository_in(
                worktree,
                boundary,
                common,
                &read,
                request.max_bytes,
                &AtomicBool::new(false),
            ))
        }
        WireAction::Prepare(write) => {
            WireReply::of_prepare(git_write::prepare_in(worktree, boundary, common, write))
        }
        WireAction::Apply(apply) => WireReply::of_apply(git_write::apply_in(
            worktree,
            boundary,
            common,
            &apply.request,
            &apply.expectations,
            apply.identity.as_ref(),
        )),
        WireAction::WorktreeAdd(add) => WireReply::of_worktree_add(git_write::add_worktree(
            worktree,
            &WorktreeAddRequest {
                branch: add.branch.clone(),
                destination: add.destination.clone().into(),
            },
            add.identity.as_ref(),
            &AtomicBool::new(false),
        )),
        WireAction::WorktreeRemove(remove) => {
            WireReply::of_worktree_remove(git_write::remove_worktree(
                worktree,
                &WorktreeRemoveRequest {
                    worktree: remove.worktree.clone().into(),
                    delete_branch: remove.delete_branch.clone(),
                },
                remove.identity.as_ref(),
            ))
        }
    };
    // The reader bounds its text, so an encoding that is still too large is a
    // fault, reported in place of the text.
    match reply.encode(request.max_bytes) {
        Ok(bytes) => write_all(&mut output, &bytes),
        Err(error) => {
            let _ = write_reply(&mut output, &WireReply::refused("the reply is too large"));
            Err(error)
        }
    }
}

fn refuse(output: &mut impl Write, reason: &'static str) -> Result<(), GitWorkerError> {
    // The reply is best effort: the exit status already reports the failure.
    let _ = write_reply(output, &WireReply::refused(reason));
    Err(GitWorkerError::Failed(reason))
}

fn write_reply(output: &mut impl Write, reply: &WireReply) -> Result<(), GitWorkerError> {
    let bytes = reply.encode(1)?;
    write_all(output, &bytes)
}

fn write_all(output: &mut impl Write, bytes: &[u8]) -> Result<(), GitWorkerError> {
    output
        .write_all(bytes)
        .and_then(|()| output.flush())
        .map_err(|_| GitWorkerError::Failed("the reply cannot be written"))
}
