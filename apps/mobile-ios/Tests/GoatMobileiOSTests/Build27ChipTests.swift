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

    /// Glass on the label of a Menu, or a glass group around menus, brings the tall chip back.
    func testMenusGetTheirPillFromTheStyle() throws {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Sources")
        func source(_ path: String) throws -> String { try String(contentsOf: root.appendingPathComponent(path), encoding: .utf8) }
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

    #if os(iOS)
    /// The real glass, in a window. Button and Menu chips cover the same rows.
    func testGlassButtonsAndMenusHaveTheSameHeightOnScreen() async throws {
        func label(_ text: String) -> some View { WorkspaceChipLabel(label: text, trailingSymbol: "chevron.down") }
        let row = HStack(spacing: 8) {
            Button {} label: { label("Projects") }.buttonStyle(WorkspaceChipStyle(isGlass: true))
            Menu { Button("One") {} } label: { label("Projects") }.workspaceChipMenu(isGlass: true)
        }
        .padding(20)
        .background(Color(red: 0.1, green: 0.5, blue: 0.9))
        .environment(\.goatPalette, .light)
        let host = UIHostingController(rootView: row)
        let scene = UIApplication.shared.connectedScenes.first as? UIWindowScene
        let window = scene.map(UIWindow.init(windowScene:)) ?? UIWindow(frame: CGRect(x: 0, y: 0, width: 390, height: 200))
        window.rootViewController = host
        window.isHidden = false
        window.layoutIfNeeded()
        try await Task.sleep(for: .seconds(1))
        let shot = XCTAttachment(image: UIGraphicsImageRenderer(bounds: window.bounds).image { _ in
            window.drawHierarchy(in: window.bounds, afterScreenUpdates: true)
        })
        shot.lifetime = .keepAlways
        add(shot)
        let fitted = host.sizeThatFits(in: CGSize(width: 390, height: 200))
        XCTAssertEqual(fitted.height, 84, accuracy: 0.5, "a 44 pt touch area and the padding of this test")
    }
    #endif
}
