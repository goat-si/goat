import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// The two zones of the skill menus, and the apps, windows, tabs and recent picks of `@`.
final class ComposerSkillZonesTests: XCTestCase {
    private func trigger(_ text: String) throws -> ComposerTrigger { try XCTUnwrap(detectComposerTrigger(text: text, cursorUTF16: text.utf16.count)) }

    func testATabOfTheAgentIsOfferedAndSentWithItsAddress() throws {
        var list = LiveBrowserTabList()
        _ = list.apply(tabID: "t.1", owner: .agent, sequence: 1, closed: false, subID: "s", title: "Docs [beta]", url: "https://goat.dev/a_(b)")
        _ = list.apply(tabID: "t.2", owner: .person, sequence: 1, closed: false, subID: "s", title: "Bank", url: "https://bank.example")
        let registry = ComposerTabMentionRegistry()
        let candidates = ComposerMentionSource.tabCandidates(list.tabs, scope: "thr", registry: registry)
        XCTAssertEqual(candidates.map(\.title), ["Docs [beta]"], "The tab of a person is not offered")
        XCTAssertNil(list.tabs.last?.url)
        XCTAssertTrue(ComposerMentionSource.rows(trigger: try trigger("@"), candidates: candidates).contains { $0.id == "category:tab" })
        XCTAssertFalse(ComposerMentionSource.rows(trigger: try trigger("@"), candidates: []).contains { $0.id == "category:tab" })
        guard case .insert(let link)? = ComposerMentionSource.rows(trigger: try trigger("@tab:"), candidates: candidates).first?.action else {
            return XCTFail("No link")
        }
        try requireSharedCore()
        func send(_ tabs: ComposerTabMentionRegistry) throws -> ComposerContextWire.Prepared { try ComposerContextWire.prepare("See \(link) now", tabs: tabs) }
        XCTAssertEqual(try send(registry).text, "See [Docs &#91;beta&#93;](https://goat.dev/a_%28b%29) now")
        XCTAssertEqual(try send(registry).contextRecords as? [[String: String]], [
            ["kind": "tab", "mentionId": ComposerTabMentionRegistry.mentionID(tabID: "t.1", scope: "thr"), "tabId": "t.1", "title": "Docs [beta]", "url": "https://goat.dev/a_(b)"],
        ])
        XCTAssertEqual(try send(ComposerTabMentionRegistry()).text, "See Docs (beta) now", "Without its address a tab is only a name")
    }

    func testTheTabsOfTwoThreadsAndLookalikeIDsStayApart() throws {
        try requireSharedCore()
        let registry = ComposerTabMentionRegistry()
        func link(_ id: String, _ scope: String) throws -> String {
            let tab = RemoteBrowserTab(id: id, owner: .agent, title: "T", url: "https://\(scope)-\(id.replacingOccurrences(of: ".", with: "0")).example")
            guard case .insert(let link)? = ComposerMentionSource.tabCandidates([tab], scope: scope, registry: registry).first?.action else { return "" }
            return link
        }
        let links = try [link("a.b", "one"), link("a_b", "one"), link("a.b", "two")]
        let sent = try links.map { try ComposerContextWire.prepare($0, tabs: registry).text }
        XCTAssertEqual(sent, ["[T](https://one-a0b.example)", "[T](https://one-a_b.example)", "[T](https://two-a0b.example)"])
    }

    /// Opt-in PNGs (`TEST_RUNNER_GOAT_SNAPSHOT_DIR=<dir>` on an iOS Simulator run) of the two composers with references picked from their menus.
    @MainActor
    func testWriteComposersWithReferences() async throws {
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set TEST_RUNNER_GOAT_SNAPSHOT_DIR to write PNGs") // discipline-allow: test-unreasoned-skip it writes files for a person to look at, only when asked
        }
        let directory = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        func link(_ candidate: ComposerTriggerCandidate?) throws -> String {
            guard case .insert(let link)? = candidate?.action else { return try XCTUnwrap(nil, "The row puts no link in the draft") }
            return link
        }
        let window = ComposerDesktopWindow(id: "42", title: "Release notes")
        let safari = ComposerDesktopAppItem(id: "com.apple.Safari", name: "Safari", bundleID: "com.apple.Safari", aliases: [], running: true, alwaysAllowed: false, windows: [window])
        let browser = "[@Browser](capability:browser)", fix = "[Fix the login page](goat-thread://v1/thr-9)"
        let thread = ComposerMentionSource.appCandidates([safari])
        let task = NewTaskComposerTriggerLogic.appCandidates([NewTaskMentionApp(bundleID: "com.apple.Safari", name: "Safari")])
        let drafts: [(Build32ComposerModelNameTests.Composer, String)] = [
            (.thread, "Compare \(try link(thread.first)) and \(try link(thread.last))\nwith \(fix), then open it in \(browser)"),
            (.newTask, "Open \(try link(task.first)) and \(browser)\nand finish \(fix)"),
        ]
        for (composer, draft) in drafts {
            XCTAssertFalse(try ComposerContextWire.prepare(draft, for: composer == .thread ? .sendInput : .startThread).contextRecords.isEmpty)
            for scheme in [ColorScheme.light, .dark] {
                let view = try await Build32ComposerModelNameTests.view(composer, text: draft)
                try Build32ComposerModelNameTests.picture(view, height: 220, scheme: scheme)
                    .write(to: directory.appendingPathComponent("ios-composer-\(composer.rawValue)-\(scheme == .dark ? "dark" : "light").png"))
            }
        }
    }
}
