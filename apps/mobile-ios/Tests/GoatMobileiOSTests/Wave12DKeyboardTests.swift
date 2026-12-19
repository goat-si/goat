import Foundation
import XCTest
@testable import GoatMobileiOSCore

// MARK: - Hardware keyboard (GoatKeyboardCommandsModule.swift verbatim)

@MainActor
final class Wave12DKeyboardTests: XCTestCase {
    func testPadTableIsRNVerbatimInOrder() {
        let table = GoatKeyboardShortcutRegistry.shortcuts(for: .pad)
        let rows = table.map { "\($0.command.identifier)|\($0.chord.displayLabel)|\($0.title)" }
        var expected = [
            "newTask|⌘N|New Task",
            "focusSearch|⌘F|Find",
            "commandPalette|⌘K|Command Palette",
            "paletteNext|↓|Next Result",
            "palettePrevious|↑|Previous Result",
            "paletteDismiss|⎋|Close Command Palette",
            "back|⌘[|Back",
            "files|⇧⌘F|Open Files",
            "terminal|⇧⌘T|Open Terminal",
            "review|⇧⌘R|Open Review",
            "copyThreadReference|⇧⌘C|Copy PR Link or Thread",
            "toggleSidebar|⌘\\|Toggle Sidebar",
            "cycleHost|⇧⌘H|Next Machine",
        ]
        expected += (1...9).map { "thread.jump.\($0)|⌘\($0)|Go to Thread \($0)" }
        XCTAssertEqual(rows, expected)
        XCTAssertTrue(table.allSatisfy(\.wantsPriorityOverSystemBehavior))
        let arrows = table.filter { [.paletteNext, .palettePrevious, .paletteDismiss].contains($0.command) }
        XCTAssertEqual(arrows.map(\.chord.modifiers), [[], [], []])
        XCTAssertEqual(GoatKeyboardShortcutRegistry.conflictingChords(for: .pad), [])
    }

    func testPhoneTableUsesFocusSearchOnCommandKAndHasNoThreadJumps() {
        let table = GoatKeyboardShortcutRegistry.shortcuts(for: .phone)
        XCTAssertEqual(table.count, 13)
        let commandK = table.first { $0.chord == GoatKeyChord(input: .character("k"), modifiers: .command) }
        XCTAssertEqual(commandK?.command, .focusSearch)
        XCTAssertEqual(commandK?.title, "Focus Search")
        XCTAssertFalse(table.contains { if case .threadJump = $0.command { return true } else { return false } })
        XCTAssertEqual(GoatKeyboardShortcutRegistry.conflictingChords(for: .phone), [])
    }

    func testCommandIdentifiersRoundTrip() {
        for shortcut in GoatKeyboardShortcutRegistry.shortcuts(for: .pad) {
            XCTAssertEqual(GoatKeyboardCommand(identifier: shortcut.command.identifier), shortcut.command)
        }
        XCTAssertNil(GoatKeyboardCommand(identifier: "thread.jump.10"))
        XCTAssertNil(GoatKeyboardCommand(identifier: "send"))
    }

    func testMarkedTextBlocksOnlyPaletteCommands() {
        let blocked = GoatKeyboardShortcutRegistry.shortcuts(for: .pad)
            .map(\.command)
            .filter(GoatKeyboardShortcutRegistry.blocksDuringMarkedText)
        XCTAssertEqual(blocked, [.commandPalette, .paletteNext, .palettePrevious, .paletteDismiss])
    }

    func testEnabledCommandsMirrorTheRNProvider() {
        func enabled(_ path: String, registered: Set<GoatKeyboardCommand> = [], canGoBack: Bool = false, local: Bool = true) -> Set<GoatKeyboardCommand> {
            GoatKeyboardShortcutRegistry.enabledCommands(
                GoatKeyboardEnablementContext(pathname: path, registeredCommands: registered, canGoBack: canGoBack, showsLocalWorkspace: local)
            )
        }
        let jumps = Set((1...9).map(GoatKeyboardCommand.threadJump))
        XCTAssertEqual(enabled("/"), [.newTask, .commandPalette])
        XCTAssertEqual(enabled("/", canGoBack: true), [.newTask, .commandPalette, .back])
        XCTAssertEqual(enabled("/", registered: jumps.union([.focusSearch, .toggleSidebar])), jumps.union([.newTask, .commandPalette, .focusSearch, .toggleSidebar]))
        XCTAssertEqual(enabled("/settings", registered: jumps), [.newTask, .commandPalette, .back])
        XCTAssertEqual(
            enabled("/threads/env-1/thr-1", registered: jumps),
            jumps.union([.newTask, .commandPalette, .back, .files, .terminal, .review, .copyThreadReference])
        )
        XCTAssertEqual(
            enabled("/threads/env-1/thr-1/terminal"),
            [.newTask, .commandPalette, .back, .files, .terminal, .review]
        )
        XCTAssertEqual(
            enabled("/threads/env-1/thr-1", registered: [.review], local: false),
            [.newTask, .commandPalette, .back, .files, .terminal, .copyThreadReference]
        )
        let active = GoatKeyboardShortcutRegistry.activeShortcuts(for: .pad, enabled: enabled("/"))
        XCTAssertEqual(active.map(\.command), [.newTask, .commandPalette])
    }

    func testActiveThreadPathParsing() {
        let parsed = GoatActiveThreadPath.parse("/threads/env%201/thr-9/files")
        XCTAssertEqual(parsed?.environmentID, "env 1")
        XCTAssertEqual(parsed?.threadID, "thr-9")
        XCTAssertNil(GoatActiveThreadPath.parse("/threads/env"))
        XCTAssertNil(GoatActiveThreadPath.parse("/settings"))
        XCTAssertEqual(GoatActiveThreadPath.parse("/threads/a/b")?.threadID, "b")
    }

    func testDispatcherHonorsPriorityThenNewestRegistration() {
        let dispatcher = GoatKeyboardCommandDispatcher()
        var log: [String] = []
        let listSearch = dispatcher.register([.focusSearch], priority: GoatKeyboardPriority.listSearch) { _ in
            log.append("list"); return true
        }
        var conversationOnScreen = true
        let find = dispatcher.register([.focusSearch], priority: GoatKeyboardPriority.conversationFind) { _ in
            log.append("find"); return conversationOnScreen
        }
        let laterList = dispatcher.register([.focusSearch]) { _ in log.append("later-list"); return true }
        XCTAssertTrue(dispatcher.dispatch(.focusSearch))
        XCTAssertEqual(log, ["find"])
        conversationOnScreen = false
        log = []
        XCTAssertTrue(dispatcher.dispatch(.focusSearch))
        XCTAssertEqual(log, ["find", "later-list"])
        dispatcher.unregister(find)
        dispatcher.unregister(laterList)
        dispatcher.unregister(listSearch)
        XCTAssertFalse(dispatcher.dispatch(.focusSearch))
        XCTAssertEqual(dispatcher.registeredCommands, [])
        XCTAssertEqual(GoatKeyboardPriority.conversationFind, 1)
        XCTAssertEqual(GoatKeyboardPriority.listSearch, 0)
    }

    func testRouterFallbacksMatchProvider() {
        let dispatcher = GoatKeyboardCommandDispatcher()
        func route(_ command: GoatKeyboardCommand, path: String = "/threads/e/t", canGoBack: Bool = true, local: Bool = true, columns: Bool = false, firstDetail: Bool = false) -> GoatKeyboardAction {
            GoatKeyboardCommandRouter.route(
                command,
                context: GoatKeyboardRouteContext(
                    pathname: path,
                    canGoBack: canGoBack,
                    showsLocalWorkspace: local,
                    workspaceHasColumns: columns,
                    firstDetailOpen: firstDetail,
                    hasCopyTarget: true
                ),
                dispatcher: dispatcher
            )
        }
        XCTAssertEqual(route(.commandPalette), .openCommandPalette)
        XCTAssertEqual(route(.newTask), .newThreadDraft)
        XCTAssertEqual(route(.back), .goBack)
        XCTAssertEqual(route(.back, path: "/", canGoBack: false), .replaceWithHome)
        XCTAssertEqual(route(.back, columns: true, firstDetail: true), .none)
        XCTAssertEqual(route(.files), .openFiles(environmentID: "e", threadID: "t"))
        XCTAssertEqual(route(.files, path: "/threads/e/t/files"), .none)
        XCTAssertEqual(route(.terminal), .openTerminal(environmentID: "e", threadID: "t"))
        XCTAssertEqual(route(.review), .openReview(environmentID: "e", threadID: "t"))
        XCTAssertEqual(route(.review, local: false), .none)
        XCTAssertEqual(route(.copyThreadReference), .copyThreadReference)
        XCTAssertEqual(route(.files, path: "/"), .none)
        let token = dispatcher.register([.newTask]) { _ in true }
        XCTAssertEqual(route(.newTask), .handled)
        dispatcher.unregister(token)
    }

    func testThreadJumpTargetsAndHostCycling() {
        let ids = ["a", "b", "c"]
        XCTAssertEqual(GoatKeyboardShortcutRegistry.threadJumpTarget(threadIDs: ids, command: .threadJump(1)), "a")
        XCTAssertEqual(GoatKeyboardShortcutRegistry.threadJumpTarget(threadIDs: ids, command: .threadJump(3)), "c")
        XCTAssertNil(GoatKeyboardShortcutRegistry.threadJumpTarget(threadIDs: ids, command: .threadJump(4)))
        XCTAssertNil(GoatKeyboardShortcutRegistry.threadJumpTarget(threadIDs: ids, command: .newTask))
        XCTAssertNil(GoatKeyboardShortcutRegistry.nextEnvironmentID(["only"], current: "only"))
        XCTAssertEqual(GoatKeyboardShortcutRegistry.nextEnvironmentID(["a", "b"], current: "b"), "a")
        XCTAssertEqual(GoatKeyboardShortcutRegistry.nextEnvironmentID(["a", "b"], current: nil), "a")
    }

    func testAdaptiveKeyboardAddsToggleSidebarUnlessTheSidebarIsPinned() {
        let jumps = Set((1...9).map(GoatKeyboardCommand.threadJump))
        let splitThread = AdaptiveKeyboardBinding.enabledCommands(
            registered: jumps,
            pathname: "/threads/env-1/thr-1",
            canGoBack: true,
            showsLocalWorkspace: true,
            sidebarPinned: false
        )
        XCTAssertTrue(splitThread.contains(.toggleSidebar))
        XCTAssertTrue(splitThread.contains(.files))
        XCTAssertTrue(splitThread.contains(.terminal))
        XCTAssertTrue(splitThread.contains(.review))
        XCTAssertTrue(splitThread.contains(.copyThreadReference))
        let pinned = AdaptiveKeyboardBinding.enabledCommands(
            registered: [],
            pathname: "/",
            canGoBack: false,
            showsLocalWorkspace: true,
            sidebarPinned: true
        )
        XCTAssertFalse(pinned.contains(.toggleSidebar))
        XCTAssertEqual(pinned, [.newTask, .commandPalette])
    }
}
