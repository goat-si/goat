import Foundation
import XCTest
@testable import GoatMobileiOSCore

final class M4BParityRegistryAndTokensTests: XCTestCase {
    func testRouteRegistryExposesExactlyFiveDisjointParitySurfaces() {
        XCTAssertEqual(
            M4BRouteRegistry.allRoutes,
            [.gitWrite, .notes, .memory, .mediaStudio, .liveView]
        )
        XCTAssertEqual(M4BRouteRegistry.descriptors.count, 5)

        let expectedPaths = [
            "m4b/git-write",
            "m4b/notes",
            "m4b/memory",
            "m4b/media-studio",
            "m4b/live-view",
        ]
        XCTAssertEqual(M4BRouteRegistry.descriptors.map(\.routePath), expectedPaths)

        let expectedDomainKeys = [
            "git_write",
            "notes",
            "memory",
            "media_studio",
            "live_view",
        ]
        XCTAssertEqual(M4BRouteRegistry.descriptors.map(\.domainKey), expectedDomainKeys)

        // Ensure strict disjointness from M4-A route namespaces.
        for m4aPath in ["m4a/diff-viewer", "m4a/files", "m4a/terminal", "m4a/pull-requests", "diff", "files"] {
            XCTAssertNil(M4BRouteRegistry.resolve(path: m4aPath))
            XCTAssertFalse(M4BRouteRegistry.handles(path: m4aPath))
        }
    }

    func testRouteResolutionNormalizesSlashesCaseAndDomainKeys() {
        XCTAssertEqual(M4BRouteRegistry.resolve(path: "/m4b/git-write/"), .gitWrite)
        XCTAssertEqual(M4BRouteRegistry.resolve(path: "  M4B/NOTES  "), .notes)
        XCTAssertEqual(M4BRouteRegistry.resolve(path: "m4b/memory"), .memory)
        XCTAssertEqual(M4BRouteRegistry.resolve(path: "m4b/media-studio"), .mediaStudio)
        XCTAssertEqual(M4BRouteRegistry.resolve(path: "/m4b/live-view"), .liveView)

        XCTAssertEqual(M4BRouteRegistry.resolve(domainKey: "git_write"), .gitWrite)
        XCTAssertEqual(M4BRouteRegistry.resolve(domainKey: "NOTES"), .notes)
        XCTAssertEqual(M4BRouteRegistry.resolve(domainKey: "memory"), .memory)
        XCTAssertEqual(M4BRouteRegistry.resolve(domainKey: "media_studio"), .mediaStudio)
        XCTAssertEqual(M4BRouteRegistry.resolve(domainKey: "live_view"), .liveView)
        XCTAssertNil(M4BRouteRegistry.resolve(domainKey: "terminal"))
    }

    func testSafetyGateMetadataFlagsDestructiveAndFailClosedDomains() {
        XCTAssertTrue(M4BRouteRegistry.descriptor(for: .gitWrite).hasSafetyGate)
        XCTAssertTrue(M4BRouteRegistry.descriptor(for: .liveView).hasSafetyGate)
        XCTAssertFalse(M4BRouteRegistry.descriptor(for: .notes).hasSafetyGate)
        XCTAssertFalse(M4BRouteRegistry.descriptor(for: .memory).hasSafetyGate)
        XCTAssertFalse(M4BRouteRegistry.descriptor(for: .mediaStudio).hasSafetyGate)
    }

    @MainActor
    func testPreviewClientsFactoryAndScreenFactoryConstructAllFiveSurfaces() async throws {
        let clients = M4BParityClients.preview()

        let gitSnapshot = try await clients.gitWrite.loadSnapshot()
        XCTAssertFalse(gitSnapshot.currentBranch.isEmpty)

        let notesCatalog = try await clients.notes.loadCatalog()
        XCTAssertFalse(notesCatalog.isEmpty)

        let memorySnapshot = try await clients.memory.loadSnapshot()
        XCTAssertFalse(memorySnapshot.entries.isEmpty)

        let mediaSnapshot = try await clients.mediaStudio.loadSnapshot(filter: MediaGalleryFilter())
        XCTAssertFalse(mediaSnapshot.assets.isEmpty)

        let liveSessions = try await clients.liveView.listSessions()
        XCTAssertFalse(liveSessions.isEmpty)

        for route in M4BRouteRegistry.allRoutes {
            let view = M4BScreenFactory.makeView(for: route, clients: clients, onBack: {})
            XCTAssertNotNil(view)
        }

        let fallbackView = M4BScreenFactory.makeView(path: "unknown/route", clients: clients, onBack: {})
        XCTAssertNotNil(fallbackView)
    }

    func testVisualTokenInvariantsMatchDesignSystemSSOT() {
        // Light palette invariants
        XCTAssertEqual(GoatColorPalette.light.screen.hexString, "#F1F2F4")
        XCTAssertEqual(GoatColorPalette.light.card.hexString, "#FDFDFE")
        XCTAssertEqual(GoatColorPalette.light.foreground.hexString, "#15171B")
        XCTAssertEqual(GoatColorPalette.light.primary.hexString, "#15171B")

        // Dark palette invariants (no pure #000000 canvas)
        XCTAssertNotEqual(GoatColorPalette.dark.screen.hexString, "#000000")
        XCTAssertEqual(GoatColorPalette.dark.screen.hexString, "#0B0B0D")
        XCTAssertEqual(GoatColorPalette.dark.foreground.hexString, "#F1F2F5")

        // WCAG AA contrast >= 4.5:1 on both palettes for primary foreground ink
        XCTAssertGreaterThanOrEqual(
            GoatColorPalette.light.foreground.contrastRatio(against: GoatColorPalette.light.screen),
            4.5
        )
        XCTAssertGreaterThanOrEqual(
            GoatColorPalette.dark.foreground.contrastRatio(against: GoatColorPalette.dark.screen),
            4.5
        )

        // Touch target floor >= 44pt
        XCTAssertGreaterThanOrEqual(GoatTokens.Layout.minTouchTarget, 44)
    }
}
