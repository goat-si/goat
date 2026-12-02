//! Computer use (lane P3-U): thin host boundary shim over `goat2-cua` plus host-specific
//! `desk` ([desk::HostDesk] implementing [engine::ApprovalDesk]).

pub mod desk;

pub use goat2_cua::*;

impl From<goat2_cua::CuaPermissionError> for crate::api::SurfaceError {
    fn from(err: goat2_cua::CuaPermissionError) -> Self {
        Self {
            code: err.code,
            reason: err.reason,
            message: err.message,
            retryable: err.retryable,
            details: err.details,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn cua_permission_error_maps_to_surface_error_losslessly() {
        let missing = permissions::not_ready_error(&[Permission::ScreenRecording], "GOAT 2 (Dev)");
        let surface: crate::api::SurfaceError = missing.clone().into();
        assert_eq!(surface.code, crate::api::ErrorCode::Unavailable);
        assert_eq!(surface.reason, "computer_use_permission_missing");
        assert_eq!(surface.message, missing.message);
        assert!(!surface.retryable);
        assert_eq!(surface.details, missing.details);

        let src = json!({"responsible_executable": "/x/cua-driver"});
        let unverified = permissions::identity_unverified_error(Some(&src), "GOAT 2 (Dev)");
        let surface: crate::api::SurfaceError = unverified.clone().into();
        assert_eq!(surface.code, crate::api::ErrorCode::Unavailable);
        assert_eq!(surface.reason, "computer_use_identity_unverified");
        assert_eq!(surface.message, unverified.message);
        assert!(!surface.retryable);
        assert_eq!(surface.details, unverified.details);
    }
}
