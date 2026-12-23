import Foundation

/// Pure terminal launcher, fleet machine key, and default execution machine logic.
/// Mirrors RN `mobileTerminalSheet.ts`, `defaultExecutionMachine.ts`, `fleetMachineKey.ts`,
/// `threadMachine.ts`, `MachinePicker.tsx`, `modelOptions.ts`, and `terminalLabels.ts`.
public enum TerminalLauncherLogic: Sendable {
    public static let recentFolderLimit = 6
    public static let homeFolder = "~"
    public static let terminalMachineSearchMin = 5
    public static let recentMachineLimit = 3
    public static let noProjectStartLocationID = "goat2-folder:~"

    private static let remoteMachineKeyPrefix = "goat2-fleet-remote:"
    private static let uriComponentAllowed = CharacterSet(
        charactersIn: "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_.!~*'()"
    )

    // MARK: - Fleet Machine Keys

    public static func remoteMachineKey(environmentId: String, nodeId: String) -> String {
        "\(remoteMachineKeyPrefix)\(encodeURIComponent(environmentId)):\(encodeURIComponent(nodeId))"
    }

    public static func machineTransportId(_ key: String) -> String {
        guard key.hasPrefix(remoteMachineKeyPrefix) else { return key }
        let rest = key.dropFirst(remoteMachineKeyPrefix.count)
        guard let separator = rest.firstIndex(of: ":") else { return key }
        return decodeURIComponent(String(rest[..<separator])) ?? key
    }

    public static func parseRemoteMachineKey(_ key: String) -> (environmentId: String, nodeId: String)? {
        guard key.hasPrefix(remoteMachineKeyPrefix) else { return nil }
        let rest = key.dropFirst(remoteMachineKeyPrefix.count)
        guard let separator = rest.firstIndex(of: ":") else { return nil }
        guard
            let environmentId = decodeURIComponent(String(rest[..<separator])),
            let nodeId = decodeURIComponent(String(rest[rest.index(after: separator)...]))
        else { return nil }
        return (environmentId: environmentId, nodeId: nodeId)
    }

    public static func threadMachineKey(
        environmentId: String,
        threadId: String,
        remoteMachineNodeId: String?
    ) -> String {
        if let remoteMachineNodeId {
            return remoteMachineKey(environmentId: environmentId, nodeId: remoteMachineNodeId)
        }
        let remoteThreadPrefix = "goat2-remote:"
        if threadId.hasPrefix(remoteThreadPrefix) {
            let afterPrefix = threadId.dropFirst(remoteThreadPrefix.count)
            if let separator = afterPrefix.firstIndex(of: ":") {
                let rawNodeId = afterPrefix[..<separator]
                let tail = afterPrefix[afterPrefix.index(after: separator)...]
                let hasLineBreak = tail.unicodeScalars.contains {
                    $0 == "\n" || $0 == "\r" || $0 == "\u{2028}" || $0 == "\u{2029}"
                }
                if !rawNodeId.isEmpty, !tail.isEmpty, !hasLineBreak,
                   let decodedNodeId = decodeURIComponent(String(rawNodeId)) {
                    return remoteMachineKey(environmentId: environmentId, nodeId: decodedNodeId)
                }
            }
        }
        return environmentId
    }

    // MARK: - Folder Paths & Chips

    public static func isAbsoluteFolder(_ path: String) -> Bool {
        if path.hasPrefix("/") || path.hasPrefix("\\\\") { return true }
        let bytes = Array(path.utf8)
        guard bytes.count >= 3 else { return false }
        return isAsciiLetter(bytes[0]) && bytes[1] == 58 && (bytes[2] == 47 || bytes[2] == 92)
    }

    public static func isHomeRelative(_ path: String) -> Bool {
        path == homeFolder || path.hasPrefix("~/")
    }

    public static func trimTrailingSlash(_ path: String) -> String {
        guard path.count > 1 else { return path }
        var end = path.endIndex
        while end > path.startIndex {
            let prev = path.index(before: end)
            if path[prev] == "/" || path[prev] == "\\" {
                end = prev
            } else {
                break
            }
        }
        return end == path.startIndex ? path : String(path[..<end])
    }

    public struct FolderChip: Identifiable, Sendable, Equatable, Hashable {
        public var id: String { path }
        public let path: String
        public let label: String

        public init(path: String, label: String) {
            self.path = path
            self.label = label
        }
    }

    public struct FolderUsage: Sendable, Equatable {
        public let path: String
        public let usedAtMs: Int64

        public init(path: String, usedAtMs: Int64) {
            self.path = path
            self.usedAtMs = usedAtMs
        }
    }

    public static func recentFolderChips(_ folders: [FolderUsage]) -> [FolderChip] {
        var newestByPath: [String: Int64] = [:]
        var insertionOrder: [String] = []
        for folder in folders {
            let path = trimTrailingSlash(folder.path.trimmingCharacters(in: .whitespacesAndNewlines))
            if path.isEmpty || path == homeFolder { continue }
            if let existing = newestByPath[path] {
                if folder.usedAtMs > existing { newestByPath[path] = folder.usedAtMs }
            } else {
                newestByPath[path] = folder.usedAtMs
                insertionOrder.append(path)
            }
        }

        let sortedPaths = insertionOrder.sorted {
            (newestByPath[$0] ?? Int64.min) > (newestByPath[$1] ?? Int64.min)
        }
        var chips = sortedPaths.prefix(recentFolderLimit).map {
            FolderChip(path: $0, label: folderLabel($0))
        }
        chips.append(FolderChip(path: homeFolder, label: homeFolder))
        return chips
    }

    public enum SheetFolderResult: Sendable, Equatable {
        case ok(String)
        case empty
        case notAbsolute

        public var path: String? {
            if case .ok(let path) = self { return path }
            return nil
        }

        public var isOk: Bool {
            if case .ok = self { return true }
            return false
        }
    }

    public static func resolveTerminalSheetFolder(_ input: String) -> SheetFolderResult {
        let path = input.trimmingCharacters(in: .whitespacesAndNewlines)
        if path.isEmpty { return .empty }
        if isHomeRelative(path) || isAbsoluteFolder(path) { return .ok(path) }
        return .notAbsolute
    }

    public static func homeRelativeCd(_ path: String) -> String? {
        if path == homeFolder { return "cd ~\r" }
        guard path.hasPrefix("~/") else { return nil }
        var rest = String(path.dropFirst(2))
        while rest.hasSuffix("/") { rest.removeLast() }
        if rest.isEmpty { return "cd ~\r" }
        if rest.unicodeScalars.contains(where: { $0.value <= 0x1F || $0.value == 0x7F }) { return nil }
        if rest.split(separator: "/", omittingEmptySubsequences: false).contains("..") { return nil }
        let escaped = rest.replacingOccurrences(of: "'", with: "'\\''")
        return "cd ~/'\(escaped)'\r"
    }

    // MARK: - Launcher Machine List

    public struct LauncherMachineInput: Sendable, Equatable {
        public let id: String
        public let label: String
        public let online: Bool
        public let lastUsedAtMs: Int64

        public init(id: String, label: String, online: Bool, lastUsedAtMs: Int64) {
            self.id = id
            self.label = label
            self.online = online
            self.lastUsedAtMs = lastUsedAtMs
        }
    }

    public struct LauncherMachineRow: Identifiable, Sendable, Equatable, Hashable {
        public let id: String
        public let label: String
        public let online: Bool
        public let lastUsedAtMs: Int64
        public let disabled: Bool

        public init(id: String, label: String, online: Bool, lastUsedAtMs: Int64, disabled: Bool) {
            self.id = id
            self.label = label
            self.online = online
            self.lastUsedAtMs = lastUsedAtMs
            self.disabled = disabled
        }
    }

    public struct LauncherMachineList: Sendable, Equatable {
        public let searchVisible: Bool
        public let recent: [LauncherMachineRow]
        public let others: [LauncherMachineRow]

        public init(searchVisible: Bool, recent: [LauncherMachineRow], others: [LauncherMachineRow]) {
            self.searchVisible = searchVisible
            self.recent = recent
            self.others = others
        }
    }

    public static func terminalLauncherMachines(
        machines: [LauncherMachineInput],
        lastPickedId: String?,
        query: String
    ) -> LauncherMachineList {
        let searchVisible = machines.count >= terminalMachineSearchMin
        let normalizedQuery = searchVisible ? searchKey(query) : ""
        if !normalizedQuery.isEmpty {
            let matches = machines
                .filter { searchKey($0.label).contains(normalizedQuery) }
                .sorted(by: byOnlineThenName)
                .map(toMachineRow)
            return LauncherMachineList(searchVisible: searchVisible, recent: [], others: matches)
        }

        let recentInputs: [LauncherMachineInput] = searchVisible
            ? Array(
                machines
                    .filter { $0.id == lastPickedId || $0.lastUsedAtMs > 0 }
                    .sorted { recentBefore($0, $1, lastPickedId: lastPickedId) }
                    .prefix(recentMachineLimit)
            )
            : []

        let pinnedIds = Set(recentInputs.map(\.id))
        let otherInputs = machines.filter { !pinnedIds.contains($0.id) }.sorted(by: byOnlineThenName)
        return LauncherMachineList(
            searchVisible: searchVisible,
            recent: recentInputs.map(toMachineRow),
            others: otherInputs.map(toMachineRow)
        )
    }

    public static func defaultLauncherMachineId(
        machines: [LauncherMachineInput],
        lastPickedId: String?
    ) -> String? {
        let online = machines.filter(\.online)
        if let lastPickedId, let picked = online.first(where: { $0.id == lastPickedId }) {
            return picked.id
        }
        if let used = online.filter({ $0.lastUsedAtMs > 0 }).sorted(by: { $0.lastUsedAtMs > $1.lastUsedAtMs }).first {
            return used.id
        }
        return online.sorted(by: byOnlineThenName).first?.id
    }

    // MARK: - Default Execution Machine

    public static func isMachineNodeId(_ value: String?) -> Bool {
        guard let value, !value.isEmpty else { return false }
        let bytes = Array(value.utf8)
        guard bytes.count <= 256, let first = bytes.first, isAsciiAlphaNum(first) else { return false }
        return bytes.dropFirst().allSatisfy {
            isAsciiAlphaNum($0) || $0 == 46 || $0 == 95 || $0 == 45
        }
    }

    public enum DefaultExecutionMachineChoice: Sendable, Equatable {
        case last
        case hub
        case machine(nodeId: String)
    }

    public static func parseDefaultExecutionMachine(_ raw: String?) -> DefaultExecutionMachineChoice? {
        guard let raw else { return nil }
        if raw == "last" { return .last }
        if raw == "hub" { return .hub }
        return isMachineNodeId(raw) ? .machine(nodeId: raw) : nil
    }

    public static func normalizeLastExecutionMachine(_ raw: String?) -> String? {
        guard let raw, isMachineNodeId(raw) else { return nil }
        return raw
    }

    public struct ExecutionMachineCandidate: Sendable, Equatable {
        public let environmentId: String
        public let nodeId: String
        public let name: String
        public let available: Bool

        public init(environmentId: String, nodeId: String, name: String, available: Bool) {
            self.environmentId = environmentId
            self.nodeId = nodeId
            self.name = name
            self.available = available
        }
    }

    public enum ExecutionMachineSource: Sendable, Equatable {
        case last
        case hub
        case machine
    }

    public enum ExecutionMachineUnavailableReason: Sendable, Equatable {
        case offline
        case removed
    }

    public enum ResolvedExecutionMachine: Sendable, Equatable {
        case local(source: ExecutionMachineSource)
        case remote(source: ExecutionMachineSource, nodeId: String, name: String)
        case unavailable(
            source: ExecutionMachineSource,
            nodeId: String,
            name: String?,
            reason: ExecutionMachineUnavailableReason
        )
        case pending(source: ExecutionMachineSource?)
    }

    public static func resolveDefaultExecutionMachine(
        setting: String?,
        settingsKnown: Bool,
        lastUsedNodeId: String?,
        localNodeId: String?,
        hubNodeId: String?,
        fleetKnown: Bool,
        machines: [ExecutionMachineCandidate]
    ) -> ResolvedExecutionMachine {
        if !settingsKnown { return .pending(source: nil) }
        let choice = parseDefaultExecutionMachine(setting ?? "last") ?? .last
        switch choice {
        case .last:
            let last = normalizeLastExecutionMachine(lastUsedNodeId)
            if last == nil || last == localNodeId { return .local(source: .last) }
            if !fleetKnown { return .pending(source: .last) }
            guard let last, let machine = machines.first(where: { $0.nodeId == last && $0.available }) else {
                return .local(source: .last)
            }
            return .remote(source: .last, nodeId: machine.nodeId, name: machine.name)

        case .hub:
            if !fleetKnown { return .pending(source: .hub) }
            guard let hubNodeId else { return .local(source: .hub) }
            return resolveTarget(
                source: .hub,
                nodeId: hubNodeId,
                localNodeId: localNodeId,
                fleetKnown: fleetKnown,
                machines: machines
            )

        case .machine(let nodeId):
            return resolveTarget(
                source: .machine,
                nodeId: nodeId,
                localNodeId: localNodeId,
                fleetKnown: fleetKnown,
                machines: machines
            )
        }
    }

    public static func resolvedEnvironmentId(
        resolution: ResolvedExecutionMachine,
        primaryEnvironmentId: String?,
        machines: [ExecutionMachineCandidate]
    ) -> String? {
        switch resolution {
        case .local:
            return primaryEnvironmentId
        case .remote(_, let nodeId, _):
            return machines.first(where: { $0.nodeId == nodeId })?.environmentId
        case .unavailable, .pending:
            return nil
        }
    }

    public static func machineBlockMessage(resolution: ResolvedExecutionMachine) -> String? {
        switch resolution {
        case .pending:
            return TerminalL10n.string(.findingDefault)
        case .unavailable(_, let nodeId, let name, .offline):
            return TerminalL10n.format(.machineOffline, name ?? nodeId)
        case .unavailable(_, let nodeId, let name, .removed):
            return TerminalL10n.format(.machineRemoved, name ?? nodeId)
        case .local, .remote:
            return nil
        }
    }

    // MARK: - Model Selection & Terminal IDs

    public static func resolveNewTaskModelSelection(
        modelOptions: [TerminalLauncherModelOption]
    ) -> TerminalLauncherModelSelection? {
        if let preferred = modelOptions.first(where: { $0.isDefault && !$0.isUnavailable }) {
            return preferred.selection
        }
        return modelOptions.first(where: { !$0.isUnavailable })?.selection
    }

    public static func nextOpenTerminalId(listedTerminalIds: [String], uniqueSuffix: String) -> String {
        let usedNumbers = Set(listedTerminalIds.compactMap(terminalNumber))
        var nextIndex = 1
        while usedNumbers.contains(String(nextIndex)) { nextIndex += 1 }
        return "term-\(nextIndex)-\(uniqueSuffix)"
    }

    // MARK: - Private Helpers

    private static func resolveTarget(
        source: ExecutionMachineSource,
        nodeId: String,
        localNodeId: String?,
        fleetKnown: Bool,
        machines: [ExecutionMachineCandidate]
    ) -> ResolvedExecutionMachine {
        if let localNodeId, nodeId == localNodeId { return .local(source: source) }
        if !fleetKnown { return .pending(source: source) }
        guard let machine = machines.first(where: { $0.nodeId == nodeId }) else {
            return .unavailable(source: source, nodeId: nodeId, name: nil, reason: .removed)
        }
        if !machine.available {
            return .unavailable(source: source, nodeId: nodeId, name: machine.name, reason: .offline)
        }
        return .remote(source: source, nodeId: nodeId, name: machine.name)
    }

    private static func folderLabel(_ path: String) -> String {
        ThreadProjectLabel.folderLabel(path, nil)
            ?? path.split(whereSeparator: { $0 == "/" || $0 == "\\" }).last.map(String.init)
            ?? path
    }

    private static func searchKey(_ text: String) -> String {
        text.precomposedStringWithCanonicalMapping
            .lowercased()
            .trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private static func byOnlineThenName(_ lhs: LauncherMachineInput, _ rhs: LauncherMachineInput) -> Bool {
        if lhs.online != rhs.online { return lhs.online && !rhs.online }
        return lhs.label.localizedCompare(rhs.label) == .orderedAscending
    }

    private static func recentBefore(
        _ lhs: LauncherMachineInput,
        _ rhs: LauncherMachineInput,
        lastPickedId: String?
    ) -> Bool {
        let lhsPicked = lastPickedId != nil && lhs.id == lastPickedId
        let rhsPicked = lastPickedId != nil && rhs.id == lastPickedId
        if lhsPicked != rhsPicked { return lhsPicked }
        return lhs.lastUsedAtMs > rhs.lastUsedAtMs
    }

    private static func toMachineRow(_ machine: LauncherMachineInput) -> LauncherMachineRow {
        LauncherMachineRow(
            id: machine.id,
            label: machine.label,
            online: machine.online,
            lastUsedAtMs: machine.lastUsedAtMs,
            disabled: !machine.online
        )
    }

    private static func encodeURIComponent(_ value: String) -> String {
        value.addingPercentEncoding(withAllowedCharacters: uriComponentAllowed) ?? value
    }

    private static func decodeURIComponent(_ value: String) -> String? {
        let input = Array(value.utf8)
        var output: [UInt8] = []
        output.reserveCapacity(input.count)
        var index = 0
        while index < input.count {
            let byte = input[index]
            if byte == 37 { // %
                guard
                    index + 2 < input.count,
                    let high = hexValue(input[index + 1]),
                    let low = hexValue(input[index + 2])
                else { return nil }
                output.append((high << 4) | low)
                index += 3
            } else {
                output.append(byte)
                index += 1
            }
        }
        return String(bytes: output, encoding: .utf8)
    }

    private static func terminalNumber(_ terminalId: String) -> String? {
        let raw = Array(terminalId.utf8)
        var bytes: [UInt8] = []
        bytes.reserveCapacity(raw.count)
        for byte in raw {
            guard byte < 128 else { return nil }
            bytes.append(byte >= 65 && byte <= 90 ? byte + 32 : byte)
        }

        let terminalPrefix: [UInt8] = [116, 101, 114, 109, 105, 110, 97, 108, 45] // "terminal-"
        let termPrefix: [UInt8] = [116, 101, 114, 109, 45] // "term-"
        let index: Int
        if bytes.starts(with: terminalPrefix) {
            index = terminalPrefix.count
        } else if bytes.starts(with: termPrefix) {
            index = termPrefix.count
        } else {
            return nil
        }

        var cursor = index
        while cursor < bytes.count, bytes[cursor] >= 48 && bytes[cursor] <= 57 { cursor += 1 }
        guard cursor > index else { return nil }
        let digits = String(bytes: bytes[index..<cursor], encoding: .ascii)
        if cursor == bytes.count { return digits }

        // Optional UUID suffix: -[\da-f]{8}-[\da-f]{4}-[\da-f]{4}-[\da-f]{4}-[\da-f]{12}
        guard bytes.count - cursor == 37 else { return nil }
        for offset in 0..<37 {
            let b = bytes[cursor + offset]
            if offset == 0 || offset == 9 || offset == 14 || offset == 19 || offset == 24 {
                guard b == 45 else { return nil }
            } else {
                guard hexValue(b) != nil else { return nil }
            }
        }
        return digits
    }

    private static func isAsciiLetter(_ byte: UInt8) -> Bool {
        (byte >= 65 && byte <= 90) || (byte >= 97 && byte <= 122)
    }

    private static func isAsciiAlphaNum(_ byte: UInt8) -> Bool {
        isAsciiLetter(byte) || (byte >= 48 && byte <= 57)
    }

    private static func hexValue(_ byte: UInt8) -> UInt8? {
        switch byte {
        case 48...57: return byte - 48
        case 65...70: return byte - 55
        case 97...102: return byte - 87
        default: return nil
        }
    }
}
