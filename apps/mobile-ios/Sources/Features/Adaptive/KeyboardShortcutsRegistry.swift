import Foundation
import SwiftUI

// Hardware keyboard commands. Port of the React Native table, dispatcher and
// command provider. No Cmd+Return send, extra Escape handling, shortcuts sheet
// or tab shortcuts.

public enum GoatKeyboardIdiom: Hashable, Sendable {
    case phone
    case pad
}

public enum GoatKeyboardCommand: Hashable, Sendable {
    case commandPalette
    case paletteNext
    case palettePrevious
    case paletteDismiss
    case newTask
    case focusSearch
    case back
    case files
    case terminal
    case review
    case copyThreadReference
    case toggleSidebar
    case cycleHost
    case threadJump(Int)

    public var identifier: String {
        switch self {
        case .commandPalette:
            return "commandPalette"
        case .paletteNext:
            return "paletteNext"
        case .palettePrevious:
            return "palettePrevious"
        case .paletteDismiss:
            return "paletteDismiss"
        case .newTask:
            return "newTask"
        case .focusSearch:
            return "focusSearch"
        case .back:
            return "back"
        case .files:
            return "files"
        case .terminal:
            return "terminal"
        case .review:
            return "review"
        case .copyThreadReference:
            return "copyThreadReference"
        case .toggleSidebar:
            return "toggleSidebar"
        case .cycleHost:
            return "cycleHost"
        case .threadJump(let index):
            return "thread.jump.\(index)"
        }
    }

    public init?(identifier: String) {
        switch identifier {
        case "commandPalette":
            self = .commandPalette
        case "paletteNext":
            self = .paletteNext
        case "palettePrevious":
            self = .palettePrevious
        case "paletteDismiss":
            self = .paletteDismiss
        case "newTask":
            self = .newTask
        case "focusSearch":
            self = .focusSearch
        case "back":
            self = .back
        case "files":
            self = .files
        case "terminal":
            self = .terminal
        case "review":
            self = .review
        case "copyThreadReference":
            self = .copyThreadReference
        case "toggleSidebar":
            self = .toggleSidebar
        case "cycleHost":
            self = .cycleHost
        default:
            guard let index = Self.threadJumpIndex(in: identifier) else { return nil }
            self = .threadJump(index)
        }
    }

    private static func threadJumpIndex(in identifier: String) -> Int? {
        let prefix = "thread.jump."
        guard identifier.hasPrefix(prefix) else { return nil }
        let suffix = identifier.dropFirst(prefix.count)
        guard suffix.count == 1, let value = Int(suffix), (1...9).contains(value) else { return nil }
        return value
    }
}

public enum GoatKeyInput: Hashable, Sendable {
    case character(String)
    case upArrow
    case downArrow
    case escape

    fileprivate var displayText: String {
        switch self {
        case .upArrow:
            return "↑"
        case .downArrow:
            return "↓"
        case .escape:
            return "⎋"
        case .character(let value):
            let posix = Locale(identifier: "en_US_POSIX")
            return String(value.map { character in
                guard character.isASCII, character.isLetter else { return character }
                return String(character).uppercased(with: posix).first ?? character
            })
        }
    }
}

public struct GoatKeyModifiers: OptionSet, Hashable, Sendable {
    public let rawValue: UInt8

    public init(rawValue: UInt8) {
        self.rawValue = rawValue
    }

    public static let command = Self(rawValue: 1 << 0)
    public static let shift = Self(rawValue: 1 << 1)
    public static let option = Self(rawValue: 1 << 2)
    public static let control = Self(rawValue: 1 << 3)
}

public struct GoatKeyChord: Hashable, Sendable {
    public let input: GoatKeyInput
    public let modifiers: GoatKeyModifiers

    public init(input: GoatKeyInput, modifiers: GoatKeyModifiers) {
        self.input = input
        self.modifiers = modifiers
    }

    public var displayLabel: String {
        var label = ""
        if modifiers.contains(.control) { label.append("⌃") }
        if modifiers.contains(.option) { label.append("⌥") }
        if modifiers.contains(.shift) { label.append("⇧") }
        if modifiers.contains(.command) { label.append("⌘") }
        label.append(input.displayText)
        return label
    }
}

public struct GoatKeyboardShortcut: Hashable, Sendable {
    public let command: GoatKeyboardCommand
    public let chord: GoatKeyChord
    public let title: String
    public let wantsPriorityOverSystemBehavior: Bool

    public init(
        command: GoatKeyboardCommand,
        chord: GoatKeyChord,
        title: String,
        wantsPriorityOverSystemBehavior: Bool
    ) {
        self.command = command
        self.chord = chord
        self.title = title
        self.wantsPriorityOverSystemBehavior = wantsPriorityOverSystemBehavior
    }
}

public enum GoatKeyboardShortcutRegistry {
    public static func shortcuts(for idiom: GoatKeyboardIdiom) -> [GoatKeyboardShortcut] {
        var table = [
            shortcut(.newTask, .character("n"), .command, "New Task"),
            shortcut(.focusSearch, .character("f"), .command, "Find"),
        ]
        switch idiom {
        case .pad:
            table.append(shortcut(.commandPalette, .character("k"), .command, "Command Palette"))
        case .phone:
            table.append(shortcut(.focusSearch, .character("k"), .command, "Focus Search"))
        }
        table.append(contentsOf: [
            shortcut(.paletteNext, .downArrow, [], "Next Result"),
            shortcut(.palettePrevious, .upArrow, [], "Previous Result"),
            shortcut(.paletteDismiss, .escape, [], "Close Command Palette"),
            shortcut(.back, .character("["), .command, "Back"),
            shortcut(.files, .character("f"), [.command, .shift], "Open Files"),
            shortcut(.terminal, .character("t"), [.command, .shift], "Open Terminal"),
            shortcut(.review, .character("r"), [.command, .shift], "Open Review"),
            shortcut(.copyThreadReference, .character("c"), [.command, .shift], "Copy PR Link or Thread"),
            shortcut(.toggleSidebar, .character("\\"), .command, "Toggle Sidebar"),
            shortcut(.cycleHost, .character("h"), [.command, .shift], "Next Machine"),
        ])
        if idiom == .pad {
            for index in 1...9 {
                table.append(
                    shortcut(.threadJump(index), .character(String(index)), .command, "Go to Thread \(index)")
                )
            }
        }
        return table
    }

    public static func activeShortcuts(
        for idiom: GoatKeyboardIdiom,
        enabled: Set<GoatKeyboardCommand>
    ) -> [GoatKeyboardShortcut] {
        shortcuts(for: idiom).filter { enabled.contains($0.command) }
    }

    public static func conflictingChords(for idiom: GoatKeyboardIdiom) -> [GoatKeyChord] {
        var commandsByChord: [GoatKeyChord: Set<GoatKeyboardCommand>] = [:]
        var order: [GoatKeyChord] = []
        for row in shortcuts(for: idiom) {
            if commandsByChord[row.chord] == nil {
                order.append(row.chord)
                commandsByChord[row.chord] = []
            }
            commandsByChord[row.chord, default: []].insert(row.command)
        }
        return order.filter { (commandsByChord[$0]?.count ?? 0) > 1 }
    }

    public static func blocksDuringMarkedText(_ command: GoatKeyboardCommand) -> Bool {
        switch command {
        case .commandPalette, .paletteNext, .palettePrevious, .paletteDismiss:
            return true
        case .newTask, .focusSearch, .back, .files, .terminal, .review, .copyThreadReference,
             .toggleSidebar, .cycleHost, .threadJump:
            return false
        }
    }

    public static func enabledCommands(_ context: GoatKeyboardEnablementContext) -> Set<GoatKeyboardCommand> {
        var commands = context.registeredCommands
        commands.insert(.newTask)
        commands.insert(.commandPalette)
        if context.pathname != "/", !context.pathname.hasPrefix("/threads/") {
            commands.subtract(commands.filter { command in
                if case .threadJump = command { return true }
                return false
            })
        }
        if context.pathname != "/" || context.canGoBack {
            commands.insert(.back)
        }
        if GoatActiveThreadPath.parse(context.pathname) != nil {
            commands.insert(.files)
            commands.insert(.terminal)
            if context.showsLocalWorkspace {
                commands.insert(.review)
            }
            if pathComponent(context.pathname, at: 4) != "terminal" {
                commands.insert(.copyThreadReference)
            }
        }
        if !context.showsLocalWorkspace {
            commands.remove(.review)
        }
        return commands
    }

    public static func threadJumpTarget(
        threadIDs: [String],
        command: GoatKeyboardCommand
    ) -> String? {
        guard case .threadJump(let number) = command else { return nil }
        let index = number - 1
        guard threadIDs.indices.contains(index) else { return nil }
        return threadIDs[index]
    }

    public static func nextEnvironmentID(_ environmentIDs: [String], current: String?) -> String? {
        guard environmentIDs.count >= 2 else { return nil }
        let index: Int
        if let current, let found = environmentIDs.firstIndex(of: current) {
            index = found
        } else {
            index = -1
        }
        return environmentIDs[(index + 1) % environmentIDs.count]
    }

    private static func shortcut(
        _ command: GoatKeyboardCommand,
        _ input: GoatKeyInput,
        _ modifiers: GoatKeyModifiers,
        _ title: GoatL10nSourceText
    ) -> GoatKeyboardShortcut {
        GoatKeyboardShortcut(
            command: command,
            chord: GoatKeyChord(input: input, modifiers: modifiers),
            title: GoatL10n.sourceText(title),
            wantsPriorityOverSystemBehavior: true
        )
    }

    private static func pathComponent(_ pathname: String, at index: Int) -> String? {
        let parts = pathname.split(separator: "/", omittingEmptySubsequences: false)
        guard parts.indices.contains(index) else { return nil }
        return String(parts[index])
    }
}

public struct GoatKeyboardEnablementContext: Sendable {
    public var pathname: String
    public var registeredCommands: Set<GoatKeyboardCommand>
    public var canGoBack: Bool
    public var showsLocalWorkspace: Bool

    public init(
        pathname: String,
        registeredCommands: Set<GoatKeyboardCommand>,
        canGoBack: Bool,
        showsLocalWorkspace: Bool
    ) {
        self.pathname = pathname
        self.registeredCommands = registeredCommands
        self.canGoBack = canGoBack
        self.showsLocalWorkspace = showsLocalWorkspace
    }
}

public enum GoatActiveThreadPath {
    public static func parse(_ pathname: String) -> (environmentID: String, threadID: String)? {
        guard let expression = try? NSRegularExpression(
            pattern: #"^/threads/([^/]+)/([^/]+)(?:/|$)"#
        ) else {
            return nil
        }
        let range = NSRange(pathname.startIndex..<pathname.endIndex, in: pathname)
        guard let match = expression.firstMatch(in: pathname, range: range),
              let environmentRange = Range(match.range(at: 1), in: pathname),
              let threadRange = Range(match.range(at: 2), in: pathname)
        else {
            return nil
        }
        guard let environmentID = String(pathname[environmentRange]).removingPercentEncoding,
              let threadID = String(pathname[threadRange]).removingPercentEncoding
        else {
            return nil
        }
        return (environmentID: environmentID, threadID: threadID)
    }
}

public enum GoatKeyboardPriority {
    public static let listSearch = 0
    public static let conversationFind = 1
}

public struct GoatKeyboardRegistration: Hashable, Sendable {
    fileprivate let id: UInt64

    fileprivate init(id: UInt64) {
        self.id = id
    }

    public func hash(into hasher: inout Hasher) {
        hasher.combine(id)
    }

    public static func == (lhs: Self, rhs: Self) -> Bool {
        lhs.id == rhs.id
    }
}

@MainActor
public final class GoatKeyboardCommandDispatcher {
    private struct Entry {
        let id: UInt64
        let priority: Int
        let commands: [GoatKeyboardCommand]
        let handler: (GoatKeyboardCommand) -> Bool
    }

    private var entries: [Entry] = []
    private var nextID: UInt64 = 1

    public init() {}

    @discardableResult
    public func register(
        _ commands: [GoatKeyboardCommand],
        priority: Int = 0,
        handler: @escaping (GoatKeyboardCommand) -> Bool
    ) -> GoatKeyboardRegistration {
        let id = nextID
        nextID += 1
        entries.append(Entry(id: id, priority: priority, commands: commands, handler: handler))
        return GoatKeyboardRegistration(id: id)
    }

    public func unregister(_ registration: GoatKeyboardRegistration) {
        entries.removeAll { $0.id == registration.id }
    }

    public func dispatch(_ command: GoatKeyboardCommand) -> Bool {
        let matching = entries.filter { $0.commands.contains(command) }
        let ordered = matching.reversed().sorted { $0.priority > $1.priority }
        for entry in ordered where entry.handler(command) {
            return true
        }
        return false
    }

    public var registeredCommands: Set<GoatKeyboardCommand> {
        Set(entries.flatMap(\.commands))
    }
}

public enum GoatKeyboardAction: Equatable, Sendable {
    case none
    case handled
    case openCommandPalette
    case copyThreadReference
    case newThreadDraft
    case goBack
    case replaceWithHome
    case openFiles(environmentID: String, threadID: String)
    case openTerminal(environmentID: String, threadID: String)
    case openReview(environmentID: String, threadID: String)
}

public struct GoatKeyboardRouteContext: Sendable {
    public var pathname: String
    public var canGoBack: Bool
    public var showsLocalWorkspace: Bool
    public var workspaceHasColumns: Bool
    public var firstDetailOpen: Bool
    public var hasCopyTarget: Bool

    public init(
        pathname: String,
        canGoBack: Bool,
        showsLocalWorkspace: Bool,
        workspaceHasColumns: Bool,
        firstDetailOpen: Bool,
        hasCopyTarget: Bool
    ) {
        self.pathname = pathname
        self.canGoBack = canGoBack
        self.showsLocalWorkspace = showsLocalWorkspace
        self.workspaceHasColumns = workspaceHasColumns
        self.firstDetailOpen = firstDetailOpen
        self.hasCopyTarget = hasCopyTarget
    }
}

public enum GoatKeyboardCommandRouter {
    @MainActor
    public static func route(
        _ command: GoatKeyboardCommand,
        context: GoatKeyboardRouteContext,
        dispatcher: GoatKeyboardCommandDispatcher
    ) -> GoatKeyboardAction {
        if command == .review, !context.showsLocalWorkspace {
            return .none
        }
        if command == .commandPalette {
            return .openCommandPalette
        }
        if dispatcher.dispatch(command) {
            return .handled
        }
        if command == .copyThreadReference {
            return context.hasCopyTarget ? .copyThreadReference : .none
        }
        if command == .newTask {
            return .newThreadDraft
        }
        if command == .back {
            if context.workspaceHasColumns, context.firstDetailOpen {
                return .none
            }
            return context.canGoBack ? .goBack : .replaceWithHome
        }
        guard let thread = GoatActiveThreadPath.parse(context.pathname) else {
            return .none
        }
        switch command {
        case .files where !pathnameHasSegment(context.pathname, "files"):
            return .openFiles(environmentID: thread.environmentID, threadID: thread.threadID)
        case .terminal where !pathnameHasSegment(context.pathname, "terminal"):
            return .openTerminal(environmentID: thread.environmentID, threadID: thread.threadID)
        case .review where !pathnameHasSegment(context.pathname, "review"):
            return .openReview(environmentID: thread.environmentID, threadID: thread.threadID)
        default:
            return .none
        }
    }

    private static func pathnameHasSegment(_ pathname: String, _ segment: String) -> Bool {
        pathname.range(of: "/\(segment)(?:/|$)", options: .regularExpression) != nil
    }
}

/// Optional hardware-keyboard binding for the iPad workspace. Nil leaves current call sites unchanged.
@MainActor
public struct AdaptiveKeyboardBinding {
    public var dispatcher: GoatKeyboardCommandDispatcher
    public var pathname: String
    public var canGoBack: Bool
    public var showsLocalWorkspace: Bool
    public var hasCopyTarget: Bool
    /// The shell's "first detail page is open beside the list" flag (RN `firstWorkspaceDetailOpen`):
    /// with columns up, Back is then a no-op (HardwareKeyboardCommandProvider.tsx:207-209).
    public var firstDetailOpen: Bool
    public var onAction: (GoatKeyboardAction) -> Void

    public init(
        dispatcher: GoatKeyboardCommandDispatcher,
        pathname: String,
        canGoBack: Bool,
        showsLocalWorkspace: Bool,
        hasCopyTarget: Bool,
        firstDetailOpen: Bool = false,
        onAction: @escaping (GoatKeyboardAction) -> Void
    ) {
        self.dispatcher = dispatcher
        self.pathname = pathname
        self.canGoBack = canGoBack
        self.showsLocalWorkspace = showsLocalWorkspace
        self.hasCopyTarget = hasCopyTarget
        self.firstDetailOpen = firstDetailOpen
        self.onAction = onAction
    }

    /// RN `AdaptiveWorkspaceLayout.tsx` registers toggleSidebar unless the primary sidebar is pinned.
    public nonisolated static func enabledCommands(
        registered: Set<GoatKeyboardCommand>,
        pathname: String,
        canGoBack: Bool,
        showsLocalWorkspace: Bool,
        sidebarPinned: Bool
    ) -> Set<GoatKeyboardCommand> {
        var registered = registered
        if !sidebarPinned {
            registered.insert(.toggleSidebar)
        }
        return GoatKeyboardShortcutRegistry.enabledCommands(
            GoatKeyboardEnablementContext(
                pathname: pathname,
                registeredCommands: registered,
                canGoBack: canGoBack,
                showsLocalWorkspace: showsLocalWorkspace
            )
        )
    }
}
