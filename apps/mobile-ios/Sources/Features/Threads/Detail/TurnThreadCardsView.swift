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
    /// What the turn sent there, and the bot it reached.
    public let sent: CrossThreadSend?

    public var id: String {
        "\(machineNodeID ?? machineName ?? ""):\(threadID)"
    }

    public init(
        threadID: String, title: String? = nil, via: Via = .launch, machineNodeID: String? = nil,
        machineName: String? = nil, modelLabel: String? = nil, placed: Bool = false,
        pendingSourceItemID: String? = nil, sent: CrossThreadSend? = nil
    ) {
        self.threadID = threadID; self.title = title; self.via = via
        self.machineNodeID = machineNodeID; self.machineName = machineName
        self.modelLabel = modelLabel; self.placed = placed
        self.pendingSourceItemID = pendingSourceItemID; self.sent = sent
    }

    init(_ card: ThreadFeedTurnThreadCard) {
        self.init(
            threadID: card.threadID, title: card.title, via: card.via == .send ? .send : .launch, machineNodeID: card.nodeID,
            machineName: card.hostLabel, modelLabel: card.modelLabel, placed: card.placed,
            pendingSourceItemID: card.pendingSourceItemID, sent: card.sent
        )
    }
}

/// Pure RN-parity projector for `TurnThreadCards` (`packages/shared/src/turnThreadTargets.ts` &
/// `apps/mobile/src/features/threads/turnThreadCards.logic.ts`).
public enum TurnThreadCardsProjector {
    /// Collects and deduplicates all child thread targets for `runID` across all entries in the feed
    /// (including folded work), matching RN `collectTurnThreadTargets` (`turnThreadTargets.ts:138-183`).
    public static func targets(
        in entries: [ThreadFeedSourceEntry],
        forRunID runID: String
    ) -> [ThreadFeedTurnThreadTarget] {
        guard !runID.isEmpty else { return [] }
        let cards = entries.flatMap { entry -> [ThreadFeedTurnThreadCard] in
            guard case .activity(let activity) = entry, activity.runID == runID else { return [] }
            if activity.turnThreadCards.isEmpty, activity.kind == .threadCreated, let id = nonEmptyString(activity.notifiedChildThreadID) {
                return [ThreadFeedTurnThreadCard(
                    threadID: id, title: nonEmptyString(activity.label), childKind: .subthread,
                    hostLabel: nonEmptyString(activity.targetMachineName), nodeID: nonEmptyString(activity.targetMachineNodeID),
                    modelLabel: nonEmptyString(activity.detail),
                    placed: activity.targetMachineNodeID != nil || activity.targetMachineName != nil
                )]
            }
            return activity.turnThreadCards
        }
        return TurnThreadCardsExtractor.deduplicateAndMerge(cards).map(ThreadFeedTurnThreadTarget.init)
    }

    /// Computes the thread identifier passed to `onOpenThread` so child threads launched on another machine
    /// route directly to their target machine (and inherit context peer when launched from inside a relayed thread).
    public static func destinationThreadID(
        for target: ThreadFeedTurnThreadTarget,
        currentThreadID: String?,
        currentEnvironmentID: String?,
        currentMachineNodeID: String? = nil,
        currentMachineName: String? = nil
    ) -> String {
        openThreadIdentifier(
            threadID: target.threadID,
            targetMachineNodeID: target.machineNodeID,
            targetMachineName: target.machineName,
            currentThreadID: currentThreadID,
            currentEnvironmentID: currentEnvironmentID,
            currentMachineNodeID: currentMachineNodeID,
            currentMachineName: currentMachineName
        )
    }

    public static func openThreadIdentifier(
        threadID: String,
        targetMachineNodeID: String?,
        targetMachineName: String? = nil,
        currentThreadID: String? = nil,
        currentEnvironmentID: String? = nil,
        currentMachineNodeID: String? = nil,
        currentMachineName: String? = nil
    ) -> String {
        let trimmedThread = threadID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedThread.isEmpty else { return threadID }
        if trimmedThread.hasPrefix("goat2-remote:") || HostScopedThreadID.parse(trimmedThread) != nil {
            return trimmedThread
        }
        let curEnv = nonEmptyString(currentEnvironmentID)
        let curNode = nonEmptyString(currentMachineNodeID)
        let curName = nonEmptyString(currentMachineName)
        let explicitNode = nonEmptyString(targetMachineNodeID)
        let explicitHost = nonEmptyString(targetMachineName)

        func isLocal(node: String?, host: String?) -> Bool {
            if let node {
                if node == curEnv || node == curNode { return true }
                if curNode == nil, let host, let curName, host.caseInsensitiveCompare(curName) == .orderedSame { return true }
                return false
            }
            if let host {
                if host == curEnv || host == curNode { return true }
                if let curName, host.caseInsensitiveCompare(curName) == .orderedSame { return true }
            }
            return false
        }

        if let explicitNode {
            if isLocal(node: explicitNode, host: explicitHost) { return trimmedThread }
            return "goat2-remote:\(explicitNode.replacingOccurrences(of: ":", with: "%3A")):\(trimmedThread)"
        }
        if let explicitHost {
            if isLocal(node: nil, host: explicitHost) { return trimmedThread }
            return HostScopedThreadID.format(environmentID: explicitHost, threadID: trimmedThread)
        }
        if let contextNode = currentThreadID.flatMap(remoteContextNodeID(from:)), !isLocal(node: contextNode, host: nil) {
            return "goat2-remote:\(contextNode.replacingOccurrences(of: ":", with: "%3A")):\(trimmedThread)"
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

    private static func nonEmptyString(_ raw: Any?) -> String? {
        guard let str = raw as? String else { return nil }
        let trimmed = str.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }
}

// MARK: - What TurnThreadCardsStackView needs from the projector

/// The thread whose reply shows the cards. A card that names no machine runs on this thread's machine, which is another one when
/// the thread is relayed (RN `contextNodeId`, `turnThreadCards.logic.ts`).
public struct TurnThreadCardsContext: Sendable, Equatable {
    public var threadID: String?
    public var environmentID: String?
    public var machineNodeID: String?
    public var machineName: String?

    public init(threadID: String? = nil, environmentID: String? = nil, machineNodeID: String? = nil, machineName: String? = nil) {
        self.threadID = threadID
        self.environmentID = environmentID
        self.machineNodeID = machineNodeID
        self.machineName = machineName
    }
}

extension ThreadFeedTurnThreadCard {
    func titled(_ title: String?) -> ThreadFeedTurnThreadCard {
        ThreadFeedTurnThreadCard(
            threadID: threadID, title: title, childKind: childKind, via: via, hostLabel: hostLabel, nodeID: nodeID,
            modelLabel: modelLabel, status: status, excerpt: excerpt, placed: placed,
            pendingSourceItemID: pendingSourceItemID, resolvedScopedThreadID: resolvedScopedThreadID, sent: sent
        )
    }

    /// How the card names its thread's machine, best first. One nil means the machine of the thread around it.
    func machineHints(in context: TurnThreadCardsContext) -> [String?] {
        guard case .other(let node, let name) = machine(in: context) else { return [nil] }
        return [node, name].compactMap { $0 }
    }

    enum Machine: Equatable {
        case here
        case other(node: String?, name: String?)

        /// Two computers can have one name, so ids decide whenever both are known.
        func isSame(as machine: Machine) -> Bool {
            guard case .other(let node, let name) = self, case .other(let otherNode, let otherName) = machine else { return self == machine }
            if let node, let otherNode { return node == otherNode }
            return !Set([node, name].compactMap { $0?.lowercased() }).isDisjoint(with: [otherNode, otherName].compactMap { $0?.lowercased() })
        }
    }

    /// The same rule as `openThreadIdentifier`: a name says "here" only when no known id says otherwise.
    func machine(in context: TurnThreadCardsContext) -> Machine {
        let node = CrossThreadText.trimmed(nodeID), name = CrossThreadText.trimmed(hostLabel)
        guard let label = node ?? name else { return .here }
        let ids = [context.machineNodeID, context.environmentID].compactMap(CrossThreadText.trimmed)
        let sharesName = name != nil && name?.lowercased() == CrossThreadText.trimmed(context.machineName)?.lowercased()
        if ids.contains(label) || sharesName && (node == nil || CrossThreadText.trimmed(context.machineNodeID) == nil) { return .here }
        return .other(node: node, name: name)
    }

    /// The thread a tap opens: the listed one, else where the card's machine and the thread around it place it.
    func openThreadID(in context: TurnThreadCardsContext?) -> String {
        guard let context, resolvedScopedThreadID?.isEmpty != false else { return resolvedOpenThreadID }
        return TurnThreadCardsProjector.openThreadIdentifier(
            threadID: threadID, targetMachineNodeID: nodeID, targetMachineName: hostLabel,
            currentThreadID: context.threadID, currentEnvironmentID: context.environmentID,
            currentMachineNodeID: context.machineNodeID, currentMachineName: context.machineName
        )
    }
}

extension TurnThreadCardsExtractor {
    /// The tool output inside a `get_turn_item` answer, as text `keptResultPlace` reads. Nil when the host kept none.
    static func keptOutput(ofTurnItem rawJSON: String) -> String? {
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(rawJSON) else { return nil }
        let answer = (root["value"] as? [String: Any]) ?? root
        let item = (answer["turnItem"] as? [String: Any]) ?? (answer["item"] as? [String: Any]) ?? answer
        let body = item["body"] as? [String: Any] ?? item
        if (body["outputOmitted"] ?? body["output_omitted"]) as? Bool == true { return nil }
        let output = body["output"] ?? item["output"]
        if let text = output as? String { return text }
        return (output as? [String: Any]).map(LiveGoatCoreClientProjections.encodeJSON)
    }

    /// One card per thread for a reply: the message's own cards, then threads only the projector recognized in the turn's work.
    static func cards(
        _ cards: [ThreadFeedTurnThreadCard], covering targets: [ThreadFeedTurnThreadTarget]
    ) -> [ThreadFeedTurnThreadCard] {
        var known = Set(cards.map(\.threadID))
        return cards + targets.filter { known.insert($0.threadID).inserted }.map { target in
            ThreadFeedTurnThreadCard(
                threadID: target.threadID, title: target.title, childKind: .subthread,
                via: target.via == .send ? .send : .launch, hostLabel: target.machineName, nodeID: target.machineNodeID,
                modelLabel: target.modelLabel, placed: target.placed, pendingSourceItemID: target.pendingSourceItemID, sent: target.sent
            )
        }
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

/// Bounded non-observable LRU cache with in-flight dedup & memory-warning eviction (Build 19 P0-A1/P1-A1).
/// Intentionally non-`@Observable` so loading one row never invalidates unrelated rows in the thread feed.
@MainActor
public final class ThreadWorkItemDetailCache {
    public static let shared = ThreadWorkItemDetailCache()
    public static let defaultMaxEntries = 128

    /// Returns `.shared` in app runtime and `nil` under XCTest so unit tests stay isolated unless injecting a cache.
    public static var defaultForCurrentProcess: ThreadWorkItemDetailCache? {
        NSClassFromString("XCTestCase") != nil ? nil : .shared
    }

    private var states: [String: ThreadWorkItemDetailFetchState] = [:]
    private var order: [String] = []
    private var inFlight: Set<String> = []
    private var resolvedTargets: [String: ThreadFeedTurnThreadTarget] = [:]
    private var toolImagesByKey: [String: [ThreadToolImage]] = [:]
    private let maxEntries: Int
    #if canImport(UIKit) && !os(macOS)
    nonisolated(unsafe) private var memoryObserver: (any NSObjectProtocol)?
    #endif

    public init(maxEntries: Int = defaultMaxEntries) {
        self.maxEntries = max(1, maxEntries)
        #if canImport(UIKit) && !os(macOS)
        self.memoryObserver = NotificationCenter.default.addObserver(
            forName: UIApplication.didReceiveMemoryWarningNotification, object: nil, queue: .main
        ) { [weak self] _ in
            Task { @MainActor in self?.clear() }
        }
        #endif
    }

    deinit {
        #if canImport(UIKit) && !os(macOS)
        if let memoryObserver { NotificationCenter.default.removeObserver(memoryObserver) }
        #endif
    }

    public static func cacheKey(
        threadID: String?, itemID: String, runID: String?, lifecycle: ThreadFeedLifecycle = .completed
    ) -> String {
        let rev = lifecycle == .inProgress ? "live" : lifecycle.rawValue
        return "\(threadID ?? "")::\(itemID)::\(runID ?? "")::\(rev)"
    }

    public func state(forKey key: String) -> ThreadWorkItemDetailFetchState? { states[key] }
    /// Images of a loaded output, with the viewed files `ThreadWorkItemFetchedDetail` cannot carry.
    func toolImages(forKey key: String) -> [ThreadToolImage] { toolImagesByKey[key] ?? [] }
    public func resolvedTurnThreadTarget(forKey key: String) -> ThreadFeedTurnThreadTarget? { resolvedTargets[key] }
    public func storeResolvedTurnThreadTarget(_ target: ThreadFeedTurnThreadTarget, forKey key: String) {
        if resolvedTargets.count >= maxEntries { resolvedTargets.removeAll() }
        resolvedTargets[key] = target
    }
    public func clear() { states.removeAll(); order.removeAll(); inFlight.removeAll(); resolvedTargets.removeAll(); toolImagesByKey.removeAll() }

    @discardableResult
    public func load(
        key: String, activity: ThreadFeedActivity, forceRetry: Bool = false,
        fetcher: @escaping @Sendable (_ itemID: String, _ runID: String?) async throws -> String
    ) async -> ThreadWorkItemDetailFetchState {
        if !forceRetry, let existing = states[key] {
            switch existing {
            case .loaded, .empty:
                promote(key); return existing
            case .loading:
                return existing
            case .failed:
                break
            }
        }
        guard !inFlight.contains(key) else { return states[key] ?? .loading }
        inFlight.insert(key); store(.loading, forKey: key)
        do {
            let raw = try await fetcher(activity.id, activity.runID)
            inFlight.remove(key)
            if Task.isCancelled { removeIfLoading(key); return .empty(message: GoatL10n.sourceText("Cancelled.")) }
            let parsed = ThreadToolImageParser.fetchedDetail(rawJSON: raw, activity: activity)
            let next: ThreadWorkItemDetailFetchState = parsed.detail
                .map { .loaded($0) } ?? .empty(message: GoatL10n.sourceText("Output is no longer available."))
            toolImagesByKey[key] = parsed.images
            store(next, forKey: key); return next
        } catch {
            inFlight.remove(key)
            if Task.isCancelled || error is CancellationError || (error as? URLError)?.code == .cancelled {
                removeIfLoading(key); return .empty(message: GoatL10n.sourceText("Cancelled."))
            }
            let reason = error.localizedDescription.trimmingCharacters(in: .whitespacesAndNewlines)
            let failedState: ThreadWorkItemDetailFetchState = .failed(
                message: reason.isEmpty
                    ? GoatL10n.sourceText("Couldn't load output.") : GoatL10n.sourceText("Couldn't load output: \(reason)")
            )
            store(failedState, forKey: key); return failedState
        }
    }

    private func promote(_ key: String) {
        if let idx = order.firstIndex(of: key) { order.remove(at: idx); order.append(key) }
    }

    private func removeIfLoading(_ key: String) {
        if case .loading = states[key] { states.removeValue(forKey: key); order.removeAll { $0 == key } }
    }

    private func store(_ state: ThreadWorkItemDetailFetchState, forKey key: String) {
        states[key] = state
        order.removeAll { $0 == key }
        order.append(key)
        while order.count > maxEntries {
            guard let evictIdx = order.firstIndex(where: { !inFlight.contains($0) }) else { break }
            let evicted = order.remove(at: evictIdx)
            states.removeValue(forKey: evicted)
            toolImagesByKey.removeValue(forKey: evicted)
        }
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

    private struct FileGroup: Identifiable {
        let fileName: String
        let matches: [(line: Int?, col: Int?, preview: String?)]
        var id: String { fileName }
    }

    private var groupedFiles: [FileGroup] {
        var order: [String] = []
        var map: [String: [(line: Int?, col: Int?, preview: String?)]] = [:]
        for result in results {
            guard case .file(let fileName, let line, let col, let preview) = result else { continue }
            if map[fileName] == nil { order.append(fileName) }
            map[fileName, default: []].append((line, col, preview))
        }
        return order.map { FileGroup(fileName: $0, matches: map[$0] ?? []) }
    }

    var body: some View {
        ThreadFeedScrollBox(maxHeight: ThreadWorkLogMetrics.detailMaxHeight) {
            VStack(alignment: .leading, spacing: 8) {
                if let callText {
                    Text(callText).font(ThreadWorkLogMetrics.detailFont).foregroundStyle(palette.foreground.color).textSelection(.enabled)
                }
                if kind == .webSearch {
                    ForEach(Array(results.enumerated()), id: \.offset) { _, result in
                        if case .web(let title, let urlStr, let snippet) = result { webRow(title: title, urlStr: urlStr, snippet: snippet) }
                    }
                } else if let openFeedFile {
                    ForEach(groupedFiles) { group in fileGroupRow(group, openFeedFile: openFeedFile) }
                } else if let fallbackDetail {
                    Text(fallbackDetail).font(ThreadWorkLogMetrics.detailFont).foregroundStyle(palette.foregroundMuted.color).textSelection(.enabled)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading).padding(.trailing, 8)
        }
    }

    @ViewBuilder
    private func webRow(title: String?, urlStr: String?, snippet: String?) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            let heading = title ?? urlStr ?? ""
            if let urlStr, let url = URL(string: urlStr),
               let scheme = url.scheme?.lowercased(), scheme == "http" || scheme == "https" {
                Button { openURL(url) } label: {
                    Text(heading).font(.caption.weight(.medium)).foregroundStyle(palette.foreground.color).multilineTextAlignment(.leading)
                }.buttonStyle(.plain)
                if title != nil { Text(urlStr).font(.caption2).foregroundStyle(tertiaryInk).lineLimit(1).truncationMode(.middle) }
            } else if !heading.isEmpty {
                Text(heading).font(.caption.weight(.medium)).foregroundStyle(palette.foreground.color)
            }
            if let snippet { Text(snippet).font(.caption).foregroundStyle(palette.foregroundMuted.color).textSelection(.enabled) }
        }
    }

    @ViewBuilder
    private func fileGroupRow(_ group: FileGroup, openFeedFile: @escaping @MainActor @Sendable (String, Int?) -> Void) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            let firstLine = group.matches.compactMap(\.line).first
            Button { openFeedFile(group.fileName, firstLine) } label: {
                Text(group.fileName).font(ThreadWorkLogMetrics.detailFont.weight(.medium))
                    .foregroundStyle(palette.foreground.color).lineLimit(1).truncationMode(.middle)
            }.buttonStyle(.plain)
            ForEach(Array(group.matches.enumerated()), id: \.offset) { _, m in
                if let line = m.line {
                    let pos = m.col.map { "\(line):\($0)" } ?? "\(line)"
                    let text = m.preview.map { "\(pos): \($0.trimmingCharacters(in: .newlines))" } ?? "\(pos):"
                    Text(text).font(ThreadWorkLogMetrics.detailFont).foregroundStyle(palette.foregroundMuted.color).textSelection(.enabled)
                } else if let preview = m.preview, !preview.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                    Text(preview).font(ThreadWorkLogMetrics.detailFont).foregroundStyle(palette.foregroundMuted.color).textSelection(.enabled)
                }
            }
        }
    }
}
