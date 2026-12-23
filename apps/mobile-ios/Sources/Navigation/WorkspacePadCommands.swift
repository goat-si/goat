import SwiftUI

/// What the iPad shell's hardware keyboard commands and command palette do (RN `HardwareKeyboardCommandProvider.tsx`).
/// The shell itself handles the outcomes that touch its columns or the palette.
@MainActor
struct WorkspacePadCommands {
    enum Outcome: Equatable {
        case ignored
        case handled
        case toggleSidebar
        case togglePalette
        /// The list has to be on screen before its search can take the keyboard.
        case focusSearch
    }

    let workspace: WorkspaceViewModel
    let collapsed: Bool

    private var navigator: GoatNavigator { workspace.navigator }

    var isUnobstructed: Bool {
        navigator.presentations.isEmpty && !workspace.isMachinePickerPresented && !workspace.isAccountMenuPresented
            && !workspace.isNewTerminalLauncherPresented
    }

    var canNavigateBack: Bool {
        if !navigator.presentations.isEmpty { return true }
        return collapsed ? !navigator.path.isEmpty : navigator.path.count > 1
    }

    /// The thread on screen, or the thread whose files, terminal or review is on screen.
    var activeThread: GoatThreadRef? {
        guard isUnobstructed else { return nil }
        return navigator.path.last?.threadRef
    }

    var enabled: Set<GoatKeyboardCommand> {
        var commands: Set<GoatKeyboardCommand> = []
        if isUnobstructed {
            commands.formUnion([.commandPalette, .focusSearch])
            if !collapsed { commands.insert(.toggleSidebar) }
            if workspace.canStartNewTask { commands.insert(.newTask) }
            if workspace.machines.count > 1 { commands.insert(.cycleHost) }
            if workspace.loadPhase == .loaded { commands.formUnion((1...9).map { .threadJump($0) }) }
        }
        if canNavigateBack { commands.insert(.back) }
        for command in [GoatKeyboardCommand.files, .terminal, .review] where threadRoute(for: command) != nil {
            commands.insert(command)
        }
        return commands
    }

    func perform(_ command: GoatKeyboardCommand) -> Outcome {
        guard enabled.contains(command) else { return .ignored }
        switch command {
        case .commandPalette: return .togglePalette
        case .toggleSidebar: return .toggleSidebar
        case .focusSearch: return .focusSearch
        case .newTask: workspace.startNewTask()
        case .back: navigator.goBack()
        case .cycleHost: workspace.isMachinePickerPresented = true
        case .files:
            // On the thread itself Files is the inspector column when there is room, like the thread header's button.
            if let ref = activeThread, navigator.path.last?.name == .thread, let toggle = workspace.filesInspectorAction(for: ref) {
                toggle()
            } else if let route = threadRoute(for: .files) {
                navigator.navigate(route)
            }
        case .terminal, .review:
            if let route = threadRoute(for: command) { navigator.navigate(route) }
        case .threadJump:
            let rows = workspace.keyboardThreadRows()
            guard case .threadJump(let number) = command, rows.indices.contains(number - 1) else { return .ignored }
            workspace.openThread(id: rows[number - 1].id, machineID: rows[number - 1].machineID)
        case .copyThreadReference, .paletteNext, .palettePrevious, .paletteDismiss:
            return .ignored
        }
        return .handled
    }

    /// Nil when no thread is open, no screen draws the page, or the page already shows.
    private func threadRoute(for command: GoatKeyboardCommand) -> GoatRoute? {
        guard let ref = activeThread, let top = navigator.path.last else { return nil }
        let route: GoatRoute
        switch command {
        case .files:
            guard top.name != .threadFiles, top.name != .threadFile else { return nil }
            route = .threadFiles(GoatFilesContext(ref))
        case .terminal: route = .threadTerminal(ref, terminal: .new)
        case .review: route = .threadReview(ref)
        default: return nil
        }
        return top.name != route.name && navigator.canOpen(route.name) ? route : nil
    }
}

extension WorkspaceViewModel {
    func runPaletteItem(_ item: WorkspaceCommandPaletteItem, commands: WorkspacePadCommands) -> WorkspacePadCommands.Outcome {
        switch item.action {
        case .command(let command): return commands.perform(command)
        case .navigate(let route): navigator.navigate(route)
        case .selectDetail(let route): navigator.selectDetail(route)
        case .openSettings(let page): navigator.openSettings(page)
        case .settingsTab: navigator.selectSettingsTab()
        case .thread(let id, let machineID): openThread(id: id, machineID: machineID)
        case .copy(let text): WorkspaceClipboard.copy(text)
        }
        return .handled
    }

    /// The Threads list's rows in the order it shows them, for the numbered shortcuts (RN `threadJumpTarget`). A list
    /// that is not on screen keeps an old order, so it is laid out again for the key press.
    func keyboardThreadRows() -> [ThreadSummary] {
        let shown = navigator.activeSlot == .tab(.threads) ? threadsListModel.lastActiveRenderSnapshot?.layout : nil
        let layout = shown ?? threadsListModel.layout(threads: threads, selectedThreadID: selectedThreadID)
        return layout.items.compactMap { item in
            if case .row(let row) = item { return row.thread }
            return nil
        }
    }

    /// Shows the Threads list and puts the keyboard in its search field (RN's `focusSearch`).
    func focusThreadsSearch(collapsed: Bool) async {
        let covered = navigator.isSettingsOpen || navigator.selectedTab != .threads
        if covered { navigator.selectTab(.threads) }
        // In one column a page covers the list, and a guarded page may refuse to leave.
        if collapsed { navigator.popToWorkspace() }
        guard navigator.activeSlot == .tab(.threads), !collapsed || navigator.path.isEmpty else { return }
        let model = threadsListModel
        guard model.isSearchPresented else { return model.openSearch(entryOffset: nil) }
        // The field takes the keyboard when it appears, so an open search is opened again with its text.
        let query = model.searchQuery
        let offset = model.cancelSearch()
        await Task.yield()
        try? await Task.sleep(for: .milliseconds(50))
        model.openSearch(entryOffset: offset)
        model.searchQuery = query
    }
}

/// The Command-key shortcuts while a text field has the keyboard. `GoatHardwareKeyboardCommandsHost` only hears keys while
/// nothing is being typed; when both could answer, UIKit asks the first responder, so a key never runs twice.
struct WorkspacePadShortcutButtons: View {
    let enabled: Set<GoatKeyboardCommand>
    let perform: (GoatKeyboardCommand) -> Void

    static func shortcuts(enabled: Set<GoatKeyboardCommand>) -> [GoatKeyboardShortcut] {
        GoatKeyboardShortcutRegistry.activeShortcuts(for: .pad, enabled: enabled).filter { $0.chord.modifiers.contains(.command) }
    }

    var body: some View {
        ZStack {
            ForEach(Self.shortcuts(enabled: enabled), id: \.self) { shortcut in
                if case .character(let value) = shortcut.chord.input, let key = value.first {
                    Button(shortcut.title) { perform(shortcut.command) }
                        .keyboardShortcut(KeyEquivalent(key), modifiers: Self.modifiers(shortcut.chord.modifiers))
                }
            }
        }
        .frame(width: 0, height: 0)
        .opacity(0)
        .allowsHitTesting(false)
        .accessibilityHidden(true)
    }

    private static func modifiers(_ keys: GoatKeyModifiers) -> EventModifiers {
        var result: EventModifiers = []
        if keys.contains(.command) { result.insert(.command) }
        if keys.contains(.shift) { result.insert(.shift) }
        if keys.contains(.option) { result.insert(.option) }
        if keys.contains(.control) { result.insert(.control) }
        return result
    }
}
