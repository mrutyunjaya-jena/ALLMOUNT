use allmount_core::{AllmountError, Result};
use std::path::{Component, Path, PathBuf};

const RESERVED_WINDOWS_NAMES: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Validates a single file or directory name (not a path).
pub fn validate_entry_name(name: &str) -> Result<&str> {
    if name.is_empty() {
        return Err(AllmountError::InvalidPath("entry name cannot be empty".into()));
    }
    if name == "." || name == ".." {
        return Err(AllmountError::InvalidPath(format!(
            "invalid entry name '{name}'"
        )));
    }
    if name.len() > 255 {
        return Err(AllmountError::InvalidPath(
            "entry name exceeds 255 characters".into(),
        ));
    }
    if name.chars().any(|c| {
        c == '\0'
            || c == '/'
            || c == '\\'
            || c == '<'
            || c == '>'
            || c == ':'
            || c == '"'
            || c == '|'
            || c == '?'
            || c == '*'
            || (c as u32) < 32
    }) {
        return Err(AllmountError::InvalidPath(format!(
            "entry name '{name}' contains forbidden characters"
        )));
    }
    if name.ends_with(' ') || name.ends_with('.') {
        return Err(AllmountError::InvalidPath(format!(
            "entry name '{name}' cannot end with a space or dot"
        )));
    }
    let stem = name.split('.').next().unwrap_or(name).to_ascii_uppercase();
    if RESERVED_WINDOWS_NAMES.contains(&stem.as_str()) {
        return Err(AllmountError::InvalidPath(format!(
            "entry name '{name}' is a reserved Windows device name"
        )));
    }
    Ok(name)
}

/// Normalizes a virtual filesystem path into validated path segments.
/// Root `/` or `\` returns an empty `Vec`.
pub fn validate_relative_vfs_path(raw: &str) -> Result<Vec<String>> {
    if raw.contains('\0') {
        return Err(AllmountError::InvalidPath(
            "path contains null byte".into(),
        ));
    }
    let mut segments = Vec::new();
    for part in raw.split(['/', '\\']) {
        if part.is_empty() {
            continue;
        }
        validate_entry_name(part)?;
        segments.push(part.to_string());
    }
    Ok(segments)
}

/// Safely joins a relative path onto `root`, rejecting any traversal or root-escaping components.
pub fn safe_join_under(root: &Path, relative: &Path) -> Result<PathBuf> {
    if relative.is_absolute() {
        return Err(AllmountError::InvalidPath(
            "absolute path not allowed".into(),
        ));
    }
    let mut out = root.to_path_buf();
    for comp in relative.components() {
        match comp {
            Component::Normal(seg) => {
                let s = seg.to_str().ok_or_else(|| {
                    AllmountError::InvalidPath("non-UTF-8 path component".into())
                })?;
                validate_entry_name(s)?;
                out.push(seg);
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(AllmountError::InvalidPath(
                    "path traversal component rejected".into(),
                ));
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_clean_paths() {
        assert_eq!(
            validate_relative_vfs_path("/Documents/Reports/2026.pdf").unwrap(),
            vec!["Documents", "Reports", "2026.pdf"]
        );
        assert!(validate_relative_vfs_path("/").unwrap().is_empty());
        assert!(validate_relative_vfs_path("\\").unwrap().is_empty());
    }

    #[test]
    fn rejects_traversal_and_reserved_names() {
        assert!(validate_relative_vfs_path("../secret").is_err());
        assert!(validate_relative_vfs_path("a/b/../c").is_err());
        assert!(validate_relative_vfs_path("CON.txt").is_err());
        assert!(validate_relative_vfs_path("bad\0name").is_err());
        assert!(validate_relative_vfs_path("file:stream").is_err());
        assert!(safe_join_under(Path::new("C:\\cache"), Path::new("..\\evil")).is_err());
    }
}
