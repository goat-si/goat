//! Cycle 08 load and stress proof of thread boards (scenarios A to D). The plain tests are small,
//! deterministic checks of each scenario's invariants for CI; the `c08_*_full` tests are the
//! full-size measurements, run in release with `-- --ignored --nocapture --test-threads=1`, each
//! printing one `C08RESULT {json}` line per metric and asserting its SLO.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

#[path = "board_cycle08/common.rs"]
mod common;
#[path = "board_cycle08/scenario_a.rs"]
mod scenario_a;
#[path = "board_cycle08/scenario_b.rs"]
mod scenario_b;
#[path = "board_cycle08/scenario_c.rs"]
mod scenario_c;
#[cfg(unix)]
#[path = "board_cycle08/scenario_d.rs"]
mod scenario_d;
