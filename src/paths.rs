use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use thiserror::Error;

/// Directories that must never be used (or nested under) as a download base.
const BLOCKED_BASES: &[&str] = &[
    "/usr",
    "/bin",
    "/sbin",
    "/etc",
    "/boot",
    "/dev",
    "/proc",
    "/sys",
    "/lib",
    "/lib32",
    "/lib64",
    "/System",
    "/Applications",
    "/Library",
];

#[derive(Debug, Error)]
pub enum PathError {
    #[error("download base {0} is a core system directory and cannot be used")]
    BlockedBase(PathBuf),
    #[error("download base {path} is not usable: {source}")]
    BaseIo {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("download base {0} is not a directory")]
    BaseNotDirectory(PathBuf),
    #[error(
        "invalid folder name {0:?}: use a single folder name (letters, digits, spaces, '.', '_', '-'), not a path"
    )]
    InvalidName(String),
    #[error("folder {0} is a symlink that points outside the download base")]
    SymlinkEscape(PathBuf),
    #[error("folder {0} exists but is not a directory")]
    NotDirectory(PathBuf),
    #[error("cannot inspect {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

/// Resolve the configured base once, reject system locations and non-directories.
pub fn resolve_base(path: &Path) -> Result<PathBuf, PathError> {
    let canonical = fs::canonicalize(path).map_err(|source| PathError::BaseIo {
        path: path.to_path_buf(),
        source,
    })?;

    if canonical == Path::new("/")
        || BLOCKED_BASES
            .iter()
            .any(|blocked| canonical.starts_with(blocked))
    {
        return Err(PathError::BlockedBase(canonical));
    }

    if !fs::metadata(&canonical)
        .map_err(|source| PathError::BaseIo {
            path: canonical.clone(),
            source,
        })?
        .is_dir()
    {
        return Err(PathError::BaseNotDirectory(canonical));
    }

    Ok(canonical)
}

/// Turn a user-provided folder name into an absolute path strictly below `base`.
///
/// The name is deliberately limited to a single path component. Existing paths are
/// canonicalized so a symlink cannot escape the base directory.
pub fn resolve_subdir(base: &Path, name: &str) -> Result<PathBuf, PathError> {
    validate_folder_name(name)?;

    let target = base.join(name);

    match fs::symlink_metadata(&target) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            let canonical = fs::canonicalize(&target).map_err(|source| PathError::Io {
                path: target.clone(),
                source,
            })?;
            if !canonical.starts_with(base) {
                return Err(PathError::SymlinkEscape(target));
            }
            if !fs::metadata(&canonical)
                .map_err(|source| PathError::Io {
                    path: canonical.clone(),
                    source,
                })?
                .is_dir()
            {
                return Err(PathError::NotDirectory(target));
            }
            Ok(canonical)
        }
        Ok(metadata) => {
            if !metadata.is_dir() {
                return Err(PathError::NotDirectory(target));
            }
            let canonical = fs::canonicalize(&target).map_err(|source| PathError::Io {
                path: target.clone(),
                source,
            })?;
            if !canonical.starts_with(base) {
                return Err(PathError::SymlinkEscape(target));
            }
            Ok(canonical)
        }
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(target),
        Err(source) => Err(PathError::Io {
            path: target,
            source,
        }),
    }
}

pub fn validate_folder_name(name: &str) -> Result<(), PathError> {
    let invalid = || PathError::InvalidName(name.to_owned());

    let chars: Vec<char> = name.chars().collect();
    if chars.is_empty() || chars.len() > 64 || name.len() > 128 {
        return Err(invalid());
    }

    let allowed = |c: char| c.is_alphanumeric() || matches!(c, ' ' | '.' | '_' | '-');
    if !chars.iter().copied().all(allowed) {
        return Err(invalid());
    }
    if !chars[0].is_alphanumeric() {
        return Err(invalid());
    }
    if matches!(chars.last(), Some(' ') | Some('.')) {
        return Err(invalid());
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn accepts_safe_folder_names() {
        for name in ["Movies", "Serie TV", "Città", "My.Movie_2026", "a"] {
            assert!(validate_folder_name(name).is_ok(), "{name}");
        }
    }

    #[test]
    fn rejects_paths_and_traversal() {
        for name in [
            "",
            ".",
            "..",
            "/usr/bin",
            "../escape",
            "Movies/2026",
            "Movies\\2026",
            ".hidden",
            "-rf",
            "trailing ",
            "trailing.",
            "bad\0name",
            "line\nbreak",
        ] {
            assert!(validate_folder_name(name).is_err(), "{name:?}");
        }

        assert!(validate_folder_name(&"x".repeat(65)).is_err());
    }

    #[test]
    fn rejects_system_bases() {
        assert!(resolve_base(Path::new("/usr/bin")).is_err());
        assert!(resolve_base(Path::new("/")).is_err());
    }

    #[test]
    fn missing_subdir_is_returned_below_base() {
        let dir = tempfile::tempdir().unwrap();
        let base = resolve_base(dir.path()).unwrap();
        let target = resolve_subdir(&base, "Movies").unwrap();
        assert_eq!(target, base.join("Movies"));
    }

    #[test]
    fn existing_subdir_is_accepted() {
        let dir = tempfile::tempdir().unwrap();
        let base = resolve_base(dir.path()).unwrap();
        fs::create_dir(base.join("Movies")).unwrap();
        assert_eq!(
            resolve_subdir(&base, "Movies").unwrap(),
            base.join("Movies")
        );
    }

    #[test]
    fn symlink_escape_is_rejected() {
        let base_dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let base = resolve_base(base_dir.path()).unwrap();
        symlink(outside.path(), base.join("Movies")).unwrap();
        assert!(matches!(
            resolve_subdir(&base, "Movies"),
            Err(PathError::SymlinkEscape(_))
        ));
    }

    #[test]
    fn symlink_inside_base_is_allowed() {
        let base_dir = tempfile::tempdir().unwrap();
        let base = resolve_base(base_dir.path()).unwrap();
        fs::create_dir(base.join("real")).unwrap();
        symlink(base.join("real"), base.join("link")).unwrap();
        assert_eq!(resolve_subdir(&base, "link").unwrap(), base.join("real"));
    }
}
