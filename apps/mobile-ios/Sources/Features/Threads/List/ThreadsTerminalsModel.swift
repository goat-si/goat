import Foundation

/// Pure Terminals-roster rules for the native Threads tab.
///
/// Port of RN `apps/mobile/src/features/workspace/threadsTerminalsModel.ts` and `ThreadsTerminalsView.tsx`.
/// - The program's own report (`TerminalSessionItem.programState`) decides Needs you and Running. The host sends it only
///   to a terminal's subscribers, so a terminal this phone has not opened reads as Ready.
/// - RN also reads `hasRunningSubprocess`, which a GOAT 2 host does not send.
/// - Like RN (`threadsTerminalsModel.ts:24-28`), only status `exited` and `error` and a program error are exited;
///   `.closed` stays in the running class with a "Ready" badge.
public struct ThreadsTerminalsModel: Sendable {
    public static var screenTitle: String { TerminalL10n.string(.listTitle) }
    public static var newTerminalTitle: String { TerminalL10n.string(.newTitle) }
    public static var emptyTitle: String { TerminalL10n.string(.listEmpty) }
    public static var emptyDetail: String { TerminalL10n.string(.listEmptyDetail) }
    public static var openNewTerminalTitle: String { TerminalL10n.string(.listOpenNew) }
    public static var filterEmptyMessage: String { TerminalL10n.string(.listNoMatch) }
    public static var showAllTerminalsTitle: String { TerminalL10n.string(.listShowAll) }
    public static var fallbackThreadTitle: String { TerminalL10n.string(.listThread) }
    public static var readyBadge: String { TerminalL10n.string(.statusReady) }
    public static var runningBadge: String { TerminalL10n.string(.statusRunning) }
    public static var exitedBadge: String { TerminalL10n.string(.statusExited) }
    public static var errorBadge: String { TerminalL10n.string(.statusError) }

    private static let pathBackslash: Character = "\\"

    private init() {}

    /// RN `classifyTerminalStatus`.
    public static func classify(_ session: TerminalSessionItem) -> ThreadsTerminalRowKind {
        if session.programState?.kind == .blocked { return .needsYou }
        if session.programState?.kind == .error { return .exited }
        switch session.status {
        case .exited, .error:
            return .exited
        case .starting, .running, .reconnecting, .closed:
            return .running
        }
    }

    public static func counts(
        _ sessions: [TerminalSessionItem]
    ) -> (all: Int, needsYou: Int, running: Int, exited: Int) {
        var needsYou = 0
        var running = 0
        var exited = 0
        for session in sessions {
            switch classify(session) {
            case .needsYou:
                needsYou += 1
            case .running:
                running += 1
            case .exited:
                exited += 1
            }
        }
        return (all: sessions.count, needsYou: needsYou, running: running, exited: exited)
    }

    public static func filter(
        _ sessions: [TerminalSessionItem],
        by filter: ThreadsTerminalStatusFilter
    ) -> [TerminalSessionItem] {
        switch filter {
        case .all:
            return sessions
        case .needsYou, .running, .exited:
            return sessions.filter { classify($0) == kind(for: filter) }
        }
    }

    /// RN `terminalRowStatusBadge`: Running only while the program reports work.
    public static func badge(
        for session: TerminalSessionItem
    ) -> (kind: ThreadsTerminalRowKind, label: String) {
        let kind = classify(session)
        switch kind {
        case .needsYou:
            return (kind, filterLabel(.needsYou))
        case .exited:
            return (kind, session.status == .error ? errorBadge : exitedBadge)
        case .running:
            return (kind, session.programState?.kind == .working ? runningBadge : readyBadge)
        }
    }

    /// RN `terminalsChipCount`: raw status `running` or `starting` only.
    /// `.reconnecting` is classified running and is not included.
    public static func chipCount(_ sessions: [TerminalSessionItem]) -> Int {
        sessions.reduce(into: 0) { count, session in
            if session.status == .running || session.status == .starting {
                count += 1
            }
        }
    }

    public static func connectedSummary(machineNames: [String]) -> String {
        switch machineNames.count {
        case 0:
            return TerminalL10n.string(.listNoMachines)
        case 1:
            return String(format: TerminalL10n.string(.listMachine), machineNames[0])
        default:
            return String(format: TerminalL10n.string(.listMachines), Int64(machineNames.count))
        }
    }

    /// Sessions whose `environmentID` equals `MachineSummary.id`, in machine order,
    /// preserving session order inside a machine. Machines with no sessions are omitted.
    /// A session whose environment matches no machine is omitted from the roster.
    public static func grouped(
        _ sessions: [TerminalSessionItem],
        machines: [MachineSummary]
    ) -> [ThreadsTerminalMachineGroup] {
        machines.compactMap { machine in
            let rows = sessions.filter { $0.environmentID == machine.id }
            guard !rows.isEmpty else { return nil }
            return ThreadsTerminalMachineGroup(machine: machine, sessions: rows)
        }
    }

    /// The program's title, else the thread's, else "Thread". Does not read `metadata.title`.
    public static func headline(
        for session: TerminalSessionItem,
        threadTitles: [String: String]
    ) -> String {
        session.programState?.title ?? threadTitles[session.threadID] ?? fallbackThreadTitle
    }

    /// Folder basename of `cwd`, using the RN `basename` rules, then the program's message.
    public static func detail(for session: TerminalSessionItem) -> String {
        let folder = folderName(cwd: session.cwd)
        return session.programState?.message.map { "\(folder) · \($0)" } ?? folder
    }

    /// RN `basename`: Windows drive and UNC paths split on `/` or `\`; every other path
    /// splits on `/` only, because a backslash is legal in a POSIX folder name.
    public static func folderName(cwd: String) -> String {
        basename(cwd) ?? cwd
    }

    public static func rowAccessibilityLabel(headline: String, folder: String) -> String {
        String(format: TerminalL10n.string(.listRow), headline, folder)
    }

    public static func filterLabel(_ filter: ThreadsTerminalStatusFilter) -> String {
        switch filter {
        case .all:
            return TerminalL10n.string(.filterAll)
        case .needsYou:
            return TerminalL10n.string(.filterNeedsYou)
        case .running:
            return TerminalL10n.string(.statusRunning)
        case .exited:
            return TerminalL10n.string(.statusExited)
        }
    }

    private static func kind(for filter: ThreadsTerminalStatusFilter) -> ThreadsTerminalRowKind {
        switch filter {
        case .all, .running:
            return .running
        case .needsYou:
            return .needsYou
        case .exited:
            return .exited
        }
    }

    private static func basename(_ input: String) -> String? {
        if input.isEmpty {
            return nil
        }
        if isWindowsAbsolute(input) {
            return fileBasename(input)
        }
        let normalized = stripTrailing(input, includeBackslash: false)
        if normalized.isEmpty {
            return "/"
        }
        guard let slash = normalized.lastIndex(of: "/") else {
            return normalized
        }
        return String(normalized[normalized.index(after: slash)...])
    }

    private static func fileBasename(_ path: String) -> String {
        let trimmed = stripTrailing(path, includeBackslash: true)
        if trimmed.isEmpty {
            return path
        }
        let slash = trimmed.lastIndex(of: "/")
        let back = trimmed.lastIndex(of: pathBackslash)
        let separator: String.Index?
        switch (slash, back) {
        case let (left?, right?):
            separator = left > right ? left : right
        case let (left?, nil):
            separator = left
        case let (nil, right?):
            separator = right
        case (nil, nil):
            separator = nil
        }
        guard let separator else {
            return trimmed
        }
        return String(trimmed[trimmed.index(after: separator)...])
    }

    private static func stripTrailing(_ path: String, includeBackslash: Bool) -> String {
        var end = path.endIndex
        while end > path.startIndex {
            let previous = path.index(before: end)
            let character = path[previous]
            let isSeparator = character == "/" || (includeBackslash && character == pathBackslash)
            if !isSeparator {
                break
            }
            end = previous
        }
        return String(path[..<end])
    }

    private static func isWindowsAbsolute(_ value: String) -> Bool {
        let prefix = String(pathBackslash) + String(pathBackslash)
        if value.hasPrefix(prefix) {
            return true
        }
        return isWindowsDrive(value)
    }

    private static func isWindowsDrive(_ value: String) -> Bool {
        guard value.count >= 2 else {
            return false
        }
        let second = value.index(after: value.startIndex)
        let first = value[value.startIndex]
        guard first.isASCII, first.isLetter, value[second] == ":" else {
            return false
        }
        let third = value.index(after: second)
        if third == value.endIndex {
            return true
        }
        let mark = value[third]
        return mark == "/" || mark == pathBackslash
    }
}

public enum ThreadsTerminalStatusFilter: String, CaseIterable, Sendable, Equatable, Hashable {
    case all
    case needsYou
    case running
    case exited
}

public enum ThreadsTerminalRowKind: String, Sendable, Equatable, Hashable {
    case needsYou
    case running
    case exited
}

public struct ThreadsTerminalMachineGroup: Identifiable, Sendable, Equatable, Hashable {
    public var id: String { machine.id }
    public let machine: MachineSummary
    public let sessions: [TerminalSessionItem]

    public init(machine: MachineSummary, sessions: [TerminalSessionItem]) {
        self.machine = machine
        self.sessions = sessions
    }
}
