import ImageIO
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Headless evidence for GenUI cards in a reply, Light and Dark: every node type, the streaming skeleton, the dismissed bar,
/// the code-block fallback and a user bubble that keeps its fence. Set THREAD_FEED_EVIDENCE_DIR to write PNGs.
@MainActor
final class GenUiCardRenderTests: XCTestCase {
    static let displayCard = #"""
    {"version":1,"cardId":"display","title":"Release check","subtitle":"Build 482","dismissible":true,"root":{"type":"stack","id":"root","children":[
     {"type":"heading","id":"h","text":"Summary","level":2},
     {"type":"text","id":"t","text":"All gates passed on the release branch."},
     {"type":"text","id":"t2","text":"Updated 2 minutes ago","style":"caption"},
     {"type":"stack","id":"badges","direction":"horizontal","wrap":true,"gap":"compact","children":[
      {"type":"badge","id":"b1","label":"Ready"},{"type":"badge","id":"b2","label":"1 warning","tone":"danger"}]},
     {"type":"grid","id":"g","columns":2,"children":[
      {"type":"metric","id":"m1","label":"Tests","value":"2,543","delta":"+12"},{"type":"metric","id":"m2","label":"Size","value":"48.2","unit":"MB"}]},
     {"type":"progress","id":"p","value":72,"label":"Rollout"},
     {"type":"key_value","id":"kv","items":[{"key":"Branch","value":"release/7.2","mono":true},{"key":"Owner","value":"Mobile"}]},
     {"type":"callout","id":"c","title":"Heads up","body":"One flaky test was retried.","tone":"danger"},
     {"type":"list","id":"l","style":"checklist","items":[{"text":"Build","checked":true},{"text":"Sign"}]},
     {"type":"divider","id":"d","label":"Details"},
     {"type":"table","id":"tb","columns":[{"key":"n","label":"Suite"},{"key":"c","label":"Count","align":"end","numeric":true}],
      "rows":[["Feed","412"],["GenUI","96"]],"caption":"Per suite"},
     {"type":"code","id":"code","code":"swift test -j 4","language":"sh"}]}}
    """#

    static let inputCard = #"""
    {"version":1,"cardId":"inputs","title":"Deploy settings","initialState":{"env":"staging","notify":true,"replicas":3,"note":"","region":"eu"},
     "intents":{"apply":{"kind":"set_state","stateKey":"notify","value":false},"reset":{"kind":"reset_state"},
      "copy":{"kind":"copy_text","textTemplate":"{{env}}"},"send":{"kind":"send_prompt","promptTemplate":"Deploy {{env}}"},
      "open":{"kind":"open_file","relativePath":"docs/deploy.md"}},
     "root":{"type":"stack","id":"root","children":[
      {"type":"tabs","id":"tabs","tabs":[{"id":"basic","label":"Basic","children":[
        {"type":"select","id":"sel","label":"Environment","stateKey":"env","options":[{"value":"staging","label":"Staging"},{"value":"prod","label":"Production","description":"Needs approval"}]},
        {"type":"radio_group","id":"r","label":"Region","stateKey":"region","options":[{"value":"eu","label":"Europe"},{"value":"us","label":"United States"}]}]},
       {"id":"adv","label":"Advanced","children":[{"type":"spacer","id":"sp"},{"type":"text","id":"advt","text":"Nothing here yet."}]}]},
      {"type":"toggle","id":"tg","label":"Notify the channel","stateKey":"notify","description":"Posts when the rollout ends"},
      {"type":"slider","id":"sl","label":"Replicas","stateKey":"replicas","min":1,"max":10,"step":1},
      {"type":"text_input","id":"ti","label":"Note","stateKey":"note","placeholder":"Optional"},
      {"type":"section","id":"sec","title":"Actions","collapsible":true,"children":[
       {"type":"stack","id":"btns","direction":"horizontal","wrap":true,"gap":"compact","children":[
        {"type":"button","id":"b1","label":"Apply","intentId":"apply","variant":"primary"},
        {"type":"button","id":"b2","label":"Reset","intentId":"reset","variant":"ghost"},
        {"type":"button","id":"b3","label":"Copy env","intentId":"copy"},
        {"type":"button","id":"b4","label":"Send","intentId":"send"},
        {"type":"button","id":"b5","label":"Open doc","intentId":"open","variant":"danger"}]}]}]}}
    """#

    private func fence(_ body: String, info: String = "genui") -> String { "\u{60}\u{60}\u{60}\(info)\n\(body)\n\u{60}\u{60}\u{60}" }

    private func write<V: View>(_ name: String, _ content: () -> V) throws {
        for (palette, scheme, suffix) in [(GoatColorPalette.light, ColorScheme.light, "light"), (GoatColorPalette.dark, ColorScheme.dark, "dark")] {
            let view = content()
                .padding(16)
                .frame(width: 393, alignment: .topLeading)
                .fixedSize(horizontal: false, vertical: true)
                .background(ThreadRNFeedStyle.threadCanvas(for: palette).color)
                .environment(\.goatPalette, palette)
                .environment(\.colorScheme, scheme)
                .environment(\.threadFeedStaticRendering, true)
                .environment(\.genUiWindowWidth, 393)
            let renderer = ImageRenderer(content: view)
            renderer.scale = 3
            let image = try XCTUnwrap(renderer.cgImage, "\(name) \(suffix)")
            XCTAssertGreaterThan(image.height, 150)
            if let dir = ProcessInfo.processInfo.environment["THREAD_FEED_EVIDENCE_DIR"] {
                let url = URL(fileURLWithPath: dir).appendingPathComponent("headless-genui-\(name)-\(suffix).png")
                let destination = try XCTUnwrap(CGImageDestinationCreateWithURL(url as CFURL, "public.png" as CFString, 1, nil))
                CGImageDestinationAddImage(destination, image, nil)
                XCTAssertTrue(CGImageDestinationFinalize(destination))
            }
        }
    }

    func testTheFixturesAreValidCards() {
        for card in [Self.displayCard, Self.inputCard] {
            if case .failure(let failure) = GenUiValidator.parse(card) { XCTFail("\(failure)") }
        }
    }

    /// Layout and display nodes: stack, grid, divider, heading, text, badge, metric, key_value, table, code, progress,
    /// callout and list, in a reply with its title, subtitle and Dismiss.
    func testDisplayNodes() throws {
        try write("display-nodes") {
            ThreadMarkdownRendererView(markdown: "The release check:\n\n" + fence(Self.displayCard))
                .environment(\.genUiHost, GenUiHostActions(openFile: { _, _ in }))
        }
    }

    /// Inputs: tabs, select, radio group, toggle, slider, text input, a collapsible section and every button variant. In a
    /// thread reply only open_file has a host action, so Send renders disabled.
    func testInputNodes() throws {
        try write("input-nodes") {
            ThreadMarkdownRendererView(markdown: fence(Self.inputCard, info: "interactive-card"))
                .environment(\.genUiHost, GenUiHostActions(openFile: { _, _ in }))
        }
    }

    /// Streaming: a titled card whose JSON has not parsed yet shows "Plan - Preparing".
    func testStreamingSkeleton() throws {
        let markdown = "Working on it.\n\n\u{60}\u{60}\u{60}genui title=\"Plan\"\n{\"version\":1,\"cardId\":"
        try write("streaming") {
            ThreadMarkdownRendererView(blocks: MarkdownBlockParser.parse(markdown), trailingFenceOpen: true)
                .environment(\.genUiHost, GenUiHostActions())
        }
    }

    /// A dismissed card keeps its title and Restore.
    func testDismissedBar() throws {
        try write("dismissed") {
            GenUiDismissedBarView(label: "Release check", restoreLabel: GenUiCardCopy().restoreLabel, enabled: true) {}
        }
    }

    /// A settled card that does not validate shows its fence as a code block; a user bubble never draws a card.
    func testFallbackAndUserBubble() throws {
        let invalid = #"{"version":2,"cardId":"x","root":{"type":"text","id":"t","text":"x"}}"#
        try write("fallback-and-user-bubble") {
            VStack(alignment: .leading, spacing: 16) {
                ThreadMarkdownRendererView(markdown: fence(invalid)).environment(\.genUiHost, GenUiHostActions())
                ThreadMarkdownRendererView(markdown: fence(Self.displayCard))
            }
        }
    }
}

