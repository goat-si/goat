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

    func testTheIsolatedBridgeReportsScriptErrorsToTheErrorHandler() {
        let script = LiveHtmlDocumentBuilder.buildIsolatedBridgeScript(bridgeSecret: "s")
        XCTAssertTrue(script.contains("handlers.\(LiveHtmlSecurityPolicy.runtimeErrorHandlerName)"))
        XCTAssertTrue(script.contains("addEventListener(\"error\""))
        XCTAssertTrue(script.contains("addEventListener(\"unhandledrejection\""))
        XCTAssertTrue(script.contains("ResizeObserver loop"), "RN drops ResizeObserver loop noise")
    }

    func testBannerRenders() throws {
        for (palette, scheme, suffix) in [(GoatColorPalette.light, ColorScheme.light, "light"), (GoatColorPalette.dark, ColorScheme.dark, "dark")] {
            let view = VStack(alignment: .leading, spacing: 12) {
                LiveHtmlErrorBanner(message: "ReferenceError: chart is not defined", onFix: { _ in }, onDismiss: {})
                LiveHtmlErrorBanner(message: "Visual process terminated repeatedly.", onFix: nil, onDismiss: {})
            }
            .padding(16)
            .frame(width: 393, alignment: .topLeading)
            .background(ThreadRNFeedStyle.threadCanvas(for: palette).color)
            .environment(\.goatPalette, palette)
            .environment(\.colorScheme, scheme)
            let renderer = ImageRenderer(content: view)
            renderer.scale = 3
            let image = try XCTUnwrap(renderer.cgImage)
            XCTAssertGreaterThan(image.height, 150)
            if let dir = ProcessInfo.processInfo.environment["THREAD_FEED_EVIDENCE_DIR"] {
                let url = URL(fileURLWithPath: dir).appendingPathComponent("headless-live-html-error-banner-\(suffix).png")
                let destination = try XCTUnwrap(CGImageDestinationCreateWithURL(url as CFURL, "public.png" as CFString, 1, nil))
                CGImageDestinationAddImage(destination, image, nil)
                XCTAssertTrue(CGImageDestinationFinalize(destination))
            }
        }
    }
}
