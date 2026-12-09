//! Moved to goat2-host-screen (PART_HOT Wave 1c); `crate::screen::...` and `goat2_host::screen::...`
//! keep resolving. The one browser-helper test that opens a whole `Host` stays here.

pub use goat2_host_screen::screen::*;

#[cfg(test)]
mod browser_helper_host_tests;
#[cfg(test)]
mod engine_choice_host_tests;
#[cfg(test)]
mod site_notes_host_tests;
