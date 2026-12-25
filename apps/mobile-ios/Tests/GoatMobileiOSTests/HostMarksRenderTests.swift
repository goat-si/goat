import SwiftUI
import XCTest
#if canImport(UIKit)
import UIKit
#endif
@testable import GoatMobileiOSCore

/// Headless renders of marks and arranged thread rows from an appearance as the computer sends it, in Light and Dark. Only the
/// feed's own text view draws the shapes, so their colors are counted on a simulator and not on a Mac. Set
/// THREAD_FEED_EVIDENCE_DIR (TEST_RUNNER_THREAD_FEED_EVIDENCE_DIR on a simulator) to keep the PNGs.
@MainActor
final class HostMarksRenderTests: XCTestCase {
    private static func look(shape: String, layout: String = "{}") throws -> HostLook {
        try XCTUnwrap(HostLook(json: ##"""
        {"appearance":{"themeMode":"system","themeId":"grove-notes","layout":\##(layout),"environmentTheme":{"id":"grove-notes","label":"Grove notes",
        "appearance":"light","colors":{"canvas":"#f4faf6","surface":"#f4faf6","surfaceRaised":"#ffffff","text":"#13251b","border":"#cfe0d5"},
        "variants":{"dark":{"canvas":"#0f1a14","surface":"#17251d","surfaceRaised":"#1f3127","text":"#e6f3ea","border":"#2d4437"}},
        "css":"body{display:none}","marks":{"shape":"\##(shape)","intensity":"high","ranks":{"1":"#1d6b45"}}}}}
        """##))
    }

    private static let reply = """
    ## Release check

    The build is :mark[ready to ship]{rank=1 tone=good}. :mark[배포는 오늘 오후 3시]{rank=2}에 시작합니다.

    - :mark[Two **flaky** tests]{rank=1 tone=warn} need a look
    - :mark[Rollback needs [a manual step](https://goat.si)]{rank=1 tone=danger}

    > :mark[Rule]{rank=1} in a quote, :mark[a detail]{rank=3} beside it

    Code stays as typed: \u{60}:mark[x]{rank=1}\u{60}

    | Check | Result |
    | --- | --- |
    | Tests | :mark[passed]{rank=1 tone=good} |
    | Size | :mark[+4 MB]{rank=2 tone=warn} |
    """

    private func write<V: View>(_ name: String, height: CGFloat, look: HostLook, @ViewBuilder _ content: () -> V) throws -> [CGImage] {
        try [(ColorScheme.light, "light"), (.dark, "dark")].map { scheme, suffix in
            let own = try XCTUnwrap(scheme == .dark ? look.dark : look.light)
            let palette = own.drawingMarks(try XCTUnwrap(scheme == .dark ? look.darkMarks : look.lightMarks))
            let size = CGSize(width: 393, height: height)
            let view = VStack(alignment: .leading, spacing: 0) { content(); Spacer(minLength: 0) }
                .frame(width: size.width, height: size.height, alignment: .topLeading)
                .background(palette.screen.color)
                .environment(\.goatPalette, palette)
                .environment(\.threadRowSlots, look.rowSlots)
                .environment(\.colorScheme, scheme)
            let image = try Self.image(view, size: size, scheme: scheme)
            if let directory = ProcessInfo.processInfo.environment["THREAD_FEED_EVIDENCE_DIR"] {
                let url = URL(fileURLWithPath: directory).appendingPathComponent("headless-ios-\(name)-\(suffix).png")
                let destination = try XCTUnwrap(CGImageDestinationCreateWithURL(url as CFURL, "public.png" as CFString, 1, nil))
                CGImageDestinationAddImage(destination, image, nil)
                XCTAssertTrue(CGImageDestinationFinalize(destination))
            }
            return image
        }
    }

    private static func image<V: View>(_ view: V, size: CGSize, scheme: ColorScheme) throws -> CGImage {
        #if canImport(UIKit)
        let controller = UIHostingController(rootView: view)
        controller.safeAreaRegions = []
        let window = UIWindow(frame: CGRect(origin: .zero, size: size))
        window.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
        window.rootViewController = controller
        window.makeKeyAndVisible()
        controller.view.frame = window.bounds
        controller.view.layoutIfNeeded()
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.4))
        controller.view.layoutIfNeeded()
        defer { window.isHidden = true }
        let format = UIGraphicsImageRendererFormat()
        format.scale = 3
        format.opaque = true
        let image = UIGraphicsImageRenderer(size: size, format: format).image { controller.view.layer.render(in: $0.cgContext) }
        return try XCTUnwrap(image.cgImage)
        #else
        // ImageRenderer draws a placeholder in place of a thread row on macOS 27.2.
        return try XCTUnwrap(paritySnapshot(view.environment(\.threadFeedStaticRendering, true), scale: 3))
        #endif
    }

    /// How many pixels have this color.
    private func count(_ color: GoatHexColor, in image: CGImage) throws -> Int {
        let context = try XCTUnwrap(CGContext(
            data: nil, width: image.width, height: image.height, bitsPerComponent: 8, bytesPerRow: image.width * 4,
            space: try XCTUnwrap(CGColorSpace(name: CGColorSpace.sRGB)), bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue
        ))
        context.draw(image, in: CGRect(x: 0, y: 0, width: image.width, height: image.height))
        let bytes = try XCTUnwrap(context.data).assumingMemoryBound(to: UInt8.self)
        func isNear(_ a: UInt8, _ b: UInt8) -> Bool { abs(Int(a) - Int(b)) <= 6 }
        return (0..<image.width * image.height).count {
            isNear(bytes[$0 * 4], color.red) && isNear(bytes[$0 * 4 + 1], color.green) && isNear(bytes[$0 * 4 + 2], color.blue)
        }
    }

    func testAReplyWithMarksInTheComputersTheme() throws {
        let images = try write("marks-reply", height: 390, look: Self.look(shape: "highlighter")) {
            ThreadMarkdownRendererView(markdown: Self.reply).padding(16)
        }
        #if canImport(UIKit)
        for (image, isDark) in zip(images, [false, true]) {
            for tone in [InlineMark.Tone.good, .warn, .danger] {
                XCTAssertGreaterThan(try count(GoatMarkTheme.stockColor(tone, isDark: isDark), in: image), 1500, "\(tone.name) is not drawn, dark: \(isDark)")
            }
            XCTAssertGreaterThan(try count(GoatHexColor(hex: 0x1D6B45), in: image), 400, "the theme's own rank color")
        }
        #else
        XCTAssertEqual(images.count, 2)
        #endif
    }

    func testEveryShapeIsDrawn() throws {
        for shape in ["highlighter", "plate", "band", "pill", "underline"] {
            let images = try write("marks-\(shape)", height: 110, look: Self.look(shape: shape)) {
                ThreadMarkdownRendererView(markdown: "\(shape): the result is :mark[ready to ship today, on both phones and tablets]{rank=1 tone=good}, with :mark[one note]{rank=2 tone=warn}.").padding(16)
            }
            #if canImport(UIKit)
            for (image, isDark) in zip(images, [false, true]) {
                XCTAssertGreaterThan(try count(GoatMarkTheme.stockColor(.good, isDark: isDark), in: image), 300, "\(shape), dark: \(isDark)")
            }
            #else
            XCTAssertEqual(images.count, 2)
            #endif
        }
    }

    func testThreadRowsInTheComputersArrangement() throws {
        let layout = #"{"sidebarRowSlots":{"top":["projectIcon","projectName","spacer","time"],"middle":["title:wrap"],"bottom":["environment:wide","spacer","terminals","pullRequest","agents"],"hidden":["branch"]}}"#
        let arranged = try Self.look(shape: "plate", layout: layout)
        XCTAssertNotNil(arranged.rowSlots)
        let today = try write("rows-today", height: 230, look: Self.look(shape: "plate")) { rows }
        let slotted = try write("rows-arranged", height: 290, look: arranged) { rows }
        XCTAssertEqual(today.count + slotted.count, 4)
        // Approval shows although no slot names a status.
        XCTAssertGreaterThan(try count(try XCTUnwrap(arranged.light).warning, in: slotted[0]), 60)
    }

    @ViewBuilder
    private var rows: some View {
        let link = ThreadLinkedPullRequestRecord(
            environmentId: "studio", projectId: "p", repository: "goat-si/goat", number: 7244, url: "https://github.com/goat-si/goat/pull/7244", state: .open
        )
        ForEach(Array([
            ("Bring marks and row slots to the phone apps", ThreadListStatus.ready), ("Check the release notes before Friday", .approval), ("Sort the crash reports", .working),
        ].enumerated()), id: \.offset) { index, item in
            let thread = ThreadSummary(
                id: "t\(index)", title: item.0, projectName: "goat", machineName: "Mac Studio", previewText: "", runState: item.1.runState,
                unreadCount: 0, isPinned: index == 0, machineID: "studio", status: item.1, updatedAt: Date(timeIntervalSinceNow: -720), providerID: "claudeAgent"
            )
            ThreadRowView(
                row: ThreadListRowModel(thread: thread, lifecycle: ThreadListLifecycle(), variant: .card, snoozed: false, pinned: index == 0, canMoveUp: false, canMoveDown: false),
                swipe: ThreadRowSwipe(primary: nil, snooze: nil), menu: [], showsPreview: false, snoozeWakeLabel: nil,
                pullRequest: index == 0 ? ThreadRowPullRequest.resolve(for: thread, links: [link], canOpen: { _ in true }) : nil,
                onOpen: {}, onAction: { _ in }
            )
        }
    }
}
