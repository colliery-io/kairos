//! What the server, the CLI and the plugin accept of each other (GitHub
//! issue 461).
//!
//! The server and the web GUI have one version. The CLI and the plugin have
//! their own. A client works with the server when it is at or above the
//! minimum here. Raise a minimum only for a change that breaks the client,
//! and record the reason.

/// The version of the CLI that this server carries and offers to
/// `self-update`. `angreal release version --part cli` writes it, with the
/// version of `crates/kairos-cli/Cargo.toml`.
pub const CLI_VERSION: &str = "0.28.0";

/// The oldest CLI that this server accepts.
///
/// 0.27.0: documents and ADRs have no board. An older CLI sends `board` for
/// a document, and the server refuses it.
pub const MINIMUM_CLI: &str = "0.27.0";

/// The oldest plugin that this server accepts.
///
/// 0.27.0: the same change. An older plugin tells an agent to send `board`
/// for a document.
pub const MINIMUM_PLUGIN: &str = "0.27.0";

#[cfg(test)]
mod tests {
    use super::*;

    /// The server names the tarballs of this version, so it must be the
    /// version of the CLI of the tree.
    #[test]
    fn the_carried_cli_is_the_cli_of_the_tree() {
        let manifest = include_str!("../../kairos-cli/Cargo.toml");
        let version = manifest
            .lines()
            .find_map(|line| line.strip_prefix("version = \""))
            .and_then(|rest| rest.strip_suffix('"'));
        assert_eq!(version, Some(CLI_VERSION));
    }

    #[test]
    fn a_minimum_is_not_above_the_carried_cli() {
        let parts = |v: &str| -> Vec<u32> { v.split('.').map(|p| p.parse().unwrap()).collect() };
        assert!(parts(MINIMUM_CLI) <= parts(CLI_VERSION));
    }
}
