import Foundation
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
}
