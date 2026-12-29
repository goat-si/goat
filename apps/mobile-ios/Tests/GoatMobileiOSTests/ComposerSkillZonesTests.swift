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
        func send(_ tabs: ComposerTabMentionRegistry) -> PreparedComposerSendPayload {
            ComposerContextSerializer.prepareForSend(text: "See \(link) now", currentEnvironmentID: nil, threadRegistry: .shared, tabRegistry: tabs)
        }
        XCTAssertEqual(send(registry).text, "See [Docs &#91;beta&#93;](https://goat.dev/a_%28b%29) now")
        XCTAssertEqual(send(registry).wireContextRecords as? [[String: String]], [
            ["kind": "tab", "mentionId": ComposerTabMentionRegistry.mentionID(tabID: "t.1", scope: "thr"), "tabId": "t.1", "title": "Docs [beta]", "url": "https://goat.dev/a_(b)"],
        ])
        XCTAssertEqual(send(ComposerTabMentionRegistry()).text, "See Docs (beta) now", "Without its address a tab is only a name")
    }

    func testTheTabsOfTwoThreadsAndLookalikeIDsStayApart() throws {
        let registry = ComposerTabMentionRegistry()
        func link(_ id: String, _ scope: String) throws -> String {
            let tab = RemoteBrowserTab(id: id, owner: .agent, title: "T", url: "https://\(scope)-\(id.replacingOccurrences(of: ".", with: "0")).example")
            guard case .insert(let link)? = ComposerMentionSource.tabCandidates([tab], scope: scope, registry: registry).first?.action else { return "" }
            return link
        }
        let links = try [link("a.b", "one"), link("a_b", "one"), link("a.b", "two")]
        let sent = links.map {
            ComposerContextSerializer.prepareForSend(text: $0, currentEnvironmentID: nil, threadRegistry: .shared, tabRegistry: registry).text
        }
        XCTAssertEqual(sent, ["[T](https://one-a0b.example)", "[T](https://one-a_b.example)", "[T](https://two-a0b.example)"])
    }
}
