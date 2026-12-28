import Foundation
import XCTest
@testable import GoatMobileiOSCore
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// The two zones of the skill menus, and the apps, windows, tabs and recent picks of `@`.
final class ComposerSkillZonesTests: XCTestCase {
    private let en = Locale(identifier: "en"), ko = Locale(identifier: "ko")
    private let codex = FfiSkillRankContext(providerDriver: "codex", usage: [], nowMs: 0)

    private func record(_ json: String) throws -> GlobalSkillRecord {
        let object = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(json.utf8)) as? [String: Any])
        return try XCTUnwrap(GlobalSkillRecord(wire: object))
    }

    private func trigger(_ text: String) throws -> ComposerTrigger { try XCTUnwrap(detectComposerTrigger(text: text, cursorUTF16: text.utf16.count)) }

    private func picks() throws -> ComposerMentionPicks {
        let name = "ComposerSkillZonesTests", defaults = try XCTUnwrap(UserDefaults(suiteName: name))
        defaults.removePersistentDomain(forName: name)
        return ComposerMentionPicks(defaults: defaults)
    }

    private var skills: [GlobalSkillRecord] {
        get throws {
            try [
                record(#"{"name":"lint","path":"/h/.codex/skills/lint","scope":"codex","source":"codex","harnessId":"codex","enabled":true,"pluginName":"codexclaw","alsoIn":["agents"],"aliases":["tidy"]}"#),
                record(#"{"name":"lint","path":"/h/.claude/skills/lint","scope":"claude","source":"claude","harnessId":"claude","enabled":true}"#),
                record(#"{"name":"lint-off","path":"/h/off","scope":"agents","source":"agents","enabled":false}"#),
                record(#"{"name":"lint-model","path":"/h/model","scope":"agents","source":"agents","enabled":true,"userInvocable":false}"#),
            ]
        }
    }

    func testASkillKeepsEverythingTheComputerSaysAboutIt() throws {
        let skill = try record(#"{"name":"lint","path":"/p","scope":"codex","enabled":false,"userInvocable":false,"source":"codex","harnessId":"codex","alsoIn":["claude",1],"alsoInHarnesses":["pi"],"pluginName":"codexclaw","aliases":["tidy"]}"#)
        XCTAssertEqual([skill.source, skill.harnessID, skill.pluginName], ["codex", "codex", "codexclaw"])
        XCTAssertEqual([skill.alsoIn, skill.alsoInHarnesses, skill.aliases], [["claude"], ["pi"], ["tidy"]])
        XCTAssertFalse(skill.enabled)
        XCTAssertFalse(skill.userInvocable)
        XCTAssertTrue(try record(#"{"name":"old"}"#).userInvocable, "A host from before the field")
    }

    @MainActor
    func testEachHarnessKeepsItsOwnSkillInItsZone() throws {
        let entries = ComposerSkillCatalogCache.mergeSkills(globalSkills: try skills, providerSkills: [], includeBuiltIns: false)
        let rows = ComposerSkillMenuLogic.rows(trigger: try trigger("$lint"), skills: entries, place: codex, locale: en)
        XCTAssertEqual(rows.map(\.section), ["Available in this thread", "Other harnesses"])
        XCTAssertEqual(rows.map(\.title), ["lint", "lint"])
        XCTAssertEqual(rows.map(\.trailingBadge), ["codexclaw +1", "Claude"])
        XCTAssertEqual(rows.map(\.spokenBadge), ["codexclaw, also in 1 more", nil])
        XCTAssertEqual(Set(rows.compactMap(\.pickID)).count, 2)
        let korean = ComposerSkillMenuLogic.rows(trigger: try trigger("$lint"), skills: entries, place: codex, locale: ko)
        XCTAssertEqual(korean.map(\.section), ["이 스레드에서 사용 가능", "다른 하네스"])

        var context = ComposerSlashContext()
        context.skills = entries
        context.place = codex
        XCTAssertEqual(ComposerSlashCommandCatalog.triggerRows(context, query: "skill:lint", locale: en).map(\.section), ["Skills", "Other harnesses"])

        let newThread = NewTaskComposerTriggerLogic.skillRows(trigger: try trigger("$lint"), skills: try skills, provider: [], place: codex)
        XCTAssertEqual(newThread.map(\.trailingBadge), ["codexclaw +1", "Claude"])
        let mention = NewTaskComposerTriggerLogic.mentionRows(
            trigger: try trigger("@skill:lint"), skills: try skills, apps: [], files: [], threads: [], computerUnavailableReason: nil, bots: [],
            provider: [], place: codex
        )
        XCTAssertEqual(mention.map(\.trailingBadge), ["codexclaw +1", "Claude"])
    }

    @MainActor
    func testASkillTurnedOffOnTheComputerHidesTheCopyOfAProvider() throws {
        func provider(_ name: String, _ path: String) -> LiveProviderSkillRecord {
            LiveProviderSkillRecord(name: name, path: path, providerInstanceID: "codex", driver: "codex")
        }
        let entries = ComposerSkillCatalogCache.mergeSkills(
            globalSkills: try skills, providerSkills: [provider("lint-off", "/h/off/SKILL.md"), provider("lint-model", "/other")], includeBuiltIns: false
        )
        XCTAssertEqual(entries.map(\.name), ["lint", "lint", "lint-model"], "The provider's own lint-model is another skill")
    }

    func testTheBadgeNamesTheHarnessAndGoatDocsIsBuiltIn() {
        for (scope, badge) in ["codex": "Codex", "claude": "Claude", "antigravity": "Antigravity", "agents": "Global", "built_in": "Built-in"] {
            XCTAssertEqual(ComposerSkillEntry(name: "x", scope: scope).localizedScopeBadge(locale: en), badge)
        }
        XCTAssertEqual(ComposerSkillEntry(name: "x", scope: "agents").localizedScopeBadge(locale: ko), "전역")
        let docs = ComposerSkillEntry.builtInProviderSkills.first { $0.name == "goat-docs" }
        XCTAssertEqual(docs?.localizedDescription(locale: ko), "GOAT 문서를 검색하고 인용합니다")
    }

    func testAWindowIsFoundWithItsAppAndSentWithItsID() throws {
        let listing = LiveGoatCoreClient.parseDesktopAppsListing(
            ["apps": [["id": "com.apple.Safari", "name": "Safari", "windows": [["windowId": 42, "title": "Release [notes]"], ["windowId": 43, "title": ""]]]]],
            locale: en
        )
        let candidates = ComposerMentionSource.appCandidates(listing.apps, locale: en)
        XCTAssertEqual(ComposerMentionSource.rows(trigger: try trigger("@app:"), candidates: candidates).map(\.title), ["Safari"])
        XCTAssertEqual(ComposerMentionSource.rows(trigger: try trigger("@app:e"), candidates: candidates).map(\.id).last, "window:com.apple.Safari:42")
        let row = try XCTUnwrap(ComposerMentionSource.rows(trigger: try trigger("@window:rel"), candidates: candidates).first)
        XCTAssertTrue(ComposerMentionSource.shouldFetchApps(for: try trigger("@window:")))
        guard case .insert(let link) = row.action else { return XCTFail("No link") }
        XCTAssertEqual(link, "[@Safari · Release (notes)](app:com.apple.Safari:42)")

        let expected: [String: String] = [
            "kind": "window", "mentionId": "window_com_apple_Safari_42", "appBundleId": "com.apple.Safari", "windowId": "42",
            "appName": "Safari", "windowTitle": "Release (notes)",
        ]
        let sent = ComposerContextSerializer.prepareForSend(text: "See \(link) and \(link)")
        XCTAssertEqual(sent.text, "See \(link) and \(link)")
        XCTAssertEqual(sent.wireContextRecords as? [[String: String]], [expected])
        let started = ComposerContextWireSerializer.prepareForSend(text: "See \(link) and \(link)")
        XCTAssertEqual(started.text, "See \(link) and \(link)")
        XCTAssertEqual(started.contextRecords as? [[String: String]], [expected])
        XCTAssertEqual(ComposerContextSerializer.extractChips(from: link).map(\.label), ["Safari · Release (notes)"])
        XCTAssertTrue(ComposerContextSerializer.prepareForSend(text: "`\(link)`").contextRecords.isEmpty, "Code is not a mention")
    }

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

    @MainActor
    func testWhatWasPickedIsRecentWhileItCanBeOffered() throws {
        let picks = try picks(), now = Date(timeIntervalSince1970: 1_800_000_000)
        let entries = ComposerSkillCatalogCache.mergeSkills(globalSkills: try skills, providerSkills: [], includeBuiltIns: false)
        let candidates = ComposerMentionSource.capabilityCandidates() + entries.map { $0.triggerCandidate() }
        func rows(_ text: String) throws -> [ComposerTriggerRow] {
            ComposerMentionSource.rows(trigger: try trigger(text), candidates: candidates, place: picks.place(driver: "codex", now: now))
        }
        XCTAssertFalse(try rows("@").contains { $0.section == ComposerTriggerHeader.recent.title() })
        picks.record(try XCTUnwrap(rows("@skill:lint").last), now: now)
        picks.record(try XCTUnwrap(rows("@").first { $0.id == "category:skill" }), now: now)
        let recent = try rows("@").filter { $0.section == ComposerTriggerHeader.recent.title() }
        XCTAssertEqual(recent.map(\.trailingBadge), ["Claude"], "The skill of the harness that was picked, and no category")
        XCTAssertEqual(try rows("@").first?.pickID, recent.first?.pickID)
    }

    func testTypedTextInANewThreadFindsAppsAndTheirWindows() throws {
        XCTAssertTrue(NewTaskComposerTriggerLogic.needsDesktopApps(for: try trigger("@Saf")))
        XCTAssertFalse(NewTaskComposerTriggerLogic.needsDesktopApps(for: try trigger("@")))
        XCTAssertFalse(NewTaskComposerTriggerLogic.needsDesktopApps(for: try trigger("@file:Saf")))
        let listing = LiveGoatCoreClient.parseDesktopAppsListing(
            from: #"{"desktopApps":{"apps":[{"id":"com.apple.Safari","name":"Safari","windows":[{"windowId":42,"title":"Saffron"}]}]}}"#
        )
        let rows = NewTaskComposerTriggerLogic.mentionRows(
            trigger: try trigger("@Saf"), skills: [], apps: listing.apps, files: [], threads: [], computerUnavailableReason: nil
        )
        XCTAssertEqual(rows.prefix(2).map(\.id), ["app:com.apple.Safari", "window:com.apple.Safari:42"])
    }
}
