import Foundation
import SwiftUI

/// Result of fetching one page of child threads (launched children or local subagents) for a parent row.
public struct ThreadLaunchPageFetchResult: Sendable, Equatable {
    public let children: [ThreadSummary]
    public let nextTarget: ThreadLaunchPageTarget?

    public init(children: [ThreadSummary], nextTarget: ThreadLaunchPageTarget? = nil) {
        self.children = children
        self.nextTarget = nextTarget
    }
}

/// Optional host client seam for lazily fetching unloaded child threads (depth 1, 2, 3+ — local or remote peer)
/// when the user expands a launch group pill (`v N threads`) or taps `+N more`.
public protocol ThreadLaunchPageClient: Sendable {
    func fetchLaunchChildren(
        parentThreadID: String,
        machineID: String,
        cursor: String?
    ) async throws -> ThreadLaunchPageFetchResult
}

/// Resolves `ThreadLaunchPageClient` across forwarding wrappers (`CutoverGatedGoatCoreClient`,
/// `DeferredLiveGoatCoreClient`) without modifying `Sources/Core/**` or `Sources/App/**`.
public enum ThreadLaunchPageClientResolver {
    public static func resolve(_ client: any GoatCoreClientProtocol) async throws -> (any ThreadLaunchPageClient)? {
        var current: any GoatCoreClientProtocol = client
        var hops = 0
        while hops < 6 {
            if let direct = current as? any ThreadLaunchPageClient {
                return direct
            }
            guard let forwarding = current as? any GoatCoreClientForwarding else {
                return nil
            }
            let next = try await forwarding.forwardingTarget(operation: "loading nested threads")
            if ObjectIdentifier(type(of: next)) == ObjectIdentifier(type(of: current)) {
                return next as? any ThreadLaunchPageClient
            }
            current = next
            hops += 1
        }
        return current as? any ThreadLaunchPageClient
    }

    static func matchesParent(
        _ candidate: ThreadSummary,
        parentScopedID: String,
        parentRawID: String,
        parentMachineID: String
    ) -> Bool {
        guard !candidate.isArchived,
              candidate.sideChatOfThreadID == nil,
              candidate.id != parentScopedID else {
            return false
        }
        if candidate.isHiddenLineageChild && !ThreadListPartition.isActiveLocalSubagent(candidate) {
            return false
        }
        if candidate.isPinned || candidate.organizedParent == .detached {
            return false
        }
        if case .parent(let orgTarget) = candidate.organizedParent {
            return candidate.machineID == parentMachineID
                && HostScopedThreadID.rawThreadID(from: orgTarget) == parentRawID
        }
        if let origin = candidate.launchOrigin {
            let rawOrigin = HostScopedThreadID.rawThreadID(from: origin.threadID)
            if rawOrigin == parentRawID {
                let env = (origin.environmentID?.isEmpty == false ? origin.environmentID : nil)
                    ?? HostScopedThreadID.environmentID(from: origin.threadID)
                if env == nil || env == parentMachineID || candidate.machineID == parentMachineID {
                    return true
                }
            }
        }
        if let launchedBy = candidate.launchedBy, !launchedBy.isEmpty,
           let lineageParent = candidate.lineageParentThreadID, !lineageParent.isEmpty,
           HostScopedThreadID.rawThreadID(from: lineageParent) == parentRawID {
            let env = (candidate.launchedByEnvironmentID?.isEmpty == false ? candidate.launchedByEnvironmentID : nil)
                ?? HostScopedThreadID.environmentID(from: lineageParent)
            if env == nil || env == parentMachineID || candidate.machineID == parentMachineID {
                return true
            }
        }
        if let directParent = candidate.parentThreadID, !directParent.isEmpty,
           HostScopedThreadID.rawThreadID(from: directParent) == parentRawID {
            let env = HostScopedThreadID.environmentID(from: directParent)
            if env == nil || env == parentMachineID || candidate.machineID == parentMachineID {
                return true
            }
        }
        return false
    }
}

extension LiveGoatCoreClient: ThreadLaunchPageClient {
    public func fetchLaunchChildren(
        parentThreadID: String,
        machineID: String,
        cursor: String?
    ) async throws -> ThreadLaunchPageFetchResult {
        let rawParentID = HostScopedThreadID.rawThreadID(from: parentThreadID)
        let resolvedMachineID = machineID.isEmpty
            ? (HostScopedThreadID.environmentID(from: parentThreadID) ?? "")
            : machineID
        let parentScopedID = resolvedMachineID.isEmpty
            ? parentThreadID
            : HostScopedThreadID.format(environmentID: resolvedMachineID, threadID: rawParentID)

        // 1. Dispatch a one-shot `subscribe_cards` `projectPage: { kind: "children" }` on either the
        //    direct machine socket or the home hub socket (`includeRemote: true` + `nodeId`) so the
        //    host streams held-back launched children into `frames` (RN `ProjectCardPager.nextChildren`).
        let dispatchTarget: (socketID: String, includeRemote: Bool, remoteNodeID: String?)? = lock.withLock {
            if !resolvedMachineID.isEmpty, let directSocket = socketIDByEnv[resolvedMachineID], !directSocket.isEmpty {
                return (directSocket, false, nil)
            }
            let hubEnvID = activeMachineID ?? machineOrder.first
            if let hubEnvID, let hubSocket = socketIDByEnv[hubEnvID], !hubSocket.isEmpty {
                let remoteNode = (!resolvedMachineID.isEmpty && resolvedMachineID != hubEnvID) ? resolvedMachineID : nil
                return (hubSocket, remoteNode != nil, remoteNode)
            }
            return nil
        }

        let beforeCount = frames.liveThreads().filter {
            ThreadLaunchPageClientResolver.matchesParent(
                $0,
                parentScopedID: parentScopedID,
                parentRawID: rawParentID,
                parentMachineID: resolvedMachineID
            )
        }.count

        if let target = dispatchTarget {
            let subID = "launch-children-\(UUID().uuidString)"
            var projectPage: [String: Any] = [
                "kind": "children",
                "parentThreadId": rawParentID,
                "before": cursor ?? NSNull(),
            ]
            if let remoteNodeID = target.remoteNodeID {
                projectPage["nodeId"] = remoteNodeID
            }
            let frameJSON = LiveGoatCoreClientProjections.encodeJSON([
                "type": "subscribe_cards",
                "subId": subID,
                "includeRemote": target.includeRemote,
                "projectPage": projectPage,
            ])
            if (try? bridge.sendRawText(socketID: target.socketID, text: frameJSON)) != nil {
                defer {
                    let unsub = LiveGoatCoreClientProjections.encodeJSON([
                        "type": "unsubscribe",
                        "subId": subID,
                    ])
                    try? bridge.sendRawText(socketID: target.socketID, text: unsub)
                }
                await waitForLiveChildCardsUpdate(
                    parentScopedID: parentScopedID,
                    parentRawID: rawParentID,
                    parentMachineID: resolvedMachineID,
                    previousCount: beforeCount,
                    timeoutSeconds: 1.5
                )
            }
        }

        var matched = frames.liveThreads().filter {
            ThreadLaunchPageClientResolver.matchesParent(
                $0,
                parentScopedID: parentScopedID,
                parentRawID: rawParentID,
                parentMachineID: resolvedMachineID
            )
        }

        // 2. Fallback: query host `searchThreads(rootOnly: false)` scoped to `resolvedMachineID`
        //    when `frames` still lacks children (e.g. cold-start cache or non-paged peer cards).
        if matched.isEmpty && !resolvedMachineID.isEmpty {
            if let page = try? await searchThreads(
                query: ThreadSearchQuery(
                    query: "",
                    machineID: resolvedMachineID,
                    includeArchived: false,
                    limit: 200,
                    rootOnly: false
                )
            ) {
                matched = page.items.filter {
                    ThreadLaunchPageClientResolver.matchesParent(
                        $0,
                        parentScopedID: parentScopedID,
                        parentRawID: rawParentID,
                        parentMachineID: resolvedMachineID
                    )
                }
            }
        }

        let nextTarget = ThreadLaunchPageTarget(
            parentID: parentScopedID,
            machineID: resolvedMachineID.isEmpty ? nil : resolvedMachineID,
            beforeCursor: nil,
            unsent: 0,
            hostTotal: nil,
            crossMachineLaunchChildren: false,
            loading: false,
            failed: false
        )
        return ThreadLaunchPageFetchResult(children: matched, nextTarget: nextTarget)
    }

    private func waitForLiveChildCardsUpdate(
        parentScopedID: String,
        parentRawID: String,
        parentMachineID: String,
        previousCount: Int,
        timeoutSeconds: Double
    ) async {
        let deadline = Date().addingTimeInterval(timeoutSeconds)
        while Date() < deadline && !Task.isCancelled {
            let currentCount = frames.liveThreads().filter {
                ThreadLaunchPageClientResolver.matchesParent(
                    $0,
                    parentScopedID: parentScopedID,
                    parentRawID: parentRawID,
                    parentMachineID: parentMachineID
                )
            }.count
            if currentCount > previousCount {
                return
            }
            try? await Task.sleep(nanoseconds: 75_000_000)
        }
    }
}

// MARK: - ThreadsViewModel Lazy Launch-Page Fetch Orchestration

extension ThreadsViewModel {
    /// Toggles a launch group AND triggers a lazy host/peer child fetch when expanding a group
    /// that still has unloaded children (`loadedCount == 0 && summaryCount > 0`, or host `unsent > 0`).
    public func toggleLaunchGroup(
        parentID: String,
        machineID: String,
        isExpanded: Bool,
        onRoute: Bool,
        selectedThreadID: String? = nil,
        loadedCount: Int,
        summaryCount: Int,
        client: any GoatCoreClientProtocol
    ) {
        let willExpand = !isExpanded
        toggleLaunchGroup(
            parentID: parentID,
            isExpanded: isExpanded,
            onRoute: onRoute,
            selectedThreadID: selectedThreadID
        )
        if !willExpand {
            cancelLaunchPageFetch(parentID: parentID)
            return
        }
        loadLaunchPageIfNeeded(
            parentID: parentID,
            machineID: machineID,
            loadedCount: loadedCount,
            summaryCount: summaryCount,
            client: client
        )
    }

    /// Grows the visible launch-group page window by 25 AND fetches the next host page if unloaded
    /// children remain (`unsent > 0` or `loadedCount < newLimit`).
    public func showMoreLaunchChildren(
        parentID: String,
        machineID: String,
        loadedCount: Int,
        client: any GoatCoreClientProtocol
    ) {
        showMoreLaunchChildren(parentID: parentID)
        let newLimit = launchGroupLimits[parentID] ?? LaunchFoldConstants.page
        let target = launchPages[parentID]
        let hasUnsent = (target?.unsent ?? 0) > 0
        if hasUnsent || loadedCount < newLimit {
            loadLaunchPage(parentID: parentID, machineID: machineID, client: client)
        }
    }

    /// Starts a lazy fetch for `parentID` when expanding reveals fewer than one page locally and
    /// either the host reported `unsent > 0` or `loadedCount == 0 && summaryCount > 0`.
    public func loadLaunchPageIfNeeded(
        parentID: String,
        machineID: String,
        loadedCount: Int,
        summaryCount: Int,
        client: any GoatCoreClientProtocol
    ) {
        guard !loadingLaunchGroupParentIDs.contains(parentID) else { return }
        let target = launchPages[parentID]
        let sqliteTotal = effectiveLauncherRollups[parentID]?.totalCards
        let needsHostPage = target != nil
            && (target?.unsent ?? 0) > 0
            && ThreadLaunchPageResolver.opensWithLaunchRead(loaded: loadedCount, sqliteTotal: sqliteTotal)
        let needsEmptyHydration = loadedCount == 0 && summaryCount > 0
        guard needsHostPage || needsEmptyHydration else { return }
        loadLaunchPage(parentID: parentID, machineID: machineID, client: client)
    }

    /// Fetches children for `parentID` (at any depth: 0, 1, 2, 3+) and stores them in
    /// `fetchedLaunchChildrenByParentID` + updates `launchPages[parentID]` so `childrenByParentID` populates.
    public func loadLaunchPage(
        parentID: String,
        machineID: String,
        client: any GoatCoreClientProtocol
    ) {
        let resolvedMachine = machineID.isEmpty
            ? (launchPages[parentID]?.machineID ?? HostScopedThreadID.environmentID(from: parentID) ?? "")
            : machineID
        let cursor = launchPages[parentID]?.beforeCursor
        let generation = (launchPageFetchGenerationByParentID[parentID] ?? 0) &+ 1
        launchPageFetchGenerationByParentID[parentID] = generation
        launchPageFetchTasks[parentID]?.cancel()
        failedLaunchGroupParentIDs.remove(parentID)
        loadingLaunchGroupParentIDs.insert(parentID)
        if let existingTarget = launchPages[parentID] {
            launchPages[parentID] = existingTarget.withStatus(loading: true, failed: false)
        }

        launchPageFetchTasks[parentID] = Task { @MainActor [weak self] in
            guard let self else { return }
            do {
                let result: ThreadLaunchPageFetchResult
                if let pageClient = try await ThreadLaunchPageClientResolver.resolve(client) {
                    result = try await pageClient.fetchLaunchChildren(
                        parentThreadID: parentID,
                        machineID: resolvedMachine,
                        cursor: cursor
                    )
                } else {
                    let rawParentID = HostScopedThreadID.rawThreadID(from: parentID)
                    let page = try await client.searchThreads(
                        query: ThreadSearchQuery(
                            query: "",
                            machineID: resolvedMachine.isEmpty ? nil : resolvedMachine,
                            includeArchived: false,
                            limit: 200,
                            rootOnly: false
                        )
                    )
                    let matched = page.items.filter {
                        ThreadLaunchPageClientResolver.matchesParent(
                            $0,
                            parentScopedID: parentID,
                            parentRawID: rawParentID,
                            parentMachineID: resolvedMachine
                        )
                    }
                    result = ThreadLaunchPageFetchResult(children: matched, nextTarget: nil)
                }
                guard !Task.isCancelled, self.launchPageFetchGenerationByParentID[parentID] == generation else { return }
                self.launchPageFetchTasks.removeValue(forKey: parentID)
                self.loadingLaunchGroupParentIDs.remove(parentID)
                self.failedLaunchGroupParentIDs.remove(parentID)
                self.mergeFetchedLaunchChildren(result.children, forParentID: parentID)
                if let nextTarget = result.nextTarget {
                    self.launchPages[parentID] = nextTarget
                } else if let existing = self.launchPages[parentID] {
                    let remaining = max(0, existing.unsent - result.children.count)
                    self.launchPages[parentID] = ThreadLaunchPageTarget(
                        pagerGeneration: existing.pagerGeneration,
                        parentID: existing.parentID,
                        machineID: existing.machineID,
                        beforeCursor: existing.beforeCursor,
                        unsent: remaining,
                        hostTotal: existing.hostTotal,
                        crossMachineLaunchChildren: existing.crossMachineLaunchChildren,
                        loading: false,
                        failed: false
                    )
                }
            } catch {
                guard !Task.isCancelled, self.launchPageFetchGenerationByParentID[parentID] == generation else { return }
                self.launchPageFetchTasks.removeValue(forKey: parentID)
                self.loadingLaunchGroupParentIDs.remove(parentID)
                self.failedLaunchGroupParentIDs.insert(parentID)
                if let existing = self.launchPages[parentID] {
                    self.launchPages[parentID] = existing.withStatus(loading: false, failed: true)
                }
            }
        }
    }

    public func cancelLaunchPageFetch(parentID: String) {
        launchPageFetchGenerationByParentID[parentID] = (launchPageFetchGenerationByParentID[parentID] ?? 0) &+ 1
        launchPageFetchTasks.removeValue(forKey: parentID)?.cancel()
        loadingLaunchGroupParentIDs.remove(parentID)
        failedLaunchGroupParentIDs.remove(parentID)
    }

    /// Awaits an in-flight launch-page fetch for `parentID` (deterministic test hook).
    func waitForLaunchPageFetch(parentID: String) async {
        if let task = launchPageFetchTasks[parentID] {
            await task.value
        }
    }

    func mergeFetchedLaunchChildren(_ incoming: [ThreadSummary], forParentID parentID: String) {
        guard !incoming.isEmpty else { return }
        var merged = fetchedLaunchChildrenByParentID[parentID] ?? []
        var indexByID: [String: Int] = [:]
        indexByID.reserveCapacity(merged.count)
        for (idx, row) in merged.enumerated() {
            indexByID[row.id] = idx
        }
        var changed = false
        for child in incoming {
            if let idx = indexByID[child.id] {
                if merged[idx] != child {
                    merged[idx] = child
                    changed = true
                }
            } else {
                indexByID[child.id] = merged.count
                merged.append(child)
                changed = true
            }
        }
        if changed {
            fetchedLaunchChildrenByParentID[parentID] = merged
            fetchedLaunchChildrenRevision &+= 1
        }
    }

    /// Dispatches single-shot initial reads for visible saved/route-expanded launch groups that still
    /// hold zero loaded rows (`unsent > 0` or host `summary.count > 0`).
    func triggerPendingLaunchGroupInitialReads(
        visible: Bool,
        layout: ThreadListLayout,
        client: any GoatCoreClientProtocol
    ) {
        guard visible else { return }
        let targets = nextLaunchGroupInitialReads(visible: true, layout: layout)
        var dispatched = Set<String>()
        for target in targets {
            let machine = target.machineID ?? HostScopedThreadID.environmentID(from: target.parentID) ?? ""
            dispatched.insert(target.parentID)
            loadLaunchPage(parentID: target.parentID, machineID: machine, client: client)
        }
        for item in layout.items {
            guard case .launchGroup(let group) = item,
                  group.expanded,
                  group.loadedCount == 0,
                  group.summary.count > 0,
                  !group.isLoading,
                  !group.isFailed,
                  !dispatched.contains(group.parentID),
                  launchPageFetchGenerationByParentID[group.parentID] == nil else {
                continue
            }
            loadLaunchPage(parentID: group.parentID, machineID: group.machineID, client: client)
        }
    }

    /// Key summarizing visible expanded launch groups that still hold zero loaded rows, so
    /// `ThreadsLiveObservers` triggers single-shot initial reads after cold-start or hydration.
    func launchGroupInitialReadKey(active: Bool, layout: ThreadListLayout) -> String {
        guard active else { return "inactive" }
        var parts: [String] = []
        for item in layout.items {
            guard case .launchGroup(let group) = item,
                  group.expanded,
                  group.loadedCount == 0,
                  (group.unsentCount > 0 || group.summary.count > 0),
                  !group.isLoading,
                  !group.isFailed else {
                continue
            }
            let gen = launchPages[group.parentID]?.pagerGeneration ?? 0
            parts.append("\(group.parentID):\(group.unsentCount):\(group.summary.count):\(gen)")
        }
        return parts.joined(separator: "|")
    }

    nonisolated static func flattenFetchedLaunchChildren(
        _ map: [String: [ThreadSummary]]
    ) -> [ThreadSummary] {
        guard !map.isEmpty else { return [] }
        var out: [ThreadSummary] = []
        for key in map.keys.sorted() {
            if let list = map[key] {
                out.append(contentsOf: list)
            }
        }
        return out
    }
}

// MARK: - Subtle Indented Loading / Syncing / Retry Row Under Expanded Launch Groups

/// Recessed-precision indented status row shown beneath an expanded `v N threads` pill while
/// nested child threads are fetching/syncing or when a retry is available (never an empty void).
struct ThreadLaunchGroupStatusRowView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let depth: Int
    let state: ThreadListLaunchStatusState
    let onRetry: () -> Void

    private var clampedDepth: Int {
        min(max(depth, 0), LaunchFoldConstants.maxIndent)
    }

    var body: some View {
        let isKo = GoatL10n.isKoreanLocale(GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
        Group {
            switch state {
            case .loading, .syncing:
                HStack(spacing: 0) {
                    LaunchIndentGuideView(depth: clampedDepth + 1)
                    HStack(spacing: 6) {
                        ProgressView()
                            .controlSize(.mini)
                            .tint(palette.foregroundMuted.color)
                        Text(state == .loading
                             ? (isKo ? "스레드 불러오는 중…" : "Loading threads…")
                             : (isKo ? "스레드 동기화 중…" : "Syncing threads…"))
                            .font(.caption.weight(.medium))
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(1)
                    }
                    .padding(.leading, 4)
                    Spacer(minLength: 0)
                }
                .padding(.horizontal, 20)
                .frame(maxWidth: .infinity, minHeight: 36, alignment: .leading)
            case .failed:
                Button(action: onRetry) {
                    HStack(spacing: 0) {
                        LaunchIndentGuideView(depth: clampedDepth + 1)
                        HStack(spacing: 6) {
                            Image(systemName: "arrow.clockwise")
                                .font(.caption2.weight(.semibold))
                            Text(isKo ? "스레드를 불러오지 못했습니다 · 다시 시도" : "Couldn't load threads · Retry")
                                .font(.caption.weight(.medium))
                                .lineLimit(1)
                        }
                        .foregroundStyle(palette.foregroundMuted.color)
                        .padding(.leading, 4)
                        Spacer(minLength: 0)
                    }
                    .padding(.horizontal, 20)
                    .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
            }
        }
    }
}
