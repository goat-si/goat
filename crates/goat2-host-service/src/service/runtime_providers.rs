//! What GOAT's provider list says about each runtime for automatic updates.

/// One provider instance as automatic updates see it: its driver, whether it is turned on, and
/// whether its probe found it signed out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderUse {
    pub driver: String,
    pub enabled: bool,
    pub signed_out: bool,
}
