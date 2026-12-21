import Foundation
import Observation
import SwiftUI
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// One child thread started or messaged during a turn (`thread_created` or GOAT `thread.launch`/`task.create`/`thread.send`),
/// matching RN `MobileTurnThreadTarget` (`packages/shared/src/turnThreadTargets.ts`).
public struct ThreadFeedTurnThreadTarget: Identifiable, Sendable, Equatable, Hashable {
    public enum Via: String, Sendable, Equatable, Hashable {
        case launch
        case send
    }

    public let threadID: String
    public let title: String?
    public let via: Via
    public let machineNodeID: String?
    public let machineName: String?
    public let modelLabel: String?
    /// True when the wire payload carried authoritative machine placement (`targetMachine` or non-omitted tool output).
    public let placed: Bool
    /// Source tool item ID when output was omitted so `TurnThreadCardsView` can lazily fetch `get_turn_item` for `peerNodeId`/`host`.
    public let pendingSourceItemID: String?
    public let pendingSourceRunID: String?

    public var id: String {
        "\(machineNodeID ?? machineName ?? ""):\(threadID)"
    }

    public init(
        threadID: String, title: String? = nil, via: Via = .launch, machineNodeID: String? = nil,
        machineName: String? = nil, modelLabel: String? = nil, placed: Bool = false,
        pendingSourceItemID: String? = nil, pendingSourceRunID: String? = nil
    ) {
        self.threadID = threadID; self.title = title; self.via = via
        self.machineNodeID = machineNodeID; self.machineName = machineName
        self.modelLabel = modelLabel; self.placed = placed
        self.pendingSourceItemID = pendingSourceItemID; self.pendingSourceRunID = pendingSourceRunID
    }
}

/// Pure RN-parity projector for `TurnThreadCards` (`packages/shared/src/turnThreadTargets.ts` &
/// `apps/mobile/src/features/threads/turnThreadCards.logic.ts`).
public enum TurnThreadCardsProjector {
    private static let launchToolSuffixes: Set<String> = [
        "thread.launch", "thread_launch", "goat_thread_launch",
        "create_threads", "goat_ssh_thread_launch", "ssh_thread_launch",
        "task.create", "task_create", "delegate_task",
    ]
    private static let sendToolSuffixes: Set<String> = [
        "thread.send", "thread_send", "goat_thread_send",
    ]
    private static let serverAliases: Set<String> = [
        "goat", "goatdirect", "goat-direct", "goat_direct", "t3-code", "t3_code", "t3code",
    ]

    /// Extracts thread targets from a completed `dynamic_tool` item (`thread.launch`, `task.create`, `thread.send`, etc.).
    public static func targetsFromDynamicTool(
        item: [String: Any],
        itemID: String,
        runID: String?,
        toolName: String,
        outputOmitted: Bool
    ) -> [ThreadFeedTurnThreadTarget] {
        let normalized = canonicalToolName(toolName, input: item["input"])
        let via: ThreadFeedTurnThreadTarget.Via
        if launchToolSuffixes.contains(normalized) {
            via = .launch
        } else if sendToolSuffixes.contains(normalized) {
            via = .send
        } else {
            return []
        }

        let inputObj = unwrapCallInput(item["input"])
        let outputMeta = item["outputMeta"] as? [String: Any]
        let parsedResult = unwrapToolResult(item["output"])
        var records: [[String: Any]] = []
        if let dict = parsedResult as? [String: Any] {
            if let threads = dict["threads"] as? [[String: Any]], !threads.isEmpty {
                records = threads
            } else {
                records = [dict]
            }
        }
        var threadIDs: [String] = []
        for rec in records {
            if let tid = nonEmptyString(rec["threadId"])
                ?? nonEmptyString((rec["thread"] as? [String: Any])?["threadId"]),
               !threadIDs.contains(tid) {
                threadIDs.append(tid)
            }
        }
        if threadIDs.isEmpty {
            if let metaThreads = outputMeta?["threads"] as? [Any] {
                for entry in metaThreads {
                    let tid = (entry as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
                        ?? nonEmptyString((entry as? [String: Any])?["threadId"])
                        ?? nonEmptyString(((entry as? [String: Any])?["thread"] as? [String: Any])?["threadId"])
                    if let tid, !tid.isEmpty, !threadIDs.contains(tid) { threadIDs.append(tid) }
                }
            }
            if threadIDs.isEmpty,
               let metaTID = nonEmptyString(outputMeta?["threadId"])
                ?? nonEmptyString((outputMeta?["thread"] as? [String: Any])?["threadId"]) {
                threadIDs.append(metaTID)
            }
        }
        guard !threadIDs.isEmpty else { return [] }

        let first = records.first ?? [:]
        let nodeID = nonEmptyString(first["peerNodeId"])
            ?? nonEmptyString((first["machine"] as? [String: Any])?["nodeId"])
        let host: String? = (via == .send || nodeID != nil)
            ? (nonEmptyString(first["host"]) ?? nonEmptyString((first["machine"] as? [String: Any])?["name"]))
            : nil
        let argTitle = nonEmptyString(inputObj?["title"])
        let resultTitle = nonEmptyString(first["title"])
        let title = (via == .send || threadIDs.count > 1) ? nil : (argTitle ?? resultTitle)
        let placed = !outputOmitted

        return threadIDs.map { tid in
            ThreadFeedTurnThreadTarget(
                threadID: tid,
                title: title,
                via: via,
                machineNodeID: nodeID,
                machineName: host,
                modelLabel: nil,
                placed: placed,
                pendingSourceItemID: placed ? nil : itemID,
                pendingSourceRunID: placed ? nil : runID
            )
        }
    }

    /// Collects and deduplicates all child thread targets for `runID` across all entries in the feed
    /// (including folded work), matching RN `collectTurnThreadTargets` (`turnThreadTargets.ts:138-183`).
    public static func targets(
        in entries: [ThreadFeedSourceEntry],
        forRunID runID: String
    ) -> [ThreadFeedTurnThreadTarget] {
        guard !runID.isEmpty else { return [] }
        var collected: [ThreadFeedTurnThreadTarget] = []
        for entry in entries {
            guard case .activity(let act) = entry, act.runID == runID else { continue }
            var candidates = act.turnThreadTargets
            if candidates.isEmpty, act.kind == .threadCreated, let tid = nonEmptyString(act.notifiedChildThreadID) {
                candidates = [ThreadFeedTurnThreadTarget(
                    threadID: tid,
                    title: nonEmptyString(act.label),
                    via: .launch,
                    machineNodeID: nonEmptyString(act.targetMachineNodeID),
                    machineName: nonEmptyString(act.targetMachineName),
                    modelLabel: nonEmptyString(act.detail),
                    placed: act.targetMachineNodeID != nil || act.targetMachineName != nil
                )]
            }
            for next in candidates {
                if let idx = collected.firstIndex(where: { sameTarget($0, next) }) {
                    collected[idx] = mergeTargets(collected[idx], next)
                } else {
                    collected.append(next)
                }
            }
        }
        return collected
    }

    /// Resolves a pending target's machine placement (`peerNodeId` / `host` / `title`) from lazy `get_turn_item` JSON
    /// (RN `keptResultPlace`, `turnThreadTargets.ts:196-204`).
    public static func resolvePendingTarget(
        _ target: ThreadFeedTurnThreadTarget,
        fromRawJSON rawJSON: String
    ) -> ThreadFeedTurnThreadTarget? {
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(rawJSON) else { return nil }
        let unwrapped = (root["value"] as? [String: Any]) ?? root
        let itemObj = (unwrapped["turnItem"] as? [String: Any])
            ?? (unwrapped["item"] as? [String: Any])
            ?? unwrapped
        let bodyObj = (itemObj["body"] as? [String: Any]) ?? itemObj
        if (bodyObj["outputOmitted"] as? Bool) == true || (bodyObj["output_omitted"] as? Bool) == true {
            return nil
        }
        let parsedResult = unwrapToolResult(bodyObj["output"] ?? itemObj["output"])
        var records: [[String: Any]] = []
        if let dict = parsedResult as? [String: Any] {
            if let threads = dict["threads"] as? [[String: Any]], !threads.isEmpty {
                records = threads
            } else {
                records = [dict]
            }
        }
        guard let matched = records.first(where: { rec in
            let tid = nonEmptyString(rec["threadId"])
                ?? nonEmptyString((rec["thread"] as? [String: Any])?["threadId"])
            return tid == target.threadID
        }) else {
            return nil
        }
        let nodeID = nonEmptyString(matched["peerNodeId"])
            ?? nonEmptyString((matched["machine"] as? [String: Any])?["nodeId"])
        // RN `turnThreadTargets.ts:102, 196-204`: a local launch's result names this machine in `host`, so only
        // record `host` when the call is a `send` or carries a remote `peerNodeId`.
        let host: String? = (target.via == .send || nodeID != nil)
            ? (nonEmptyString(matched["host"]) ?? nonEmptyString((matched["machine"] as? [String: Any])?["name"]))
            : nil
        let resolvedTitle = target.title ?? nonEmptyString(matched["title"])
        return ThreadFeedTurnThreadTarget(
            threadID: target.threadID,
            title: resolvedTitle,
            via: target.via,
            machineNodeID: nodeID ?? target.machineNodeID,
            machineName: host ?? target.machineName,
            modelLabel: target.modelLabel,
            placed: true,
            pendingSourceItemID: nil,
            pendingSourceRunID: nil
        )
    }

    /// Computes the thread identifier passed to `onOpenThread` so child threads launched on another machine
    /// route directly to their target machine via `goat2-remote:<nodeId>:<rawThreadId>` (and inherit context peer
    /// when launched from inside a relayed remote thread).
    public static func destinationThreadID(
        for target: ThreadFeedTurnThreadTarget,
        currentThreadID: String?,
        currentEnvironmentID: String?
    ) -> String {
        openThreadIdentifier(
            threadID: target.threadID,
            targetMachineNodeID: target.machineNodeID,
            currentThreadID: currentThreadID,
            currentEnvironmentID: currentEnvironmentID
        )
    }

    public static func openThreadIdentifier(
        threadID: String,
        targetMachineNodeID: String?,
        currentThreadID: String? = nil,
        currentEnvironmentID: String? = nil
    ) -> String {
        let trimmedThread = threadID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedThread.isEmpty else { return threadID }
        if trimmedThread.hasPrefix("goat2-remote:") || HostScopedThreadID.parse(trimmedThread) != nil {
            return trimmedThread
        }
        let currentEnv = currentEnvironmentID?.trimmingCharacters(in: .whitespacesAndNewlines)
        let explicitNode = targetMachineNodeID?.trimmingCharacters(in: .whitespacesAndNewlines)
        let contextNode = currentThreadID.flatMap(remoteContextNodeID(from:))
        let effectiveNode = (explicitNode?.isEmpty == false ? explicitNode : nil) ?? contextNode
        if let effectiveNode, !effectiveNode.isEmpty, effectiveNode != currentEnv {
            let encodedNode = effectiveNode.replacingOccurrences(of: ":", with: "%3A")
            return "goat2-remote:\(encodedNode):\(trimmedThread)"
        }
        return trimmedThread
    }

    static func remoteContextNodeID(from threadID: String) -> String? {
        let raw = HostScopedThreadID.rawThreadID(from: threadID)
        guard raw.hasPrefix("goat2-remote:") else { return nil }
        let rest = raw.dropFirst("goat2-remote:".count)
        guard let colon = rest.firstIndex(of: ":") else { return nil }
        let rawNode = String(rest[..<colon])
        let decoded = (rawNode.removingPercentEncoding ?? rawNode).trimmingCharacters(in: .whitespacesAndNewlines)
        return decoded.isEmpty ? nil : decoded
    }

    // MARK: - Private Helpers

    private static func sameTarget(_ lhs: ThreadFeedTurnThreadTarget, _ rhs: ThreadFeedTurnThreadTarget) -> Bool {
        guard lhs.threadID == rhs.threadID else { return false }
        if lhs.placed && rhs.placed {
            return lhs.machineNodeID == rhs.machineNodeID && lhs.machineName == rhs.machineName
        }
        if !lhs.placed && !rhs.placed { return true }
        let placed = lhs.placed ? lhs : rhs
        return placed.via == .launch || (placed.machineNodeID == nil && placed.machineName == nil)
    }

    private static func mergeTargets(_ lhs: ThreadFeedTurnThreadTarget, _ rhs: ThreadFeedTurnThreadTarget) -> ThreadFeedTurnThreadTarget {
        let placedBy: ThreadFeedTurnThreadTarget? = lhs.placed ? lhs : (rhs.placed ? rhs : nil)
        let pendingItem = placedBy == nil ? (lhs.pendingSourceItemID ?? rhs.pendingSourceItemID) : nil
        let pendingRun = placedBy == nil ? (lhs.pendingSourceRunID ?? rhs.pendingSourceRunID) : nil
        return ThreadFeedTurnThreadTarget(
            threadID: lhs.threadID,
            title: lhs.title ?? rhs.title,
            via: (lhs.via == .launch || rhs.via == .launch) ? .launch : .send,
            machineNodeID: placedBy?.machineNodeID ?? lhs.machineNodeID ?? rhs.machineNodeID,
            machineName: placedBy?.machineName ?? lhs.machineName ?? rhs.machineName,
            modelLabel: lhs.modelLabel ?? rhs.modelLabel,
            placed: placedBy != nil,
            pendingSourceItemID: pendingItem,
            pendingSourceRunID: pendingRun
        )
    }

    private static func canonicalToolName(_ rawName: String, input: Any?) -> String {
        var name = rawName.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        for mcpPrefix in ["mcp__", "mcp_", "mcp-"] where name.hasPrefix(mcpPrefix) {
            name = String(name.dropFirst(mcpPrefix.count))
        }
        for sep in ["__", ":", "/", " · ", " "] {
            if let range = name.range(of: sep) {
                let server = String(name[..<range.lowerBound]).trimmingCharacters(in: .whitespaces)
                if serverAliases.contains(server) {
                    name = String(name[range.upperBound...]).trimmingCharacters(in: .whitespaces)
                    break
                }
            }
        }
        for alias in serverAliases {
            for sep in ["_", "-", "."] where name.hasPrefix("\(alias)\(sep)") {
                let rest = String(name.dropFirst(alias.count + 1))
                if rest == "call" || rest == "goat_call" || launchToolSuffixes.contains(rest) || sendToolSuffixes.contains(rest)
                    || launchToolSuffixes.contains("goat_\(rest)") || sendToolSuffixes.contains("goat_\(rest)") {
                    name = rest
                    break
                }
            }
        }
        if name == "call" || name == "goat_call" || name == "goat.call" {
            if let rawDict = input as? [String: Any] {
                if let path = nonEmptyString(rawDict["path"])?.lowercased() ?? nonEmptyString(rawDict["tool"])?.lowercased() {
                    return path
                }
                if let argsDict = rawDict["arguments"] as? [String: Any],
                   let path = nonEmptyString(argsDict["path"])?.lowercased() ?? nonEmptyString(argsDict["tool"])?.lowercased() {
                    return path
                }
            }
        }
        return name
    }

    private static func unwrapCallInput(_ raw: Any?) -> [String: Any]? {
        guard let dict = raw as? [String: Any] else { return nil }
        if let args = dict["args"] as? [String: Any] { return args }
        if let args = dict["arguments"] as? [String: Any] { return args }
        return dict
    }

    private static func unwrapToolResult(_ raw: Any?, depth: Int = 0) -> Any? {
        guard depth < 4, let raw else { return nil }
        if let str = raw as? String {
            guard let data = str.data(using: .utf8),
                  let parsed = try? JSONSerialization.jsonObject(with: data, options: [.fragmentsAllowed]) else {
                return nil
            }
            return unwrapToolResult(parsed, depth: depth + 1)
        }
        guard let dict = raw as? [String: Any] else { return raw }
        if let structured = dict["structuredContent"] as? [String: Any] {
            return unwrapToolResult(structured, depth: depth + 1)
        }
        if (dict["status"] as? String) == "ok", let value = dict["value"] {
            return unwrapToolResult(value, depth: depth + 1)
        }
        if let content = dict["content"] as? [[String: Any]], let first = content.first {
            return unwrapToolResult(first["text"], depth: depth + 1)
        }
        return dict
    }

    private static func nonEmptyString(_ raw: Any?) -> String? {
        guard let str = raw as? String else { return nil }
        let trimmed = str.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }
}

// MARK: - TurnThreadCardsView (RN `apps/mobile/src/features/threads/TurnThreadCards.tsx`)

/// Renders tappable cards under a settled assistant reply for child threads launched or messaged during that turn.
public struct TurnThreadCardsView: View {
    public static let visibleCardLimit = 3

    @Environment(\.goatPalette) private var palette
    @Environment(\.goatHaptics) private var haptics
    public let targets: [ThreadFeedTurnThreadTarget]
    public let currentThreadID: String?
    public let currentEnvironmentID: String?
    public let onOpenThread: ((String) -> Void)?
    public let resolveKeptOutput: (@Sendable (_ itemID: String, _ runID: String?) async -> String?)?

    @State private var showAll = false

    public init(
        targets: [ThreadFeedTurnThreadTarget], currentThreadID: String? = nil, currentEnvironmentID: String? = nil,
        onOpenThread: ((String) -> Void)? = nil,
        resolveKeptOutput: (@Sendable (_ itemID: String, _ runID: String?) async -> String?)? = nil
    ) {
        self.targets = targets; self.currentThreadID = currentThreadID
        self.currentEnvironmentID = currentEnvironmentID; self.onOpenThread = onOpenThread
        self.resolveKeptOutput = resolveKeptOutput
    }

    public var body: some View {
        if !targets.isEmpty {
            let shown = showAll ? targets : Array(targets.prefix(Self.visibleCardLimit))
            let hidden = targets.count - shown.count
            VStack(alignment: .leading, spacing: 6) {
                ForEach(shown) { target in
                    TurnThreadCardRow(
                        target: target,
                        currentThreadID: currentThreadID,
                        currentEnvironmentID: currentEnvironmentID,
                        onOpenThread: onOpenThread,
                        resolveKeptOutput: resolveKeptOutput
                    )
                }
                if hidden > 0 {
                    Button {
                        haptics?.selectionTick()
                        showAll = true
                    } label: {
                        Text("+\(hidden) more")
                            .font(.caption.weight(.medium))
                            .foregroundStyle(palette.foregroundMuted.color)
                            .padding(.horizontal, 8)
                            .padding(.vertical, 4)
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Show \(hidden) more threads")
                }
            }
            .padding(.top, 8)
        }
    }
}

private struct TurnThreadCardRow: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.goatHaptics) private var haptics
    let target: ThreadFeedTurnThreadTarget
    let currentThreadID: String?
    let currentEnvironmentID: String?
    let onOpenThread: ((String) -> Void)?
    let resolveKeptOutput: (@Sendable (_ itemID: String, _ runID: String?) async -> String?)?

    @State private var resolvedTarget: ThreadFeedTurnThreadTarget?
    @State private var isResolving = false

    private var activeTarget: ThreadFeedTurnThreadTarget { resolvedTarget ?? target }

    private var titleText: String {
        activeTarget.title ?? "Another thread"
    }

    private var subtitleText: String {
        if isResolving { return "Finding where it runs…" }
        let actionText = activeTarget.via == .launch ? "Started in this turn" : "Messaged in this turn"
        let machine = activeTarget.machineName ?? activeTarget.machineNodeID
        if let machine, !machine.isEmpty {
            return "\(machine) · \(actionText)"
        }
        if let model = activeTarget.modelLabel, !model.isEmpty {
            return "\(model) · \(actionText)"
        }
        return actionText
    }

    private var destinationID: String {
        TurnThreadCardsProjector.destinationThreadID(
            for: activeTarget,
            currentThreadID: currentThreadID,
            currentEnvironmentID: currentEnvironmentID
        )
    }

    var body: some View {
        Group {
            if let onOpenThread {
                Button {
                    haptics?.selectionTick()
                    onOpenThread(destinationID)
                } label: {
                    cardContent(showsChevron: true)
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Open \(titleText)")
                .accessibilityHint(subtitleText)
            } else {
                cardContent(showsChevron: false)
                    .accessibilityElement(children: .combine)
                    .accessibilityLabel("\(titleText). \(subtitleText)")
            }
        }
        .task(id: target.pendingSourceItemID) {
            guard resolvedTarget == nil,
                  !target.placed,
                  let sourceItemID = target.pendingSourceItemID,
                  let resolveKeptOutput else {
                return
            }
            isResolving = true
            defer { isResolving = false }
            if let raw = await resolveKeptOutput(sourceItemID, target.pendingSourceRunID),
               let next = TurnThreadCardsProjector.resolvePendingTarget(target, fromRawJSON: raw) {
                resolvedTarget = next
            }
        }
    }

    private func cardContent(showsChevron: Bool) -> some View {
        HStack(spacing: 12) {
            RoundedRectangle(cornerRadius: 8, style: .continuous)
                .fill(palette.groupedCard.color)
                .frame(width: 32, height: 32)
                .overlay {
                    Image(systemName: activeTarget.via == .launch ? "arrow.up.right.circle" : "bubble.left")
                        .font(.system(size: 14, weight: .medium))
                        .foregroundStyle(palette.foregroundMuted.color)
                }
            VStack(alignment: .leading, spacing: 2) {
                Text(titleText)
                    .font(.subheadline.weight(.medium))
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
                    .truncationMode(.tail)
                Text(subtitleText)
                    .font(.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(1)
                    .truncationMode(.tail)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            if showsChevron {
                Image(systemName: "chevron.right")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(palette.foregroundMuted.color)
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
        .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
        .background(RoundedRectangle(cornerRadius: 12, style: .continuous).fill(palette.card.color))
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
        .contentShape(Rectangle())
    }
}

// MARK: - Build 19 Lazy Turn Item Detail Cache & Thumbnail View

/// Lazy fetch state for omitted `command_execution`, `dynamic_tool`, and `screen_cell` work-log rows.
public enum ThreadWorkItemDetailFetchState: Sendable, Equatable {
    case loading
    case loaded(ThreadWorkItemFetchedDetail)
    case empty(message: String)
    case failed(message: String)
}

/// Bounded in-memory LRU cache with in-flight deduplication for lazy `get_turn_item` fetches (Build 19 P0-A1/P1-A1).
@Observable
@MainActor
public final class ThreadWorkItemDetailCache {
    public static let shared = ThreadWorkItemDetailCache()
    public static let defaultMaxEntries = 128

    public private(set) var states: [String: ThreadWorkItemDetailFetchState] = [:]
    @ObservationIgnored private var order: [String] = []
    @ObservationIgnored private var inFlight: Set<String> = []
    private let maxEntries: Int

    public init(maxEntries: Int = defaultMaxEntries) {
        self.maxEntries = max(1, maxEntries)
    }

    public static func cacheKey(threadID: String?, itemID: String, runID: String?) -> String {
        "\(threadID ?? "")::\(itemID)::\(runID ?? "")"
    }

    public func state(forKey key: String) -> ThreadWorkItemDetailFetchState? {
        states[key]
    }

    public func clear() { states.removeAll(); order.removeAll(); inFlight.removeAll() }

    @discardableResult
    public func load(
        key: String, activity: ThreadFeedActivity, forceRetry: Bool = false,
        fetcher: @escaping @Sendable (_ itemID: String, _ runID: String?) async throws -> String
    ) async -> ThreadWorkItemDetailFetchState {
        if !forceRetry, let existing = states[key] {
            switch existing { case .loaded, .loading, .empty: return existing; case .failed: break }
        }
        guard !inFlight.contains(key) else { return states[key] ?? .loading }
        inFlight.insert(key); store(.loading, forKey: key)
        do {
            let raw = try await fetcher(activity.id, activity.runID)
            inFlight.remove(key)
            if Task.isCancelled {
                if case .loading = states[key] { states.removeValue(forKey: key) }
                return .empty(message: "Cancelled.")
            }
            let next: ThreadWorkItemDetailFetchState = ThreadWorkItemDetailParser.parse(rawJSON: raw, activity: activity)
                .map { .loaded($0) } ?? .empty(message: "Output is no longer available.")
            store(next, forKey: key); return next
        } catch {
            inFlight.remove(key)
            if Task.isCancelled || error is CancellationError || (error as? URLError)?.code == .cancelled {
                if case .loading = states[key] { states.removeValue(forKey: key) }
                return .empty(message: "Cancelled.")
            }
            let reason = error.localizedDescription.trimmingCharacters(in: .whitespacesAndNewlines)
            let failedState: ThreadWorkItemDetailFetchState = .failed(message: reason.isEmpty ? "Couldn't load output." : "Couldn't load output: \(reason)")
            store(failedState, forKey: key); return failedState
        }
    }

    private func store(_ state: ThreadWorkItemDetailFetchState, forKey key: String) {
        states[key] = state
        order.removeAll { $0 == key }
        order.append(key)
        while order.count > maxEntries {
            let evicted = order.removeFirst()
            if !inFlight.contains(evicted) { states.removeValue(forKey: evicted) }
        }
    }
}

struct WorkItemImageThumbnail: View {
    @Environment(\.goatPalette) private var palette
    let image: ThreadWorkItemOutputImage
    let loader: (any SentAttachmentLoading)?
    let threadRef: GoatThreadRef?
    let height: CGFloat
    @State private var model = SentAttachmentImageModel()

    var body: some View {
        Group {
            switch image {
            case .base64(_, _, let data):
                decodedImageView(data)
            case .attachment:
                switch model.state {
                case .loaded(let data): decodedImageView(data)
                case .failed: placeholder("Unavailable")
                case .idle, .loading: placeholder(nil)
                }
            }
        }
        .frame(height: height)
        .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 8, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
        .task(id: image.id) {
            guard case .attachment(let ref) = image, let loader, let threadRef else { return }
            let att = ThreadMessageAttachment(
                id: ref.attachmentID, kind: .image, name: "screen.png",
                mimeType: ref.mimeType, sizeBytes: ref.byteLen ?? 0
            )
            await model.load(loader: loader, thread: threadRef, attachment: att)
        }
    }

    @ViewBuilder
    private func decodedImageView(_ data: Data) -> some View {
        #if canImport(UIKit)
        if let uiImage = UIImage(data: data) {
            Image(uiImage: uiImage).resizable().scaledToFit()
        } else {
            placeholder("Unavailable")
        }
        #elseif canImport(AppKit)
        if let nsImage = NSImage(data: data) {
            Image(nsImage: nsImage).resizable().scaledToFit()
        } else {
            placeholder("Unavailable")
        }
        #else
        placeholder("Unavailable")
        #endif
    }

    private func placeholder(_ text: String?) -> some View {
        ZStack {
            palette.groupedCard.color
            if let text {
                Text(text).font(.caption2).foregroundStyle(palette.foregroundMuted.color)
            } else {
                ProgressView().controlSize(.mini)
            }
        }
        .frame(minWidth: height * 1.35)
    }
}

struct ThreadWorkSearchResultsView: View {
    @Environment(\.goatPalette) private var palette
    let kind: ThreadFeedItemKind
    let callText: String?
    let results: [ThreadFeedSearchResult]
    let fallbackDetail: String?
    let openFeedFile: (@MainActor @Sendable (String, Int?) -> Void)?
    let openURL: (URL) -> Void

    private var tertiaryInk: Color { ThreadRNFeedStyle.footerSecondaryInk(for: palette).color }

    var body: some View {
        ThreadFeedScrollBox(maxHeight: ThreadWorkLogMetrics.detailMaxHeight) {
            VStack(alignment: .leading, spacing: 8) {
                if let callText {
                    Text(callText)
                        .font(ThreadWorkLogMetrics.detailFont)
                        .foregroundStyle(palette.foreground.color)
                        .textSelection(.enabled)
                }
                if kind == .webSearch {
                    ForEach(Array(results.enumerated()), id: \.offset) { _, result in
                        if case .web(let title, let urlStr, let snippet) = result {
                            webRow(title: title, urlStr: urlStr, snippet: snippet)
                        }
                    }
                } else if let openFeedFile {
                    ForEach(Array(results.enumerated()), id: \.offset) { _, result in
                        if case .file(let fileName, let line, let col, let preview) = result {
                            fileRow(fileName: fileName, line: line, col: col, preview: preview, openFeedFile: openFeedFile)
                        }
                    }
                } else if let fallbackDetail {
                    Text(fallbackDetail)
                        .font(ThreadWorkLogMetrics.detailFont)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .textSelection(.enabled)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.trailing, 8)
        }
    }

    @ViewBuilder
    private func webRow(title: String?, urlStr: String?, snippet: String?) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            let heading = title ?? urlStr ?? ""
            if let urlStr, let url = URL(string: urlStr),
               let scheme = url.scheme?.lowercased(), scheme == "http" || scheme == "https" {
                Button { openURL(url) } label: {
                    Text(heading).font(.caption.weight(.medium)).foregroundStyle(palette.foreground.color)
                        .multilineTextAlignment(.leading)
                }.buttonStyle(.plain)
                if title != nil {
                    Text(urlStr).font(.caption2).foregroundStyle(tertiaryInk).lineLimit(1).truncationMode(.middle)
                }
            } else if !heading.isEmpty {
                Text(heading).font(.caption.weight(.medium)).foregroundStyle(palette.foreground.color)
            }
            if let snippet {
                Text(snippet).font(.caption).foregroundStyle(palette.foregroundMuted.color).textSelection(.enabled)
            }
        }
    }

    @ViewBuilder
    private func fileRow(fileName: String, line: Int?, col: Int?, preview: String?, openFeedFile: @escaping @MainActor @Sendable (String, Int?) -> Void) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Button { openFeedFile(fileName, line) } label: {
                Text(fileName).font(ThreadWorkLogMetrics.detailFont.weight(.medium)).foregroundStyle(palette.foreground.color)
                    .lineLimit(1).truncationMode(.middle)
            }.buttonStyle(.plain)
            if let line {
                let pos = col.map { "\(line):\($0)" } ?? "\(line)"
                let lineText = preview.map { "\(pos): \($0.trimmingCharacters(in: .newlines))" } ?? "\(pos):"
                Text(lineText).font(ThreadWorkLogMetrics.detailFont).foregroundStyle(palette.foregroundMuted.color).textSelection(.enabled)
            } else if let preview, !preview.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                Text(preview).font(ThreadWorkLogMetrics.detailFont).foregroundStyle(palette.foregroundMuted.color).textSelection(.enabled)
            }
        }
    }
}
