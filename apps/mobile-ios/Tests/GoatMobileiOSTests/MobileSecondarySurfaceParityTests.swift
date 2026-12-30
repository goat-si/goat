import CoreGraphics
import Foundation
import ImageIO
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore
#if canImport(GoatClientCore)
import GoatClientCore
#endif
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// Regression & parity test suite for Unified Secondary-Surface Close Grammar, Remote Browser UX redesign,
/// and Side Chat UX redesign (1:1 mirrored on Android in `MobileSecondarySurfaceParityTest.kt`).
/// Also writes Light + Dark Korean headless PNG captures when `GOAT_SNAPSHOT_DIR` is set.
@MainActor
final class MobileSecondarySurfaceParityTests: XCTestCase {
    private static let fullCapabilities = RemoteBrowserCapabilities(
        previewFrames: true,
        liveControl: true,
        computerUseStop: true,
        canOperate: true
    )

    // MARK: - 1. RemoteBrowserTabClosability Truth Table

    func testRemoteBrowserTabClosabilityTruthTable() {
        let tabs = [
            RemoteBrowserTab(id: "tab-agent", owner: .agent),
            RemoteBrowserTab(id: "tab-person", owner: .person),
            RemoteBrowserTab(id: "tab-unknown", owner: .unknown),
        ]
        XCTAssertEqual(
            RemoteBrowserTabClosability.resolve(
                surface: .browser, isLive: true, capabilities: Self.fullCapabilities,
                liveAccess: .watchAndControl, tabId: "tab-agent", tabs: tabs,
                ownersReady: true, unavailableReason: nil
            ),
            .closable
        )
        XCTAssertEqual(
            RemoteBrowserTabClosability.resolve(
                surface: .browser, isLive: true, capabilities: Self.fullCapabilities,
                liveAccess: .watchAndControl, tabId: "tab-person", tabs: tabs,
                ownersReady: true, unavailableReason: nil
            ),
            .blockedPersonalPcTab
        )
        XCTAssertEqual(
            RemoteBrowserTabClosability.resolve(
                surface: .browser, isLive: true, capabilities: Self.fullCapabilities,
                liveAccess: .watchAndControl, tabId: "tab-unknown", tabs: tabs,
                ownersReady: true, unavailableReason: nil
            ),
            .unavailable
        )
        // Absent tab when host has not pushed an owner list yet -> closable (1:1 with Android Beta21 invariant)
        XCTAssertEqual(
            RemoteBrowserTabClosability.resolve(
                surface: .browser, isLive: true, capabilities: Self.fullCapabilities,
                liveAccess: .watchAndControl, tabId: "tab-7", tabs: [],
                ownersReady: false, unavailableReason: nil
            ),
            .closable
        )
        // Absent tab when owner list IS loaded -> unavailable
        XCTAssertEqual(
            RemoteBrowserTabClosability.resolve(
                surface: .browser, isLive: true, capabilities: Self.fullCapabilities,
                liveAccess: .watchAndControl, tabId: "tab-missing", tabs: tabs,
                ownersReady: true, unavailableReason: nil
            ),
            .unavailable
        )
        // Non-browser surface or disconnected/read-only -> unavailable
        XCTAssertEqual(
            RemoteBrowserTabClosability.resolve(
                surface: .desktop, isLive: true, capabilities: Self.fullCapabilities,
                liveAccess: .watchAndControl, tabId: "tab-agent", tabs: tabs,
                ownersReady: true, unavailableReason: nil
            ),
            .unavailable
        )
        XCTAssertEqual(
            RemoteBrowserTabClosability.resolve(
                surface: .browser, isLive: true, capabilities: Self.fullCapabilities,
                liveAccess: .viewOnly, tabId: "tab-agent", tabs: tabs,
                ownersReady: true, unavailableReason: nil
            ),
            .unavailable
        )
        XCTAssertEqual(
            RemoteBrowserTabClosability.resolve(
                surface: .browser, isLive: true, capabilities: Self.fullCapabilities,
                liveAccess: .watchAndControl, tabId: "tab-agent", tabs: tabs,
                ownersReady: true, unavailableReason: .disconnected
            ),
            .unavailable
        )
    }
}
