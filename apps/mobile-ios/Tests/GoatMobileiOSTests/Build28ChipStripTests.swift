import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 28: the shadows of a chip strip fade out, and a pressed menu chip dims as one piece.
@MainActor
final class Build28ChipStripTests: XCTestCase {
    private func source(_ path: String) throws -> String {
        try String(contentsOf: URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().appendingPathComponent("Sources").appendingPathComponent(path), encoding: .utf8)
    }

    func testTheThreadAndPullRequestStripsDoNotCutTheShadowsOfTheirChips() throws {
        for path in ["Features/Threads/List/ThreadsFilterRow.swift", "Features/PRs/PullRequestsListFiltersView.swift"] {
            let text = try source(path)
            XCTAssertEqual(
                text.components(separatedBy: "ScrollView(.horizontal").count - 1,
                text.components(separatedBy: ".workspaceChipStripShadows()").count - 1, path
            )
        }
        let strip = try XCTUnwrap(
            source("Navigation/WorkspaceCardPrimitives.swift").components(separatedBy: "func workspaceChipStripShadows()").last?
                .components(separatedBy: "\n    }\n").first
        )
        XCTAssertTrue(strip.contains("scrollClipDisabled()"), "the scroll view cuts a shadow at its own edge")
        XCTAssertTrue(strip.contains(".zIndex(1)"), "the list below is drawn later and would cover the shadow")
    }

    /// The strip sits in a stack with an opaque list after it, and Pull requests puts padding around it first.
    func testWhatHangsBelowAStripIsDrawnOverTheListAfterIt() throws {
        let strip = Color.black.frame(width: 40, height: 40).padding(.bottom, -20).workspaceChipStripShadows().padding(.bottom, 0)
        let renderer = ImageRenderer(content: VStack(spacing: 0) {
            strip
            Color.white.frame(width: 40, height: 40)
        })
        let image = try XCTUnwrap(renderer.cgImage)
        XCTAssertEqual(try brightness(image, y: 0.5), 0, accuracy: 0.1, "inside the 20 points that hang over the list")
        XCTAssertEqual(try brightness(image, y: 0.9), 1, accuracy: 0.1, "the list itself")
    }

    private func brightness(_ image: CGImage, y: CGFloat) throws -> CGFloat {
        var pixel = [UInt8](repeating: 0, count: 4)
        let context = try XCTUnwrap(CGContext(
            data: &pixel, width: 1, height: 1, bitsPerComponent: 8, bytesPerRow: 4, space: CGColorSpaceCreateDeviceRGB(),
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ))
        let height = CGFloat(image.height)
        context.draw(image, in: CGRect(x: -CGFloat(image.width) / 2, y: -(height * (1 - y)).rounded(), width: CGFloat(image.width), height: height))
        return CGFloat(pixel[0]) / 255
    }

    func testAPressedMenuChipDimsItsPillWithItsWords() throws {
        XCTAssertEqual(WorkspaceChipMetrics.opacity(isEnabled: true, isPressed: false), 1)
        XCTAssertEqual(WorkspaceChipMetrics.opacity(isEnabled: true, isPressed: true), 0.72)
        XCTAssertEqual(WorkspaceChipMetrics.opacity(isEnabled: false, isPressed: true), 0.45)

        let chips = try source("Navigation/WorkspaceCardPrimitives.swift")
        func type(_ name: String) throws -> String {
            try XCTUnwrap(chips.components(separatedBy: "struct \(name)").last?.components(separatedBy: "\n}\n").first)
        }
        let words = try type("WorkspaceChipMenuStyle")
        XCTAssertFalse(words.contains(".opacity("), "dimming the words alone leaves the pill as it was")
        XCTAssertTrue(words.contains("onChange(of: configuration.isPressed, initial: true)"))
        let pill = try XCTUnwrap(type("WorkspaceChipMenuModifier").components(separatedBy: ".background {").last)
        XCTAssertEqual(pill.components(separatedBy: "            .opacity(").count - 1, 1)
        XCTAssertTrue(pill.contains("}\n            .opacity(WorkspaceChipMetrics.opacity("), "after the background, so it covers both")
    }

    /// Views, Filters, Environment, State, Involvement, Labels and Author, idle and set.
    func testAllSevenPullRequestMenusAre34PointsHighIn44() throws {
        let menus: [(title: String, icon: String?)] = [
            ("Views", nil), ("Filters", "line.3.horizontal.decrease"), ("All environments", nil), ("Open", nil),
            ("Involved", nil), ("Labels", nil), ("Author", nil),
        ]
        for menu in menus {
            for active in [false, true] {
                let chip = Menu {
                    Button("Choice") {}
                } label: {
                    PullRequestFilterMenuChipLabel(title: menu.title, leadingSystemImage: menu.icon, isActive: active)
                }.workspaceChipMenu(isSelected: active, isGlass: true)
                let renderer = ImageRenderer(
                    content: chip.environment(\.goatPalette, .light).environment(\.reviewForceMaterialFallback, true)
                )
                renderer.scale = 4
                let image = try XCTUnwrap(renderer.cgImage)
                XCTAssertEqual(CGFloat(image.height) / 4, 44, accuracy: 0.5, menu.title)
                XCTAssertEqual(try Build27ChipTests.rows(image) / 4, 34, accuracy: 0.6, menu.title)
            }
        }
        let text = try source("Features/PRs/PullRequestsListFiltersView.swift")
        // The two Menus inside a menu and the four of the Filters menu are rows, so the chips are counted by their labels.
        XCTAssertEqual(text.components(separatedBy: "PullRequestFilterMenuChipLabel(").count - 1, 7)
        XCTAssertEqual(text.components(separatedBy: ".workspaceChipMenu(").count - 1, 7)
        XCTAssertEqual(text.components(separatedBy: ", isGlass: true)").count - 1, 7)
    }
}
