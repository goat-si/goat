import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

final class LiveWaveWireIOS4Tests: XCTestCase {
    private static var sourcesRootURL: URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent() // GoatMobileiOSTests
            .deletingLastPathComponent() // Tests
            .deletingLastPathComponent() // apps/mobile-ios
            .appendingPathComponent("Sources")
    }

    private func readSource(_ relativePath: String) throws -> String {
        let url = Self.sourcesRootURL.appendingPathComponent(relativePath)
        return try String(contentsOf: url, encoding: .utf8)
    }

    // MARK: - 3. RS-8 Bot Avatar Path Validator Parity

    func testRS8BotAvatarPathValidatorMatchesRustSecurityContract() throws {
        // Valid host-relative avatar paths
        XCTAssertEqual(
            BotFaceContractBridge.validateHostAvatarPath("/api/bots/avatars/av_0123456789abcdef0123456789abcdef.png"),
            "/api/bots/avatars/av_0123456789abcdef0123456789abcdef.png"
        )
        XCTAssertEqual(
            BotFaceContractBridge.validateHostAvatarPath("  /api/media-gen/file/render.webp?thumb=1&machine=node_1  "),
            "/api/media-gen/file/render.webp?thumb=1&machine=node_1"
        )
        XCTAssertTrue(BotFaceContractBridge.isValidHostAvatarPath("/api/bots/avatars/hero.JPG"))

        // Rejected dangerous/malformed paths matching crates/goat2-client-core/src/mobile_ui_contracts.rs
        let rejected = [
            "",
            "   ",
            "https://evil.test/api/bots/avatars/a.png",
            "/api/bots/avatars/../secret.png",
            "/api/bots/avatars//evil.png",
            "/api/bots/avatars/foo\\bar.png",
            "/api/bots/avatars/a.png#frag",
            "/api/bots/avatars/a.svg",
            "/api/bots/avatars/no-ext",
            "/api/media-gen/capabilities",
            "/api/media-gen/file/a.png?x=%2e%2e",
            "/api/media-gen/file/a.png?x=%2f",
            "/api/media-gen/file/a.png?x=%00",
            "/api/media-gen/file/a.png?x=1?2",
            "/api/media-gen/file/a.png?=",
            "/api/media-gen/file/.hidden.png",
            "/api/bots/avatars/" + String(repeating: "a", count: 2050) + ".png",
        ]
        for bad in rejected {
            XCTAssertNil(BotFaceContractBridge.validateHostAvatarPath(bad), "Must reject bad avatar path: \(bad)")
            XCTAssertFalse(BotFaceContractBridge.isValidHostAvatarPath(bad), "isValidHostAvatarPath must reject: \(bad)")
        }

        // LiveGoatCoreClient.isValidBotAvatarPath keeps strict av_<32hex>.ext check on top of Rust validator
        XCTAssertTrue(LiveGoatCoreClient.isValidBotAvatarPath("/api/bots/avatars/av_0123456789abcdef0123456789abcdef.png"))
        XCTAssertFalse(LiveGoatCoreClient.isValidBotAvatarPath("/api/bots/avatars/not-valid.png"))
        XCTAssertFalse(LiveGoatCoreClient.isValidBotAvatarPath("/api/bots/avatars/../av_0123456789abcdef0123456789abcdef.png"))

        let profilesSource = try readSource("Features/Bots/LiveGoatCoreClient+BotSettingsProfiles.swift")
        XCTAssertTrue(profilesSource.contains("BotFaceContractBridge.validateHostAvatarPath("))
        XCTAssertTrue(profilesSource.contains("BotFaceContractBridge.deriveBotFace("))
    }
}
