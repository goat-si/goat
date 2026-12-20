import Foundation
import Testing
@testable import GoatMobileiOSCore

/// SignInUrl accepts HTTP(S) only (packages/contracts/src/providerSetup.ts:33-38).
@Suite("Provider sign-in URL validation")
struct SettingsProviderSignInURLTests {
    @Test func acceptsHTTPAndHTTPSOnly() {
        #expect(SettingsProviderSignInURL.parse("https://example.test/sign-in") != nil)
        #expect(SettingsProviderSignInURL.parse("http://localhost:1455/callback") != nil)
        #expect(SettingsProviderSignInURL.parse("javascript:alert(1)") == nil)
        #expect(SettingsProviderSignInURL.parse("file:///tmp/token") == nil)
    }
}
