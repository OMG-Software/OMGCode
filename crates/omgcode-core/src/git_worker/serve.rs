//! The worker side of the protocol (ADR-0133).

use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::AtomicBool;

use crate::git_read::read_repository;

use super::GitWorkerError;
use super::wire::{WireReply, WireRequest};

/// Serve one request: read it from `input`, run the read, write one reply to
/// `output`, and return. This is the whole of the hidden `omgcode git-worker`
/// subcommand.
///
/// The worker reads no environment variable, no control store, and no data
/// root. It touches only the folders the request names, which the host's
/// sandbox has already limited, and it never writes a file.
///
/// A read that fails is still a served request: the error is written as the
/// reply and this returns `Ok`. A request the worker cannot use (too large,
/// malformed, an unsupported version, a byte limit out of range, a folder that
/// is not absolute) gets an error reply when it can be written and returns
/// [`GitWorkerError::Failed`], so the process exits non-zero.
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
    let result = read_repository(
        Path::new(&request.worktree),
        Path::new(&request.boundary),
        &request.read_request(),
        request.max_bytes,
        &AtomicBool::new(false),
    );
    // The reader bounds its text, so an encoding that is still too large is a
    // fault, reported in place of the text.
    match WireReply::of(result).encode(request.max_bytes) {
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
