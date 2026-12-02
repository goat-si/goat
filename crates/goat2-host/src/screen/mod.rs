//! Host-side screen and code cell process management (re-exported from `goat2-screen`).

pub use goat2_screen::*;

#[cfg(test)]
mod tests {
    #[test]
    fn screen_reexports_preserve_host_surface() {
        assert_eq!(super::goat_port::CellMode::Screen.as_wire(), "screen");
        assert_eq!(super::goat_port::CellMode::Code.as_wire(), "code");
        let relay = super::relay::TabRelay::new();
        assert!(!relay.serves_permission_guide());
    }
}
