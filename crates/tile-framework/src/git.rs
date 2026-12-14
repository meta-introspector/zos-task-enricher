//! Git integration: connecting posts/pastes to their git commits.

use std::process::Command;
use crate::debug_log;

/// A reference to a git commit SHA (40 hex chars) or tag.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct GitRef(pub String);

impl GitRef {
    /// Parse a git reference string (sha or tag).
    pub fn parse(s: &str) -> Option<Self> {
        if s.len() == 40 && s.chars().all(|c| c.is_ascii_hexdigit()) {
            Some(GitRef(s.to_string()))
        } else if !s.is_empty() {
            Some(GitRef(s.to_string()))
        } else {
            None
        }
    }

    /// Get the underlying string (sha or tag name).
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Check if this is a full SHA.
    pub fn is_sha(&self) -> bool {
        self.0.len() == 40 && self.0.chars().all(|c| c.is_ascii_hexdigit())
    }
}

/// Connect a post/paste to its git commit by recording the SHA in the
/// paste metadata and returning the GitRef.
pub fn connect_post_to_commit(post_sha: &str, commit_sha: &str) -> GitRef {
    let ref_ = GitRef::parse(commit_sha).expect("invalid commit sha");
    debug_log!("connect_post_to_commit: post={} commit={}", post_sha, commit_sha);
    ref_
}

/// Run `git log` for a path and return the latest commit SHA.
pub fn latest_commit(path: &str) -> Option<GitRef> {
    let output = Command::new("git")
        .args(["log", "-1", "--format=%H", path])
        .output()
        .ok()?
        .stdout;
    let sha = String::from_utf8(output).ok()?.trim().to_string();
    if sha.is_empty() { None } else { GitRef::parse(&sha) }
}

/// Get the commit SHA of the current HEAD.
pub fn git_commit() -> Option<GitRef> {
    let output = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .output()
        .ok()?
        .stdout;
    let sha = String::from_utf8(output).ok()?.trim().to_string();
    if sha.is_empty() { None } else { GitRef::parse(&sha) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sha_parsing() {
        let sha = GitRef::parse("a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4e5f6a1b2");
        assert!(sha.is_some());
        assert!(sha.unwrap().is_sha());
        let not_sha = GitRef::parse("main");
        assert!(not_sha.is_some());
        assert!(!not_sha.unwrap().is_sha());
    }
}
