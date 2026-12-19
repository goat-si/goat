import Foundation
import XCTest
@testable import GoatMobileiOSCore

final class LiveFeatureLoginTests: XCTestCase {
    func testBrowserUsesOnlyPublicCodeAndChallenge() throws {
        let start = #"{"userCode":"user-code","deviceCode":"device-only","expiresInSec":60,"intervalSec":2}"#
        let flow = try CloudMobileLogin(start: start, scheme: "goat2-dev")
        let url = try XCTUnwrap(URLComponents(url: flow.url, resolvingAgainstBaseURL: false))
        let fields = Dictionary(uniqueKeysWithValues: (url.queryItems ?? []).map { ($0.name, $0.value ?? "") })
        XCTAssertEqual(url.host, "auth.trygoat.ai")
        XCTAssertEqual(fields["callback"], "goat2-dev://oauth/callback")
        XCTAssertEqual(fields["code_challenge_method"], "S256")
        XCTAssertEqual(fields["code"], "user-code")
        XCTAssertFalse(flow.url.absoluteString.contains(flow.deviceCode))
        XCTAssertFalse(flow.url.absoluteString.contains(flow.verifier))
        XCTAssertThrowsError(try CloudMobileLogin(start: start, scheme: "goat2-dev.evil"))
        XCTAssertNotEqual(flow.state, try CloudMobileLogin(start: start, scheme: "goat2-dev").state)
    }

    func testSignOutInvalidatesPendingAdmissionThroughCleanup() throws {
        var fence = MobileSessionFence()
        let prior = fence.generation
        try fence.beginSignOut()
        XCTAssertThrowsError(try fence.check(prior))
        XCTAssertThrowsError(try fence.check(fence.generation))
        XCTAssertThrowsError(try fence.beginSignOut())
        fence.endSignOut()
        XCTAssertThrowsError(try fence.check(prior))
        XCTAssertNoThrow(try fence.check(fence.generation))
    }
}
