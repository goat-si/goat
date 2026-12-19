import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// P6G3-04: the GOAT Bot composer's / and @ suggestions (RN goatBotComposerTriggers.ts, GoatBotComposer.tsx:160-255).
@MainActor
final class GoatBotComposerTriggerTests: XCTestCase {
    private let sources = GoatBotTriggerSources(
        machines: [GoatBotTriggerMachine(id: "m1", label: "mac studio"), GoatBotTriggerMachine(id: "m2", label: "laptop"),
                   GoatBotTriggerMachine(id: "m3", label: "lidge")],
        threads: [GoatBotTriggerThread(id: "t1", title: "Fix flaky checkout", machine: nil),
                  GoatBotTriggerThread(id: "t2", title: "Release notes", machine: "laptop")]
    )

    private func trigger(_ text: String) -> ComposerTrigger? {
        detectComposerTrigger(text: text, cursorUTF16: text.utf16.count)
    }

    /// A bare @ lists up to two machines, then threads newest first (mentionSuggestions, :208-215).
    func testBareAtListsTwoMachinesThenThreads() throws {
        let items = goatBotSuggestions(trigger: try XCTUnwrap(trigger("@")), sources: sources, canClear: true)
        XCTAssertEqual(items.map(\.label), ["mac studio", "laptop", "Fix flaky checkout", "Release notes"])
        XCTAssertEqual(items.map(\.description), ["Machine", "Machine", "Thread", "Thread · laptop"])
    }

    /// A machine inserts @label with spaces as dashes; a thread inserts its goat-thread link, with where it lives when it
    /// is on another machine (machineSuggestion, threadSuggestion).
    func testInsertsMachineHandleAndThreadLink() throws {
        let items = goatBotSuggestions(trigger: try XCTUnwrap(trigger("@")), sources: sources, canClear: true)
        XCTAssertEqual(items[0].insert, "@mac-studio")
        XCTAssertEqual(items[2].insert, "[Fix flaky checkout](goat-thread://v1/t1)")
        XCTAssertEqual(items[3].insert, "[Release notes](goat-thread://v1/t2) (on laptop)")
    }

    func testQueryRanksMatches() throws {
        let items = goatBotSuggestions(trigger: try XCTUnwrap(trigger("@rele")), sources: sources, canClear: true)
        XCTAssertEqual(items.first?.label, "Release notes")
    }

    /// /clear only at the start of a message and only when the chat can reset; /model needs a model menu, which the
    /// app does not have, so it never appears (commandSuggestions, :236-262).
    func testSlashOffersClearAtTheStartOnly() throws {
        XCTAssertEqual(goatBotSuggestions(trigger: try XCTUnwrap(trigger("/")), sources: sources, canClear: true).map(\.label), ["/clear"])
        XCTAssertEqual(goatBotSuggestions(trigger: try XCTUnwrap(trigger("/")), sources: sources, canClear: false), [])
        XCTAssertEqual(goatBotSuggestions(trigger: try XCTUnwrap(trigger("/mo")), sources: sources, canClear: true), [])
        if let mid = trigger("hello /") {
            XCTAssertEqual(goatBotSuggestions(trigger: mid, sources: sources, canClear: true), [])
        }
    }

    /// Picking a row replaces the trigger with its text and a space; /clear leaves no text and resets the session.
    func testPickInsertsOrClears() async throws {
        let service = ScriptedGoatBotService()
        let viewModel = await GoatBotFullTestHarness.loaded(service)
        viewModel.triggerSources = sources
        viewModel.composerText = "see @lap"
        let laptop = try XCTUnwrap(viewModel.composerSuggestions.first { $0.label == "laptop" })
        viewModel.pickSuggestion(laptop)
        XCTAssertEqual(viewModel.composerText, "see @laptop ")

        viewModel.composerText = "/cl"
        let clear = try XCTUnwrap(viewModel.composerSuggestions.first)
        viewModel.pickSuggestion(clear)
        XCTAssertEqual(viewModel.composerText, "")
        await service.arrived("resetSession")
    }

    /// Dismissing the menu hides it for that trigger until the text moves to another one.
    func testDismissHidesTheTrigger() async {
        let viewModel = await GoatBotFullTestHarness.loaded(ScriptedGoatBotService())
        viewModel.triggerSources = sources
        viewModel.composerText = "@"
        XCTAssertFalse(viewModel.composerSuggestions.isEmpty)
        viewModel.dismissSuggestions()
        XCTAssertTrue(viewModel.composerSuggestions.isEmpty)
        viewModel.composerText = "@ x @"
        XCTAssertFalse(viewModel.composerSuggestions.isEmpty)
    }

    /// Review round 1 (P2): deleting the trigger and typing it again at the same place opens the menu again (RN
    /// syncDismissedTrigger, GoatBotComposer.tsx:185-192).
    func testRetypingADismissedTriggerOpensTheMenuAgain() async {
        let viewModel = await GoatBotFullTestHarness.loaded(ScriptedGoatBotService())
        viewModel.triggerSources = sources
        viewModel.composerText = "@"
        viewModel.dismissSuggestions()
        XCTAssertTrue(viewModel.composerSuggestions.isEmpty)
        viewModel.composerText = ""
        viewModel.composerText = "@"
        XCTAssertFalse(viewModel.composerSuggestions.isEmpty)
    }

    /// Review round 2 (P2): backspacing inside a dismissed trigger reopens the menu (RN minLength,
    /// GoatBotComposer.tsx:184-189).
    func testBackspacingInsideADismissedTriggerReopensTheMenu() async {
        let viewModel = await GoatBotFullTestHarness.loaded(ScriptedGoatBotService())
        viewModel.triggerSources = sources
        viewModel.composerText = "@lap"
        viewModel.dismissSuggestions()
        viewModel.composerText = "@lapt"
        XCTAssertTrue(viewModel.composerSuggestions.isEmpty, "Typing on keeps it closed")
        viewModel.composerText = "@la"
        XCTAssertFalse(viewModel.composerSuggestions.isEmpty)
    }

    /// Sending exactly "/clear" resets the session and sends nothing (GoatBotComposerPane.tsx:432-444).
    func testTypedClearResetsInsteadOfSending() async {
        let service = ScriptedGoatBotService()
        let viewModel = await GoatBotFullTestHarness.loaded(service)
        let rows = viewModel.rows
        viewModel.composerText = " /Clear "
        viewModel.send()
        await service.arrived("resetSession")
        XCTAssertEqual(viewModel.rows, rows)
        XCTAssertEqual(viewModel.composerText, "")
        let sent = await service.count("send")
        XCTAssertEqual(sent, 0)
    }
}
