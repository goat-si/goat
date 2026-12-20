import Foundation
import XCTest

/// P14A-03: Info.plist expands build settings, not the entitlements-only `$(AppIdentifierPrefix)`, so every variant's
/// `GOAT_KEYCHAIN_ACCESS_GROUP` names the team through `$(DEVELOPMENT_TEAM)`, as the cutover configs do since #6710.
final class S1KeychainGroupConfigTests: XCTestCase {
    private static var configs: URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Configs")
    }

    func testEveryVariantNamesTheTeamInItsKeychainGroup() throws {
        for name in ["Preview", "Dev", "DevCutover", "ProductionCutover"] {
            let text = try String(contentsOf: Self.configs.appendingPathComponent("\(name).xcconfig"), encoding: .utf8)
            let line = try XCTUnwrap(
                text.split(separator: "\n").first { $0.hasPrefix("GOAT_KEYCHAIN_ACCESS_GROUP") },
                "\(name).xcconfig sets no keychain group"
            )
            XCTAssertTrue(line.contains("= $(DEVELOPMENT_TEAM)."), "\(name).xcconfig: \(line)")
        }
    }
}
