import Testing
@testable import GoatMobileiOSCore

/// Sign-in presentation states (SettingsProviderAccountsRouteScreen.tsx:253-279, 483-497).
@Suite("Provider account sign-in presentation")
struct SettingsProviderAuthPresentationTests {
    @Test func activePhasesAreOnlyStartingWaitingAndVerifying() {
        for phase in ["starting", "waiting", "verifying"] {
            #expect(SettingsProviderAuthPresentation.isActive(phase))
        }
        for phase in ["idle", "succeeded", "failed", "cancelled"] {
            #expect(!SettingsProviderAuthPresentation.isActive(phase))
        }
    }
    @Test func successIsSignedInOnlyWhenStatusIsUnknownOrAuthenticated() {
        #expect(SettingsProviderAuthPresentation.isSignedIn(status: "authenticated", phase: "idle"))
        #expect(SettingsProviderAuthPresentation.isSignedIn(status: "unknown", phase: "succeeded"))
        #expect(!SettingsProviderAuthPresentation.isSignedIn(status: "unauthenticated", phase: "succeeded"))
        #expect(!SettingsProviderAuthPresentation.isSignedIn(status: "unknown", phase: "waiting"))
    }
}
