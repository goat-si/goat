import Foundation
import XCTest
@testable import GoatMobileiOSCore

final class S13aRemoteBrowserFloatTests: XCTestCase {
    func testACardPerOpenTabWhileTheThreadIsInFront() {
        var model = RemoteBrowserThreadFloatModel()
        var input = RemoteBrowserThreadFloatInput(threadKey: "one")
        model.update(input)
        XCTAssertTrue(model.cards.isEmpty)
        input.tabs = [.init(id: "a", owner: .agent)]
        model.update(input)
        XCTAssertEqual(model.cards.map(\.tabId), ["a"])
        input.tabs = []
        model.update(input)
        XCTAssertTrue(model.cards.isEmpty, "nothing is open")
        input.threadKey = "two"
        model.update(input)
        XCTAssertTrue(model.cards.isEmpty)
        input.tabs = [.init(id: "b", owner: .agent)]
        model.update(input)
        XCTAssertEqual(model.cards.count, 1)
        input.focused = false
        model.update(input)
        XCTAssertTrue(model.cards.isEmpty)
        input.focused = true
        input.foreground = false
        model.update(input)
        XCTAssertTrue(model.cards.isEmpty)
        input.foreground = true
        input.canRead = false
        model.update(input)
        XCTAssertTrue(model.cards.isEmpty)
    }

    func testFramesPrivacyDisconnectAndAgentCursor() {
        var model = RemoteBrowserThreadFloatModel()
        var input = RemoteBrowserThreadFloatInput(threadKey: "one")
        input.tabs = [.init(id: "a", owner: .agent), .init(id: "b", owner: .person)]
        input.ready = true
        input.machine = "Desk"
        let point = RemoteBrowserNormalizedPoint(x: 0.4, y: 0.7)
        let frame = RemoteBrowserFrame(tabId: "a", seq: 1, width: 2, height: 2, data: Data([1]), cursor: point)
        input.frames = ["a": frame, "b": frame]
        input.errors = ["a": "Oops"]
        model.update(input)
        XCTAssertEqual(model.cards[0].frame, frame)
        XCTAssertEqual(model.cards[0].cursor, point)
        XCTAssertEqual(model.cards[0].errorMessage, "Oops")
        XCTAssertEqual(model.cards[0].machine, "Desk")
        XCTAssertEqual(model.cards.map(\.tabId), ["a"], "the person's own tab gets no card (P0-4)")
        input.unavailable = ["a": .privacyCurtain]
        model.update(input)
        XCTAssertNil(model.cards[0].frame)
        XCTAssertTrue(model.cards[0].masked)
        input.unavailable = [:]
        input.connected = false
        model.update(input)
        XCTAssertTrue(model.cards.isEmpty)
        input.connected = true
        model.update(input)
        XCTAssertNil(model.cards[0].frame)
        input.frames["a"]?.seq = 2
        model.update(input)
        XCTAssertEqual(model.cards[0].frame?.seq, 2)
    }

    func testInvalidAndHiddenCursorNeverShown() {
        var model = RemoteBrowserThreadFloatModel()
        var input = RemoteBrowserThreadFloatInput(threadKey: "one")
        input.tabs = [.init(id: "a", owner: .agent)]
        input.ready = true
        input.frames = ["a": RemoteBrowserFrame(tabId: "a", seq: 1, width: 2, height: 2, data: Data(), cursor: .init(x: .nan, y: 0))]
        model.update(input)
        XCTAssertNil(model.cards[0].cursor)
        input.frames["a"]?.cursor = .init(x: 0.5, y: 0.5)
        input.frames["a"]?.cursorPhase = "hidden"
        model.update(input)
        XCTAssertNil(model.cards[0].cursor)
    }
}

#if canImport(SwiftUI)
import ImageIO
import SwiftUI

@MainActor
final class S13aRemoteBrowserFloatSnapshotTests: XCTestCase {
    func testRenderLightAndDark() throws {
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set GOAT_SNAPSHOT_DIR to render browser float snapshots")
        }
        let directory = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        var model = RemoteBrowserThreadFloatModel()
        var input = RemoteBrowserThreadFloatInput(threadKey: "snapshot")
        input.tabs = [.init(id: "tab", owner: .agent)]
        input.machine = "Mac"
        model.update(input)
        for (name, palette, scheme) in [("light", GoatColorPalette.light, ColorScheme.light), ("dark", .dark, .dark)] {
            let view = RemoteBrowserThreadFloat(model: model, onOpen: { _ in }, onRelease: { _ in }, onHide: { _ in })
                .environment(\.goatPalette, palette)
                .environment(\.colorScheme, scheme)
                .environment(\.remoteBrowserHeadlessRender, true)
            let renderer = ImageRenderer(content: view)
            renderer.scale = 2
            let image = try XCTUnwrap(renderer.cgImage)
            let url = directory.appendingPathComponent("browser-float-\(name).png")
            let destination = try XCTUnwrap(CGImageDestinationCreateWithURL(url as CFURL, "public.png" as CFString, 1, nil))
            CGImageDestinationAddImage(destination, image, nil)
            XCTAssertTrue(CGImageDestinationFinalize(destination))
        }
    }
}
#endif
