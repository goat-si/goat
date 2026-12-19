import Foundation
import XCTest
@testable import GoatMobileiOSCore

final class ThreadMcpAppDocumentTests: XCTestCase {
    func testFrameURLAddsAppearanceBeforeFragment() {
        let asset = URL(string: "https://host.test/asset?token=one#section")!
        XCTAssertEqual(ThreadMcpAppDocument.frameURL(asset, dark: true).absoluteString,
                       "https://host.test/asset?token=one&goat-color-scheme=dark#section")
        let plain = URL(string: "https://host.test/asset")!
        XCTAssertEqual(ThreadMcpAppDocument.frameURL(plain, dark: false).absoluteString,
                       "https://host.test/asset?goat-color-scheme=light")
        let inline = URL(string: "data:text/html;base64,PGgxPg==")!
        XCTAssertEqual(ThreadMcpAppDocument.frameURL(inline, dark: true), inline)
    }
    func testNavigationAllowsOnlyOuterBlankAndExactAsset() {
        let asset = URL(string: "https://host.test/asset?token=one")!
        XCTAssertTrue(ThreadMcpAppDocument.allowsNavigation(URL(string: "about:blank")!, asset: asset))
        XCTAssertTrue(ThreadMcpAppDocument.allowsNavigation(asset, asset: asset))
        XCTAssertFalse(ThreadMcpAppDocument.allowsNavigation(URL(string: "https://host.test/asset?token=two")!, asset: asset))
        XCTAssertFalse(ThreadMcpAppDocument.allowsNavigation(URL(string: "https://example.test/")!, asset: asset))
    }

    func testRelayRejectsForgedStaleAndMissingSourceButForwardsResponse() {
        let valid: [String: Any] = ["secret": "s", "generation": 3, "source": true, "json": #"{"jsonrpc":"2.0","id":1,"result":{}}"#]
        XCTAssertEqual(ThreadMcpAppDocument.accept(valid, secret: "s", generation: 3), Data(#"{"jsonrpc":"2.0","id":1,"result":{}}"#.utf8))
        XCTAssertNil(ThreadMcpAppDocument.accept(valid, secret: "forged", generation: 3))
        XCTAssertNil(ThreadMcpAppDocument.accept(valid, secret: "s", generation: 4))
        var missing = valid
        missing.removeValue(forKey: "source")
        XCTAssertNil(ThreadMcpAppDocument.accept(missing, secret: "s", generation: 3))
    }
}
