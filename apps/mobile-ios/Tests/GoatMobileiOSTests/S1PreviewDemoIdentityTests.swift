import Foundation
import XCTest
@testable import GoatMobileiOSCore

#if DEBUG
/// P14A-02: a Debug build launched with `-goat-preview-demo` keeps its own bundle id, Pen channel and URL scheme, so
/// Settings > About and pairing describe the build that runs.
final class S1PreviewDemoIdentityTests: XCTestCase {
    private static var appEntry: URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Sources/AppEntry/GoatMobileiOSApp.swift")
    }

    func testTheDemoLaunchTakesTheBuildsIdentity() throws {
        let source = try String(contentsOf: Self.appEntry, encoding: .utf8)
        XCTAssertFalse(source.contains("identity: .preview"), "the demo launch must not replace the build's identity")
        XCTAssertTrue(source.contains("identity: GoatPreviewDemoLaunch.identity()"))
    }

    func testEachVariantKeepsItsIdentity() {
        func identity(_ bundleID: String, channel: String, scheme: String) -> GoatAppIdentity {
            GoatPreviewDemoLaunch.identity(
                infoDictionary: ["CFBundleIdentifier": bundleID, "GOATPenChannel": channel, "GOATURLScheme": scheme],
                bundleIdentifier: bundleID
            )
        }
        XCTAssertEqual(identity("si.goat.goat2.native", channel: "release", scheme: "goat2-native"), .preview)
        XCTAssertEqual(identity("si.goat.goat2.native.dev", channel: "dev", scheme: "goat2-native-dev"), .dev)
        XCTAssertEqual(identity("si.goat.goat2.mobile.dev", channel: "dev", scheme: "goat2-dev"), .devCutover)
        XCTAssertEqual(identity("si.goat.goat2.mobile", channel: "release", scheme: "goat2"), .productionCutover)
    }
}
#endif
