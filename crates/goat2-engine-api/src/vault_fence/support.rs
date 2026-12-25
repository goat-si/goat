//! What an engine driver can do for one account.

/// Whether a driver can start an account's sessions behind the fence. The host asks before each start.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum VaultFenceSupport {
    /// The driver starts the session through [super::FencedCommand] when it gets a request, and its sign-in works there.
    Supported,
    /// The account's sign-in is in the system's store, which the fence closes.
    KeychainSignIn,
    /// The driver does not know the fence, so it would ignore a request.
    #[default]
    Unsupported,
}
