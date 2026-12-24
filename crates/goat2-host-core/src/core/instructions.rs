//! Session instructions with the resident "Direct cells" rule, and their tests; the pure rule builders
//! and the composition live in `goat2_host_ports::core::instructions`.

pub use goat2_host_ports::core::instructions::*;

#[path = "instructions_catalog.rs"]
mod catalog_index;
pub use catalog_index::{mcp_catalog, mcp_catalog_with_options};

/// The `append_system_prompt` of a session ([compose_with_cells]).
pub fn compose_session_instructions(
    ctx: &SessionInstructionsContext,
    listed: impl Fn(&str) -> bool,
) -> String {
    let screen = ctx.screen_code || ctx.browser || ctx.computer_use || ctx.phone_use;
    let cells = mcp_catalog_with_options(&listed, screen, ctx.code_mode_listed);
    compose_with_cells(ctx, listed, cells)
}

#[cfg(test)]
#[path = "instructions_framing.rs"]
mod framing;

#[cfg(test)]
#[path = "instructions_budget_tests.rs"]
mod prompt_budget;

#[cfg(test)]
#[path = "instructions_tests.rs"]
mod tests;
