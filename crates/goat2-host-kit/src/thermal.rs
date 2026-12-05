//! Current host thermal state. Unsupported or unrecognized states remain unknown.

#[cfg(any(target_os = "macos", test))]
fn from_raw(state: i64) -> Option<bool> {
    match state {
        0..=2 => Some(false),
        3 => Some(true),
        _ => None,
    }
}

/// Whether the host is in the critical thermal state, if the OS can report it.
pub fn critical() -> Option<bool> {
    #[cfg(target_os = "macos")]
    {
        unsafe extern "C" {
            fn goat_thermal_state() -> i64;
        }
        // The shim returns the Foundation state or -1 when unavailable.
        from_raw(unsafe { goat_thermal_state() })
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thermal_state_conversion() {
        for state in 0..=2 {
            assert_eq!(from_raw(state), Some(false));
        }
        assert_eq!(from_raw(3), Some(true));
        for state in [-1, 4, i64::MAX] {
            assert_eq!(from_raw(state), None);
        }
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn unsupported_platform_is_unknown() {
        assert_eq!(critical(), None);
    }
}
