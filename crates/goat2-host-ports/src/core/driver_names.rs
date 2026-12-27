//! Provider driver names as GOAT shows them (moved out of goat2-host-core).

/// v1 PROVIDER_DISPLAY_NAMES (packages/contracts/src/model.ts:196 @916b5ccc1b2); other kinds
/// show as their slug.
pub fn driver_display_name(driver: &str) -> &str {
    match driver {
        "antigravity" => "Antigravity",
        "codex" => "Codex",
        "claudeAgent" => "Claude",
        "cursor" => "Cursor",
        "grok" => "Grok",
        "fx" => "fx",
        "aside" => "Aside",
        "muse" => "Muse Code",
        "acpRegistry" => "ACP Registry",
        "pi" => "Pi",
        "opencode" => "OpenCode",
        other => other,
    }
}
