import Foundation

/// Holds a web sign-in session for a moment after it answered.
///
/// AuthenticationServices still works with the session after its completion handler ran. Letting go of the last reference there ends the
/// app about a second later (FB12132525).
@MainActor
enum FinishedWebSignIn {
    static func hold(_ session: AnyObject, for duration: Duration = .seconds(3)) {
        Task {
            try? await Task.sleep(for: duration)
            withExtendedLifetime(session) {}
        }
    }
}
