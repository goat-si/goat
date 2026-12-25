//! Control-plane modules moved up out of `goat2-host-core` (P16-1 Wave C2.1).

#[cfg(any(test, feature = "test-support"))]
pub use goat2_host_core::control::redact_value;
pub use goat2_host_core::control::{
    ControlRuntimePort, command_error_to_surface, command_key, redact_host_text, redact_host_value,
};

pub mod account_moves;
pub mod accounts;
pub mod agent_callers;
pub mod decommission;
pub mod exec_approval;
pub mod fleet_http;
pub mod gate;
pub mod machine;
pub mod provider;
pub mod provider_diagnosis;
pub mod remote_settings;
pub mod repl;
pub mod settings;

pub use machine::{
    DrainRegistryError, MachineDrainRegistry, admit_placement_for_host, complete_drain_machine,
    cordon_machine, drain_machine, machine_drain_state, select_placement_target, uncordon_machine,
};
