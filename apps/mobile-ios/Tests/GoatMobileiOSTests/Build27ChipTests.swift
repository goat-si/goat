import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 27: every filter chip is a 34 pt pill in a 44 pt touch area.
@MainActor
final class Build27ChipTests: XCTestCase {
    /// The rows of the drawn pill, in points, down the middle of the view.
    private func pillHeight(_ view: some View) throws -> CGFloat {
        let renderer = ImageRenderer(content: view.environment(\.goatPalette, .light).environment(\.reviewForceMaterialFallback, true))
        renderer.scale = 4
        let image = try XCTUnwrap(renderer.cgImage)
        XCTAssertEqual(CGFloat(image.height) / 4, GoatTokens.Layout.minTouchTarget, accuracy: 0.5)
        return try Self.rows(image) / 4
    }

    static func rows(_ image: CGImage) throws -> CGFloat {
        let width = image.width, height = image.height
        var pixels = [UInt8](repeating: 0, count: width * height * 4)
        let context = try XCTUnwrap(CGContext(
            data: &pixels, width: width, height: height, bitsPerComponent: 8, bytesPerRow: width * 4,
            space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ))
        context.draw(image, in: CGRect(x: 0, y: 0, width: width, height: height))
        // Left of the words, inside the straight part of the capsule.
        let x = Int(CGFloat(height) * 0.42)
        return CGFloat((0..<height).filter { pixels[($0 * width + x) * 4 + 3] > 128 }.count)
    }

    func testButtonsAndPlainChipsDrawThe34PointPill() throws {
        for selected in [false, true] {
            for glass in [false, true] {
                let button = Button {} label: { WorkspaceChipLabel(label: "Projects", isSelected: selected, trailingSymbol: "chevron.down") }
                    .buttonStyle(WorkspaceChipStyle(isSelected: selected, isGlass: glass))
                XCTAssertEqual(try pillHeight(button), 34, accuracy: 0.6)
                XCTAssertEqual(try pillHeight(RNCompactChip(label: "Projects", isSelected: selected, isGlass: glass)), 34, accuracy: 0.6)
            }
        }
    }

    /// Glass inside a Menu (its label or its button style), or a glass group around menus, brings the tall chip back.
    func testMenusGetTheirPillFromBehind() throws {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Sources")
        func source(_ path: String) throws -> String { try String(contentsOf: root.appendingPathComponent(path), encoding: .utf8) }
        let chips = try source("Navigation/WorkspaceCardPrimitives.swift")
        let style = try XCTUnwrap(chips.components(separatedBy: "struct WorkspaceChipMenuStyle").last?.components(separatedBy: "\n}\n").first)
        XCTAssertFalse(style.contains("WorkspaceChipSurface"), "the style of the Menu draws no pill")
        let menu = try XCTUnwrap(chips.components(separatedBy: "struct WorkspaceChipMenuModifier").last?.components(separatedBy: "\n}\n").first)
        let behind = try XCTUnwrap(menu.components(separatedBy: ".background {").last)
        XCTAssertTrue(menu.contains(".background {") && behind.contains("WorkspaceChipSurface("), "the pill is behind the Menu")
        let requests = try source("Features/PRs/PullRequestsListFiltersView.swift")
        XCTAssertEqual(requests.components(separatedBy: ".workspaceChipMenu(").count - 1, 7)
        XCTAssertFalse(requests.contains("glassEffect"))
        XCTAssertFalse(requests.contains("WorkspaceGlassGroup"))
        let threads = try source("Features/Threads/List/ThreadsFilterRow.swift")
        XCTAssertTrue(threads.contains(".workspaceChipMenu("))
        XCTAssertFalse(threads.contains("RNCompactChip"))
        for path in ["Features/Threads/List/ThreadsTerminalsView.swift", "Features/Artifacts/ArtifactsBrowserView.swift", "Features/Issues/ForgeIssuesListView.swift"] {
            XCTAssertTrue(try source(path).contains("WorkspaceChipStyle("), path)
        }
    }
}
