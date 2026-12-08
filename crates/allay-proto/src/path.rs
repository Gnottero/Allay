//! Paths received from a peer.

use std::fmt;

/// Longest single file or folder name, in bytes.
pub const MAX_NAME_LEN: usize = 255;
/// Longest relative path, in bytes.
pub const MAX_PATH_LEN: usize = 4096;
/// Most components in a relative path.
pub const MAX_DEPTH: usize = 64;

/// A relative path that cannot leave the folder it is joined to.
///
/// Components are separated by `/`. None is empty, `.` or `..`, and none holds
/// control characters, so a path is also safe to print to a terminal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelPath(String);

/// Why a path was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathError {
    /// A component is empty, as in absolute paths or doubled separators.
    Empty,
    /// A component is `.` or `..`.
    Dots,
    /// A control character, including NUL.
    Control,
    /// A name, the path or its depth exceeds a limit.
    TooLong,
}

impl fmt::Display for PathError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Empty => "empty path component",
            Self::Dots => "`.` or `..` in path",
            Self::Control => "control character in path",
            Self::TooLong => "path too long",
        })
    }
}

impl std::error::Error for PathError {}

impl RelPath {
    /// Validates a `/` separated path.
    pub fn parse(path: &str) -> Result<Self, PathError> {
        if path.len() > MAX_PATH_LEN || path.split('/').count() > MAX_DEPTH {
            return Err(PathError::TooLong);
        }
        for name in path.split('/') {
            match name {
                "" => return Err(PathError::Empty),
                "." | ".." => return Err(PathError::Dots),
                _ if name.len() > MAX_NAME_LEN => return Err(PathError::TooLong),
                _ if name.chars().any(char::is_control) => return Err(PathError::Control),
                _ => {}
            }
        }
        Ok(Self(path.to_owned()))
    }

    /// The path as text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_ordinary_paths() {
        for path in [
            "a",
            "a/b/c.txt",
            ".hidden",
            "..double",
            "città/日本 語.pdf",
            "a\\b",
        ] {
            assert_eq!(RelPath::parse(path).unwrap().as_str(), path);
        }
    }

    #[test]
    fn rejects_paths_that_could_escape() {
        for (path, error) in [
            ("", PathError::Empty),
            ("/etc/passwd", PathError::Empty),
            ("a//b", PathError::Empty),
            ("a/", PathError::Empty),
            ("..", PathError::Dots),
            ("a/../../b", PathError::Dots),
            ("./a", PathError::Dots),
            ("a\0b", PathError::Control),
            ("a\x1b[2J", PathError::Control),
        ] {
            assert_eq!(RelPath::parse(path), Err(error), "{path:?}");
        }
    }

    #[test]
    fn enforces_limits() {
        assert!(RelPath::parse(&"a".repeat(MAX_NAME_LEN)).is_ok());
        assert!(RelPath::parse(&"a".repeat(MAX_NAME_LEN + 1)).is_err());
        assert!(RelPath::parse(&["a"; MAX_DEPTH + 1].join("/")).is_err());
    }
}
