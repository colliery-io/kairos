//! Kairos as the OAuth authorization server of `/mcp` (#459).
//!
//! Off by default (`KAIROS_MCP_OAUTH`). An MCP client registers itself at the
//! authorization server before the browser flow. Google and some other
//! issuers have no dynamic client registration, and their access tokens are
//! opaque, so an MCP client cannot log in there. With the setting on, the
//! client registers at Kairos and gets a token of Kairos. The sign-in of the
//! person stays with the issuer, or with a local account.

pub mod redirect;
pub mod site;
