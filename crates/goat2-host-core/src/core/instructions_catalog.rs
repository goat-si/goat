//! The resident "Direct cells" rule; the parity-verified MCP catalog groups live in its test-only `groups` module.

#[cfg(test)]
#[path = "instructions_catalog_groups_tests.rs"]
pub(super) mod groups;

/// Direct cell tools rule (`- Direct cells: ...`), or `None` when none are served.
pub fn mcp_catalog(listed: impl Fn(&str) -> bool) -> Option<String> {
    mcp_catalog_with_options(listed, true, true)
}

/// Like [mcp_catalog], gating `screen.run` and `code.run` on session capabilities.
pub fn mcp_catalog_with_options(
    listed: impl Fn(&str) -> bool,
    include_screen: bool,
    include_code_mode: bool,
) -> Option<String> {
    let mut cell_tools: Vec<&str> = Vec::new();
    if include_code_mode && listed("code.run") {
        cell_tools.push("`code.run` (`goat_run`) for >=2 calls/fan-out");
    }
    if include_screen && listed("screen.run") {
        cell_tools.push("`screen.run` (`goat_screen_run`)");
    }
    (!cell_tools.is_empty()).then(|| format!("- Direct cells: {}.", cell_tools.join(", ")))
}
