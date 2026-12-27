import ImageIO
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// The quote block in the composer and in a sent message, for the bot chat and a thread, Light and Dark. Set GOAT_SNAPSHOT_DIR to
/// write the PNGs.
@MainActor
final class QuotedReplyRenderTests: XCTestCase {
    private static let palettes: [(GoatColorPalette, ColorScheme, String)] = [(.light, .light, "light"), (.dark, .dark, "dark")]
    private static let excerpt = "The login failed because the stored date was read in local time, so a fresh token looked expired. The date is now "
        + "kept in UTC, and the three sign-in tests pass again on both machines. The release notes name the change."
    private let quote = GoatQuotedMessage(excerpt: excerpt, messageId: "m2", authorLabel: "Mina", authorKind: "bot")

    func testTheQuoteCanBeReadOnEverySurface() {
        for (palette, _, name) in Self.palettes {
            let bot = GoatBotPersonMessageColors(palette: palette)
            let surfaces: [(String, GoatQuoteBlockView.Style, GoatHexColor)] = [
                ("bot bubble", .sent(ink: bot.inkHex, fill: bot.fillHex), bot.fillHex),
                ("thread bubble", .sent(ink: palette.foreground, fill: ThreadRNFeedStyle.userBubble(for: palette)), ThreadRNFeedStyle.userBubble(for: palette)),
                ("composer", .composer, ComposerCapsuleStyle.resolved(for: palette).surface),
                ("frosted composer", .composer, ComposerCapsuleStyle.resolved(for: palette).frostedEffectiveSurface),
            ]
            for (surface, style, fill) in surfaces {
                let ink = GoatQuoteBlockView.quietInk(style, palette: palette)
                XCTAssertGreaterThanOrEqual(ink.contrastRatio(against: fill), 4.5, "\(surface) \(name)")
            }
        }
    }

    func testAQuoteWithoutAnAuthorHasAName() {
        let old = GoatQuotedMessage(excerpt: "Hi")
        XCTAssertEqual(old.shownAuthor(Locale(identifier: "ko")), "인용한 메시지")
        XCTAssertEqual(GoatQuoteL10n.removeQuote(Locale(identifier: "ko")), "인용 취소")
        XCTAssertEqual(quote.shownAuthor(Locale(identifier: "ko")), "Mina")
    }

    func testBotChatPictures() async throws {
        let model = await GoatBotFullTestHarness.loaded(ScriptedGoatBotService())
        model.composerText = "Does that also fix the iPad?"
        model.composerQuote = quote
        var sent = GoatBotChatRow(id: "u", kind: .user, text: "Does that also fix the iPad?", createdAt: GoatBotFullFixtures.referenceDate)
        sent.quote = quote
        let old = GoatBotChatRow(
            id: "o", kind: .user, text: "> **Fixed** the [login](https://example.invalid).\n\nAnd on Friday?", createdAt: GoatBotFullFixtures.referenceDate
        )
        try write("bot-composer") { GoatBotComposerBar(viewModel: model, staticLayout: true) }
        try write("bot-sent") {
            GoatBotUserBubbleView(row: sent, position: .single, maxWidth: 300, viewModel: model)
            GoatBotUserBubbleView(row: old, position: .single, maxWidth: 300, viewModel: model)
        }
        model.cancelAllTasks()
    }

    func testThreadPictures() async throws {
        let screen = try await SlowNetHost().screen()
        await screen.load()
        screen.draftText = "Does that also fix the iPad?"
        screen.composerQuote = quote
        var sent = ThreadMessageItem(id: "u", role: .user, authorLabel: "You", body: "Does that also fix the iPad?", timestampLabel: "", isStreaming: false)
        sent.quote = quote
        #if os(iOS)
        try await writeOnScreen("thread-composer") { ThreadComposerBarView(viewModel: screen) {} }
        #endif
        try write("thread-sent", isThread: true) {
            ThreadMessageCardView(message: sent, streamingTail: nil, askDraftText: .constant(""), onResolveApproval: { _, _ in }, onAnswerAsk: { _, _ in })
        }
        try write("composer-large-text", type: .accessibility2) { GoatComposerQuoteView(quote: quote) {} }
    }

    private func write<V: View>(_ name: String, type: DynamicTypeSize = .large, isThread: Bool = false, @ViewBuilder _ content: () -> V) throws {
        for (palette, scheme, suffix) in Self.palettes {
            let view = VStack(alignment: .trailing, spacing: 12) { content() }
                .padding(16)
                .frame(width: 393, alignment: .topTrailing)
                .fixedSize(horizontal: false, vertical: true)
                .background((isThread ? ThreadRNFeedStyle.threadCanvas(for: palette) : palette.screen).color)
                .environment(\.goatPalette, palette)
                .environment(\.colorScheme, scheme)
                .environment(\.dynamicTypeSize, type)
                .environment(\.threadFeedStaticRendering, true)
                .environment(\.goatBotHeadlessRender, true)
            let renderer = ImageRenderer(content: view)
            renderer.scale = 2
            let image = try XCTUnwrap(renderer.cgImage, "\(name) \(suffix)")
            XCTAssertGreaterThan(image.height, 120, name)
            try save(image, "\(name)-\(suffix)")
        }
    }

    private func save(_ image: CGImage, _ name: String) throws {
        XCTAssertGreaterThan(try inkShare(image), 0.01, "\(name) is blank")
        guard let folder = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !folder.isEmpty else { return }
        try FileManager.default.createDirectory(atPath: folder, withIntermediateDirectories: true)
        let url = URL(fileURLWithPath: folder).appendingPathComponent("quote-\(name).png")
        let destination = try XCTUnwrap(CGImageDestinationCreateWithURL(url as CFURL, "public.png" as CFString, 1, nil))
        CGImageDestinationAddImage(destination, image, nil)
        XCTAssertTrue(CGImageDestinationFinalize(destination))
    }

    /// The share of pixels far from the most common brightness, which is that of the surface.
    private func inkShare(_ image: CGImage) throws -> Double {
        let width = image.width, height = image.height
        var pixels = [UInt8](repeating: 0, count: width * height)
        let context = try XCTUnwrap(CGContext(
            data: &pixels, width: width, height: height, bitsPerComponent: 8, bytesPerRow: width, space: CGColorSpaceCreateDeviceGray(),
            bitmapInfo: CGImageAlphaInfo.none.rawValue
        ))
        context.draw(image, in: CGRect(x: 0, y: 0, width: width, height: height))
        var counts = [Int](repeating: 0, count: 256)
        for pixel in pixels { counts[Int(pixel)] += 1 }
        let surface = counts.indices.max { counts[$0] < counts[$1] } ?? 0
        return Double(pixels.count { abs(Int($0) - surface) > 60 }) / Double(pixels.count)
    }

    #if os(iOS)
    /// For views that only a window can draw.
    private func writeOnScreen<V: View>(_ name: String, @ViewBuilder _ content: () -> V) async throws {
        for (palette, scheme, suffix) in Self.palettes {
            let view = VStack { Spacer(); content() }
                .background(palette.screen.color).environment(\.goatPalette, palette).environment(\.colorScheme, scheme)
            let controller = UIHostingController(rootView: view)
            controller.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
            controller.safeAreaRegions = []
            let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 393, height: 260))
            window.rootViewController = controller
            window.makeKeyAndVisible()
            controller.view.frame = window.bounds
            controller.view.layoutIfNeeded()
            // discipline-allow: test-fixed-sleep layout settles before a headless render; no child process or deadline
            try await Task.sleep(for: .milliseconds(350))
            let format = UIGraphicsImageRendererFormat()
            format.scale = 2
            let image = UIGraphicsImageRenderer(size: window.bounds.size, format: format).image { controller.view.layer.render(in: $0.cgContext) }
            window.isHidden = true
            try save(try XCTUnwrap(image.cgImage), "\(name)-\(suffix)")
        }
    }

    // MARK: VoiceOver

    /// One element for the quote, and a separate close button that is large enough to tap.
    func testTheQuoteIsOneElementAndItsCloseButtonAnother() async throws {
        let bot = await GoatBotFullTestHarness.loaded(ScriptedGoatBotService())
        bot.composerQuote = quote
        let thread = try await SlowNetHost().screen()
        await thread.load()
        thread.composerQuote = quote
        let spoken = "Quoted message, Mina, " + Self.excerpt
        for (name, view) in [
            ("bot", AnyView(GoatBotComposerBar(viewModel: bot, staticLayout: false))), ("thread", AnyView(ThreadComposerBarView(viewModel: thread) {})),
        ] {
            let screen = Build23Screen(view)
            await screen.settle { screen.elements.contains { $0.accessibilityLabel == "Remove quote" } }
            XCTAssertEqual(screen.elements.filter { $0.accessibilityLabel == spoken }.count, 1, name)
            let close = try XCTUnwrap(screen.elements.first { $0.accessibilityLabel == "Remove quote" }, name)
            XCTAssertGreaterThanOrEqual(close.accessibilityFrame.width, 44, name)
            XCTAssertGreaterThanOrEqual(close.accessibilityFrame.height, 44, name)
            XCTAssertTrue(close.accessibilityActivate(), name)
            await screen.settle { !screen.elements.contains { $0.accessibilityLabel == spoken } }
            XCTAssertFalse(screen.elements.contains { $0.accessibilityLabel == spoken }, name)
            screen.close()
        }
        XCTAssertNil(bot.composerQuote)
        XCTAssertNil(thread.composerQuote)
        bot.cancelAllTasks()
    }
    #endif
}
