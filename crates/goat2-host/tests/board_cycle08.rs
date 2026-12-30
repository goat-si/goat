//! Load rules of thread boards at a small size: an upgrade of old data, many agents posting at once, and a socket
//! that reconnects.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

#[path = "board_cycle08/scenario_a.rs"]
mod scenario_a;
#[path = "board_cycle08/scenario_b.rs"]
mod scenario_b;
#[path = "board_cycle08/scenario_c.rs"]
mod scenario_c;
