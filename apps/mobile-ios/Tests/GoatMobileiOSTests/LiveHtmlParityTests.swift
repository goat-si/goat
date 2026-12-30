import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// U3-28 and U3-29: a live visual always offers Expand, and a script error shows RN's banner under the card
/// (`apps/mobile/src/features/threads/LiveVisualWebView.tsx:1779-1882`).
@MainActor
final class LiveHtmlParityTests: XCTestCase {
    func testABridgeErrorReadsAsRNReadsIt() {
        XCTAssertEqual(LiveHtmlRuntimeError.message(fromBridgeBody: ["message": "  x is not defined \n"]), "x is not defined")
        XCTAssertEqual(LiveHtmlRuntimeError.message(fromBridgeBody: ["message": "   "]), "Render error")
        XCTAssertEqual(LiveHtmlRuntimeError.message(fromBridgeBody: ["message": 42]), "Render error")
        XCTAssertEqual(LiveHtmlRuntimeError.message(fromBridgeBody: ["message": String(repeating: "e", count: 700)]).count, 500)
    }

    func testACrashedVisualReloadsThreeTimesThenShowsTheBanner() {
        var recovery = LiveHtmlCrashRecovery()
        XCTAssertEqual((1...3).map { _ in recovery.processTerminated() }, [.reload, .reload, .reload])
        XCTAssertEqual(recovery.processTerminated(), .showError("Visual process terminated repeatedly."))
    }

    func testTheBannerOffersFixOnlyWhenTheCallerCanFix() {
        XCTAssertEqual(LiveHtmlErrorBanner.actionLabels(canFix: true), ["Fix", "Dismiss"])
        XCTAssertEqual(LiveHtmlErrorBanner.actionLabels(canFix: false), ["Dismiss"])
    }

    func testTheIsolatedBridgeReportsScriptErrorsToTheErrorHandler() throws {
        let script = try XCTUnwrap(RustRichContentBridge.liveHtmlScript(.isolatedBridge(secret: "s", relayAppMessages: false)).text)
        XCTAssertTrue(script.contains("handlers.\(LiveHtmlSecurityPolicy.runtimeErrorHandlerName)"))
        XCTAssertTrue(script.contains("addEventListener(\"error\""))
        XCTAssertTrue(script.contains("addEventListener(\"unhandledrejection\""))
        XCTAssertTrue(script.contains("ResizeObserver loop"), "RN drops ResizeObserver loop noise")
    }
}
