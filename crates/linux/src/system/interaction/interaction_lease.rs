use std::os::fd::RawFd;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use agent_desktop_core::{
    AdapterError, Deadline, ErrorCode, INTERACTION_LEASE_FD_ENV, InteractionLease,
    acquire_unix_interaction_lease, adopt_inherited_unix_interaction_lease,
};

const INVALID_FD: &str = "Inherited interaction lease FD must be a nonnegative integer";
const LOGIND_SEATS: &str = "/run/systemd/seats";
const RUN_USER: &str = "/run/user";
const FALLBACK_ROOT: &str = "/tmp";

#[derive(Debug, PartialEq, Eq)]
enum LockRoot {
    UserRuntime(PathBuf),
    SharedTmp,
    MissingSession(PathBuf),
    InvalidRuntime(String),
}

pub(crate) fn acquire(deadline: Deadline) -> Result<InteractionLease, AdapterError> {
    let root = lock_root()?;
    let Some(raw) = std::env::var_os(INTERACTION_LEASE_FD_ENV) else {
        return acquire_unix_interaction_lease(deadline, &root);
    };
    let raw = raw.into_string().map_err(|_| {
        AdapterError::new(
            ErrorCode::InvalidArgs,
            "Inherited interaction lease FD must be valid UTF-8",
        )
    })?;
    let fd = parse_fd(&raw)?;
    adopt_inherited_unix_interaction_lease(fd, deadline, &root)
}

/// Resolves the lock root from `/run/user/<uid>` and logind's `/run/systemd/seats`.
/// Refuses on a logind host without a user runtime directory instead of falling
/// back to `/tmp`, so processes of one user never lock different files.
pub(crate) fn lock_root() -> Result<PathBuf, AdapterError> {
    let uid = unsafe { libc::geteuid() };
    match resolve_lock_root(Path::new(LOGIND_SEATS), Path::new(RUN_USER), uid) {
        LockRoot::UserRuntime(path) => Ok(path),
        LockRoot::SharedTmp => Ok(PathBuf::from(FALLBACK_ROOT)),
        LockRoot::MissingSession(path) => Err(AdapterError::new(
            ErrorCode::Internal,
            format!("User runtime directory {} does not exist", path.display()),
        )
        .with_suggestion(
            "Log in to a desktop session and retry; logind creates the runtime directory at login.",
        )
        .unsent()),
        LockRoot::InvalidRuntime(detail) => {
            Err(AdapterError::new(ErrorCode::Internal, detail).unsent())
        }
    }
}

fn resolve_lock_root(seats: &Path, run_user: &Path, uid: u32) -> LockRoot {
    let session = run_user.join(uid.to_string());
    match std::fs::symlink_metadata(&session) {
        Ok(meta)
            if meta.is_dir() && meta.uid() == uid && meta.permissions().mode() & 0o077 == 0 =>
        {
            LockRoot::UserRuntime(session)
        }
        Ok(_) => LockRoot::InvalidRuntime(format!(
            "User runtime path {} is not a private user-owned directory",
            session.display()
        )),
        Err(err) if err.kind() != std::io::ErrorKind::NotFound => {
            LockRoot::InvalidRuntime(format!("Could not inspect {}: {err}", session.display()))
        }
        Err(_) => match std::fs::symlink_metadata(seats) {
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => LockRoot::SharedTmp,
            Ok(meta) if meta.is_dir() => LockRoot::MissingSession(session),
            Ok(_) => LockRoot::InvalidRuntime(format!(
                "Logind marker {} is not a directory",
                seats.display()
            )),
            Err(err) => {
                LockRoot::InvalidRuntime(format!("Could not inspect {}: {err}", seats.display()))
            }
        },
    }
}

fn parse_fd(raw: &str) -> Result<RawFd, AdapterError> {
    match raw.parse::<RawFd>() {
        Ok(fd) if fd >= 0 => Ok(fd),
        _ => Err(AdapterError::new(ErrorCode::InvalidArgs, INVALID_FD)),
    }
}

#[cfg(test)]
#[path = "interaction_lease_tests.rs"]
mod tests;
