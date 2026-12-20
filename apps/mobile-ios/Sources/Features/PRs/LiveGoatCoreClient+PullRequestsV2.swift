import Foundation

/// Live Pull Requests V2 RPC bindings (all 33 methods in `GoatCoreClientProtocol+PullRequestsV2.swift`,
/// `PullRequestRoutingVerifying`, and `PullRequestCheckLogLoading`) on `LiveGoatCoreClient`, aligned with
/// `crates/goat2-contracts` closed `ClientFrame` schemas (`pull_request_*`, `thread_pull_request`, `forge_providers`).
extension LiveGoatCoreClient {
    // MARK: - Transport, Remote Machine & Workspace Helpers

    struct PanelTransportContext: Sendable {
        let transportEnvironmentID: String
        let logicalEnvironmentID: String
        let remoteMachine: RemoteMachineWireTarget?
    }

    /// Resolves a paired hub or fleet peer target to its active WebSocket transport and optional
    /// `MachineRef` wire payload (`crates/goat2-host-peer/src/remote_panel.rs:209-269`).
    func resolvePanelTransport(for environmentID: String?) throws -> PanelTransportContext {
        let trimmed = environmentID?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        if !trimmed.isEmpty {
            let (isPaired, connected) = lock.withLock {
                (pairedMachines[trimmed] != nil, Set(socketIDByEnv.keys))
            }
            if isPaired {
                return PanelTransportContext(
                    transportEnvironmentID: trimmed,
                    logicalEnvironmentID: trimmed,
                    remoteMachine: nil
                )
            }
            if let peer = frames.catalog.fleetPeer(nodeID: trimmed, connectedTransports: connected) {
                return PanelTransportContext(
                    transportEnvironmentID: peer.transportEnvironmentID,
                    logicalEnvironmentID: peer.nodeID,
                    remoteMachine: RemoteMachineWireTarget(nodeID: peer.nodeID, name: peer.label)
                )
            }
            let resolved = try resolveEnvironmentID(explicit: trimmed)
            return PanelTransportContext(
                transportEnvironmentID: resolved,
                logicalEnvironmentID: resolved,
                remoteMachine: nil
            )
        }
        let resolved = try resolveEnvironmentID(explicit: nil)
        return PanelTransportContext(
            transportEnvironmentID: resolved,
            logicalEnvironmentID: resolved,
            remoteMachine: nil
        )
    }

    func pullRequestProjectTargets(
        environmentID: String,
        projectID: String?,
        strictProjectMatch: Bool = false
    ) -> [(projectID: String, projectName: String?, cwd: String)] {
        let allProjects = frames.catalog.liveProjects(environmentID: environmentID)
        if let projectID, !projectID.isEmpty {
            if let match = allProjects.first(where: { $0.id == projectID }) {
                let root = match.workspaceRoot.trimmingCharacters(in: .whitespacesAndNewlines)
                if !root.isEmpty, root != "." {
                    return [(match.id, match.title, root)]
                }
            }
            if strictProjectMatch {
                return []
            }
        }
        let activeProjects = allProjects.filter { !$0.isArchived }
        let gitProjects = activeProjects.filter(\.isGitRepository)
        let preferred = gitProjects.isEmpty ? activeProjects : gitProjects
        var seenRoots = Set<String>()
        var targets: [(projectID: String, projectName: String?, cwd: String)] = []
        for proj in preferred {
            let root = proj.workspaceRoot.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !root.isEmpty, root != ".", seenRoots.insert(root).inserted else { continue }
            targets.append((proj.id, proj.title, root))
        }
        if targets.isEmpty {
            for proj in allProjects {
                let root = proj.workspaceRoot.trimmingCharacters(in: .whitespacesAndNewlines)
                guard !root.isEmpty, root != ".", seenRoots.insert(root).inserted else { continue }
                targets.append((proj.id, proj.title, root))
            }
        }
        return targets
    }

    /// Resolves an absolute workspace root for a pull request RPC; never falls back to `"."`,
    /// which `validate_cwd_and_thread` (`crates/goat2-host-ports/src/forge/ws.rs:364-374`) rejects.
    func resolvePullRequestCwd(
        environmentID: String,
        projectID: String?,
        threadID: String? = nil,
        transportEnvironmentID: String? = nil
    ) throws -> String {
        if let first = pullRequestProjectTargets(environmentID: environmentID, projectID: projectID).first {
            return first.cwd
        }
        if let threadID, !threadID.isEmpty {
            let rawThreadID = HostScopedThreadID.rawThreadID(from: threadID)
            for candidateEnv in [environmentID, transportEnvironmentID].compactMap({ $0 }) {
                if let root = frames.threadCardMetadata(environmentID: candidateEnv, rawThreadID: rawThreadID)?
                    .workspaceRoot?.trimmingCharacters(in: .whitespacesAndNewlines),
                   !root.isEmpty, root != "." {
                    return root
                }
            }
        }
        throw GoatCoreError.rpcFailure(message: "No project workspace is available on this host for pull requests.")
    }

    func pullRequestWireTarget(_ target: GoatPullRequestTarget) -> [String: Any] {
        let resolvedHost = (target.host?.trimmingCharacters(in: .whitespacesAndNewlines))
            .flatMap { $0.isEmpty ? nil : $0 } ?? "github.com"
        return [
            "host": resolvedHost,
            "repository": target.repository,
            "number": target.number,
        ]
    }

    private static func wireMergeMethod(_ method: PrMergeMethod) -> String {
        switch method {
        case .merge: return "merge"
        case .squash: return "squash"
        case .rebase: return "rebase"
        }
    }

    private static func wireReviewPosition(_ position: ReviewPosition) -> [String: Any] {
        switch position {
        case .added(let newLine):
            return ["kind": "added", "newLine": max(1, newLine)]
        case .deleted(let oldLine):
            return ["kind": "deleted", "oldLine": max(1, oldLine)]
        case .context(let oldLine, let newLine, let side):
            return [
                "kind": "context",
                "oldLine": max(1, oldLine),
                "newLine": max(1, newLine),
                "side": side.rawValue,
            ]
        }
    }

    private func prTargetContext(
        _ target: GoatPullRequestTarget
    ) throws -> (panel: PanelTransportContext, cwd: String, rawThreadID: String?) {
        let panel = try resolvePanelTransport(for: target.environmentId.isEmpty ? nil : target.environmentId)
        let rawThreadID: String? = target.threadId
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .flatMap { $0.isEmpty ? nil : HostScopedThreadID.rawThreadID(from: $0) }
        if panel.remoteMachine != nil, rawThreadID == nil {
            throw GoatCoreError.rpcFailure(
                message: "Pull requests on a remote peer require an active thread on that machine."
            )
        }
        let cwd = try resolvePullRequestCwd(
            environmentID: panel.logicalEnvironmentID,
            projectID: target.projectId,
            threadID: target.threadId,
            transportEnvironmentID: panel.transportEnvironmentID
        )
        return (panel, cwd, rawThreadID)
    }

    private func performPullRequestRPC(
        panel: PanelTransportContext,
        method: String,
        payload: [String: Any],
        threadID: String? = nil
    ) async throws -> String? {
        var wire = payload
        if let threadID, !threadID.isEmpty {
            wire["threadId"] = threadID
        }
        if let remoteMachine = panel.remoteMachine {
            wire["machine"] = remoteMachine.wireObject
        }
        return try await performCanonicalRPC(
            environmentID: panel.transportEnvironmentID,
            method: method,
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(wire),
            clientRequestID: UUID().uuidString
        )
    }

    /// Rust phone policy (`crates/goat2-host-ws/src/ws/phone_policy.rs:420-445`) enforces
    /// `"source-control:write"` for all pull request mutations.
    private func scopeCanWritePullRequests(transportEnvironmentID: String) -> Bool {
        let scopes = frames.botSettings.snapshot(for: transportEnvironmentID).scopes
        return scopes.map { $0.contains("source-control:write") } ?? false
    }

    /// Rust phone policy (`crates/goat2-host-ws/src/ws/phone_policy.rs:367`) enforces
    /// `"orchestration:operate"` for `WatchThreadPullRequest`.
    private func scopeCanWatchPullRequests(transportEnvironmentID: String) -> Bool {
        let scopes = frames.botSettings.snapshot(for: transportEnvironmentID).scopes
        return scopes.map { $0.contains("orchestration:operate") } ?? false
    }

    private func resolvedEnvironmentLabel(for panel: PanelTransportContext) -> String {
        if let remote = panel.remoteMachine {
            return remote.name
        }
        return lock.withLock { pairedMachines[panel.logicalEnvironmentID]?.displayName }
            ?? frames.hostLabel(for: panel.logicalEnvironmentID)
            ?? panel.logicalEnvironmentID
    }

    // MARK: - List, Stats, Invalidation & Filter Options

    public func loadPullRequestList(request: PullRequestListRequest) async throws -> PullRequestListPage {
        let state: (
            order: [String],
            records: [String: PersistedPairedMachineRecord],
            statuses: [String: MachineConnectionStatus]
        ) = lock.withLock {
            (machineOrder, pairedMachines, connectionStatusByEnv)
        }

        // Phones query directly paired hosts 1-hop (`phone_policy.rs:73`); threadless
        // `pull_request_list` with `machine` is rejected by `remote_panel` (`unary.rs:33-46`).
        let envOptions: [PullRequestEnvironmentOption] = state.order.compactMap { id in
            guard let rec = state.records[id] else { return nil }
            let st = state.statuses[id] ?? .offline
            return PullRequestEnvironmentOption(
                id: id,
                label: frames.hostLabel(for: id) ?? rec.displayName,
                isConnected: st == .online || st == .degraded
            )
        }

        var projectOptions: [PullRequestProjectOption] = []
        for id in state.order {
            for proj in frames.catalog.liveProjects(environmentID: id) where !proj.isArchived {
                projectOptions.append(PullRequestProjectOption(environmentId: id, projectId: proj.id, name: proj.title))
            }
        }

        let requestedProjectID = request.controls.projectId?.trimmingCharacters(in: .whitespacesAndNewlines)
        let hasProjectFilter = !(requestedProjectID?.isEmpty ?? true)
        let requestedProjectEnvID = request.controls.projectEnvironmentId?.trimmingCharacters(in: .whitespacesAndNewlines)

        let targetEnvs: [String]
        if let envID = request.environmentId?.trimmingCharacters(in: .whitespacesAndNewlines), !envID.isEmpty {
            targetEnvs = [envID]
        } else if hasProjectFilter, let projEnvID = requestedProjectEnvID, !projEnvID.isEmpty {
            targetEnvs = [projEnvID]
        } else {
            targetEnvs = state.order.filter { envID in
                let st = state.statuses[envID] ?? .offline
                return st == .online || st == .degraded
            }
        }

        let cacheKey = Self.pullRequestListCacheKey(request: request, targetEnvs: targetEnvs)
        if !request.refresh {
            let now = Date()
            if let cached: PullRequestListPage = lock.withLock({
                guard let hit = cachedPRListPagesByKey[cacheKey],
                      now.timeIntervalSince(hit.fetchedAt) < 20.0 else { return nil }
                return hit.page
            }) {
                return cached
            }
        } else {
            _ = lock.withLock { cachedPRListPagesByKey.removeValue(forKey: cacheKey) }
        }

        let envsToQuery = targetEnvs.isEmpty ? [try resolveEnvironmentID(explicit: nil)] : targetEnvs
        var queryPlans: [(panel: PanelTransportContext, projectID: String, projectName: String?, cwd: String)] = []
        var errors: [String] = []
        for envID in envsToQuery {
            do {
                let panel = try resolvePanelTransport(for: envID)
                if panel.remoteMachine != nil {
                    errors.append("Pair directly with \(panel.remoteMachine?.name ?? envID) to list its pull requests.")
                    continue
                }
                let projects = pullRequestProjectTargets(
                    environmentID: panel.logicalEnvironmentID,
                    projectID: requestedProjectID,
                    strictProjectMatch: hasProjectFilter
                )
                for proj in projects {
                    queryPlans.append((panel, proj.projectID, proj.projectName, proj.cwd))
                }
            } catch {
                errors.append(error.localizedDescription)
            }
        }

        let isSingleProjectQuery = queryPlans.count == 1
        let maxConcurrentPRList = 4
        struct PlanOutcome: Sendable {
            let index: Int
            let items: [PullRequestListEntry]
            let nextCursor: String?
            let error: String?
        }
        var planOutcomes: [PlanOutcome] = []
        planOutcomes.reserveCapacity(queryPlans.count)
        await withTaskGroup(of: PlanOutcome.self) { group in
            var nextIdx = 0
            func enqueue() {
                guard nextIdx < queryPlans.count else { return }
                let idx = nextIdx
                let plan = queryPlans[idx]
                nextIdx += 1
                group.addTask { [weak self] in
                    guard let self else {
                        return PlanOutcome(index: idx, items: [], nextCursor: nil, error: nil)
                    }
                    var payload: [String: Any] = [
                        "cwd": plan.cwd,
                        "state": request.controls.state.rawValue,
                        "involvement": request.controls.involvement.rawValue,
                        "limit": max(1, min(50, request.limit)),
                    ]
                    let trimmedQuery = request.query.trimmingCharacters(in: .whitespacesAndNewlines)
                    if !trimmedQuery.isEmpty { payload["query"] = trimmedQuery }
                    if let author = request.controls.filters.author, !author.isEmpty { payload["author"] = author }
                    if let draft = request.controls.filters.draft { payload["draft"] = (draft == .only) }
                    if let review = request.controls.filters.review { payload["review"] = review.rawValue }
                    if let checks = request.controls.filters.checks { payload["checks"] = checks.rawValue }
                    let labels = request.controls.filters.selectedLabels
                    if !labels.isEmpty { payload["labels"] = Array(labels.prefix(10)) }
                    if request.refresh { payload["refresh"] = true }
                    if isSingleProjectQuery, let cursor = request.cursor, !cursor.isEmpty,
                       let cursorObj = LiveGoatCoreClientProjections.parseJSONObject(cursor) {
                        payload["cursor"] = cursorObj
                    }
                    do {
                        let raw = try await self.performPullRequestRPC(
                            panel: plan.panel,
                            method: "pull_request_list",
                            payload: payload
                        )
                        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
                        let envLabel = self.resolvedEnvironmentLabel(for: plan.panel)
                        let parsed = Self.parsePullRequestListResponse(
                            root,
                            environmentID: plan.panel.logicalEnvironmentID,
                            environmentLabel: envLabel,
                            defaultProjectID: plan.projectID,
                            defaultProjectName: plan.projectName
                        )
                        return PlanOutcome(index: idx, items: parsed.items, nextCursor: parsed.nextCursor, error: nil)
                    } catch {
                        return PlanOutcome(index: idx, items: [], nextCursor: nil, error: error.localizedDescription)
                    }
                }
            }
            for _ in 0..<min(maxConcurrentPRList, queryPlans.count) { enqueue() }
            for await outcome in group {
                planOutcomes.append(outcome)
                enqueue()
            }
        }
        planOutcomes.sort { $0.index < $1.index }

        var items: [PullRequestListEntry] = []
        var seenEntryIDs = Set<String>()
        var nextCursor: String?
        for outcome in planOutcomes {
            if let err = outcome.error {
                errors.append(err)
                continue
            }
            for item in outcome.items where seenEntryIDs.insert(item.id).inserted {
                items.append(item)
            }
            if isSingleProjectQuery && nextCursor == nil {
                nextCursor = outcome.nextCursor
            }
        }
        let labelFacets = Dictionary(grouping: items.flatMap(\.labels), by: \.name).values.compactMap(\.first)
        let authorFacets = Array(Set(items.compactMap(\.author?.login))).sorted()
        let page = PullRequestListPage(
            items: items,
            nextCursor: nextCursor,
            environments: envOptions,
            projects: projectOptions,
            labelFacets: labelFacets,
            authorFacets: authorFacets,
            errors: errors,
            hasProviders: true
        )
        if errors.isEmpty {
            lock.withLock {
                if cachedPRListPagesByKey.count > 32 {
                    cachedPRListPagesByKey.removeAll()
                }
                cachedPRListPagesByKey[cacheKey] = (fetchedAt: Date(), page: page)
            }
        }
        return page
    }

    private static func pullRequestListCacheKey(
        request: PullRequestListRequest,
        targetEnvs: [String]
    ) -> String {
        let envs = targetEnvs.joined(separator: ",")
        let labels = request.controls.filters.selectedLabels.sorted().joined(separator: ",")
        return [
            envs,
            request.environmentId ?? "*",
            request.controls.projectEnvironmentId ?? "*",
            request.controls.projectId ?? "*",
            request.controls.state.rawValue,
            request.controls.involvement.rawValue,
            request.controls.filters.author ?? "",
            request.controls.filters.draft?.rawValue ?? "",
            request.controls.filters.review?.rawValue ?? "",
            request.controls.filters.checks?.rawValue ?? "",
            labels,
            request.query.trimmingCharacters(in: .whitespacesAndNewlines),
            "\(request.limit)",
            request.cursor ?? "",
        ].joined(separator: "|")
    }

    public func loadPullRequestListStats(
        environmentID: String,
        refs: [PullRequestReference]
    ) async throws -> [String: PullRequestDiffCounts] {
        let panel = try resolvePanelTransport(for: environmentID.isEmpty ? nil : environmentID)
        let now = Date()
        var counts: [String: PullRequestDiffCounts] = [:]
        var missingRefs: [PullRequestReference] = []
        lock.withLock {
            for ref in refs {
                let cacheKey = "\(panel.logicalEnvironmentID)::\(ref.key)"
                if let hit = cachedPRStatsByKey[cacheKey], now.timeIntervalSince(hit.fetchedAt) < 30.0 {
                    counts[ref.key] = hit.counts
                } else {
                    missingRefs.append(ref)
                }
            }
        }
        guard !missingRefs.isEmpty else { return counts }
        let maxConcurrentStats = 4
        await withTaskGroup(of: (String, PullRequestDiffCounts?).self) { group in
            var nextIdx = 0
            func enqueue() {
                guard nextIdx < missingRefs.count else { return }
                let ref = missingRefs[nextIdx]
                nextIdx += 1
                group.addTask { [weak self] in
                    guard let self else { return (ref.key, nil) }
                    let target = GoatPullRequestTarget(
                        environmentId: panel.logicalEnvironmentID,
                        projectId: ref.projectId,
                        repository: ref.repository,
                        number: ref.number,
                        host: ref.host
                    )
                    guard let detail = try? await self.loadPullRequestDetailV2(target: target) else {
                        return (ref.key, nil)
                    }
                    let diffCounts = PullRequestDiffCounts(
                        additions: detail.entry.additions,
                        deletions: detail.entry.deletions,
                        changedFiles: detail.entry.changedFiles
                    )
                    return (ref.key, diffCounts)
                }
            }
            for _ in 0..<min(maxConcurrentStats, missingRefs.count) { enqueue() }
            for await (key, diffCounts) in group {
                if let diffCounts {
                    counts[key] = diffCounts
                    lock.withLock {
                        if cachedPRStatsByKey.count > 128 { cachedPRStatsByKey.removeAll() }
                        cachedPRStatsByKey["\(panel.logicalEnvironmentID)::\(key)"] = (fetchedAt: Date(), counts: diffCounts)
                    }
                }
                enqueue()
            }
        }
        return counts
    }

    public func invalidatePullRequests(environmentID: String, reference: PullRequestReference?) async throws {
        lock.withLock {
            cachedPRListPagesByKey.removeAll()
            cachedPRStatsByKey.removeAll()
        }
        let envID = try resolveEnvironmentID(explicit: environmentID.isEmpty ? nil : environmentID)
        let panel = PanelTransportContext(
            transportEnvironmentID: envID,
            logicalEnvironmentID: envID,
            remoteMachine: nil
        )
        if let reference {
            let cwd = try resolvePullRequestCwd(
                environmentID: panel.logicalEnvironmentID,
                projectID: reference.projectId
            )
            let resolvedHost = (reference.host?.trimmingCharacters(in: .whitespacesAndNewlines))
                .flatMap { $0.isEmpty ? nil : $0 } ?? "github.com"
            let prRef: [String: Any] = [
                "host": resolvedHost,
                "repository": reference.repository,
                "number": reference.number,
            ]
            _ = try await performPullRequestRPC(
                panel: panel,
                method: "pull_request_get",
                payload: ["cwd": cwd, "pullRequest": prRef, "refresh": true]
            )
        } else {
            let projectTargets = pullRequestProjectTargets(
                environmentID: panel.logicalEnvironmentID,
                projectID: nil
            )
            let maxConcurrentInvalidate = 4
            try await withThrowingTaskGroup(of: Void.self) { group in
                var nextIdx = 0
                func enqueue() {
                    guard nextIdx < projectTargets.count else { return }
                    let proj = projectTargets[nextIdx]
                    nextIdx += 1
                    group.addTask { [weak self] in
                        guard let self else { return }
                        _ = try await self.performPullRequestRPC(
                            panel: panel,
                            method: "pull_request_list",
                            payload: [
                                "cwd": proj.cwd,
                                "state": "open",
                                "involvement": "all",
                                "limit": 1,
                                "refresh": true,
                            ]
                        )
                    }
                }
                for _ in 0..<min(maxConcurrentInvalidate, projectTargets.count) { enqueue() }
                for try await _ in group {
                    enqueue()
                }
            }
        }
    }

    public func searchPullRequestFilterOptions(
        request: PullRequestFilterOptionsRequest
    ) async throws -> PullRequestFilterOptionsResult {
        let envID = try resolveEnvironmentID(explicit: request.environmentIds.first)
        let panel = PanelTransportContext(
            transportEnvironmentID: envID,
            logicalEnvironmentID: envID,
            remoteMachine: nil
        )
        let cwd = try resolvePullRequestCwd(
            environmentID: panel.logicalEnvironmentID,
            projectID: request.projectId
        )
        var payload: [String: Any] = [
            "cwd": cwd,
            // `PullRequestSearchRelation::All` requires `repositories` or `organizations`;
            // `"involved"` is valid without a repository/organization scope.
            "relation": "involved",
            "state": "all",
            "limit": 25,
        ]
        let trimmed = request.query.trimmingCharacters(in: .whitespacesAndNewlines)
        if !trimmed.isEmpty { payload["query"] = trimmed }
        let raw = try await performPullRequestRPC(
            panel: panel,
            method: "pull_request_search",
            payload: payload
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let container = (root["pullRequestSearch"] as? [String: Any]) ?? root
        let rawItems = (container["items"] as? [[String: Any]]) ?? (container["pullRequests"] as? [[String: Any]]) ?? []
        var options: [PullRequestFilterOptionItem] = []
        var seen = Set<String>()
        for row in rawItems {
            switch request.kind {
            case .authors:
                let login = ((row["author"] as? [String: Any])?["login"] as? String)
                    ?? (row["author"] as? String)
                    ?? ""
                if !login.isEmpty, seen.insert(login).inserted {
                    options.append(PullRequestFilterOptionItem(value: login, label: login))
                }
            case .labels:
                for lbl in (row["labels"] as? [[String: Any]]) ?? [] {
                    let name = (lbl["name"] as? String) ?? ""
                    if !name.isEmpty, seen.insert(name).inserted {
                        options.append(PullRequestFilterOptionItem(
                            value: name,
                            label: name,
                            color: lbl["color"] as? String
                        ))
                    }
                }
            default:
                let num = (row["number"] as? Int) ?? 0
                let title = (row["title"] as? String) ?? "#\(num)"
                let key = "\(num)"
                if num > 0, seen.insert(key).inserted {
                    options.append(PullRequestFilterOptionItem(value: key, label: "#\(num) \(title)"))
                }
            }
        }
        return PullRequestFilterOptionsResult(items: options, incomplete: false)
    }

    // MARK: - Detail, Checks, Activity, Diff, Viewed, Stack, Linked Threads & Review Guide

    public func loadPullRequestDetailV2(target: GoatPullRequestTarget) async throws -> PullRequestDetailRecord {
        try await loadPullRequestDetailV2(target: target, refresh: false)
    }

    private func loadPullRequestDetailV2(
        target: GoatPullRequestTarget,
        refresh: Bool
    ) async throws -> PullRequestDetailRecord {
        let (panel, cwd, rawThreadID) = try prTargetContext(target)
        let wirePR = pullRequestWireTarget(target)
        var getPayload: [String: Any] = [
            "cwd": cwd,
            "pullRequest": wirePR,
            "includeDetail": true,
        ]
        if refresh { getPayload["refresh"] = true }
        let capsPayload: [String: Any] = [
            "cwd": cwd,
            "pullRequest": wirePR,
        ]

        async let detailRawTask = performPullRequestRPC(
            panel: panel,
            method: "pull_request_get",
            payload: getPayload,
            threadID: rawThreadID
        )
        async let capsRawTask: String? = try? await performPullRequestRPC(
            panel: panel,
            method: "pull_request_capabilities",
            payload: capsPayload,
            threadID: rawThreadID
        )

        let raw = try await detailRawTask
        let capsRaw = await capsRawTask
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let capsRoot = capsRaw.flatMap { LiveGoatCoreClientProjections.parseJSONObject($0) }
        let envLabel = resolvedEnvironmentLabel(for: panel)
        let scopeCanWrite = scopeCanWritePullRequests(transportEnvironmentID: panel.transportEnvironmentID)
        let scopeCanWatch = scopeCanWatchPullRequests(transportEnvironmentID: panel.transportEnvironmentID)
        return Self.parsePullRequestDetailRecord(
            root,
            target: target,
            environmentLabel: envLabel,
            capabilitiesRoot: capsRoot,
            scopeCanWrite: scopeCanWrite,
            scopeCanWatch: scopeCanWatch
        )
    }

    public func loadPullRequestChecks(target: GoatPullRequestTarget) async throws -> [PrCheckRunItem] {
        let detail = try await loadPullRequestDetailV2(target: target)
        return detail.checks
    }

    public func loadPullRequestActivity(target: GoatPullRequestTarget) async throws -> PullRequestActivityRecord {
        let (panel, cwd, rawThreadID) = try prTargetContext(target)
        let raw = try await performPullRequestRPC(
            panel: panel,
            method: "pull_request_timeline",
            payload: ["cwd": cwd, "pullRequest": pullRequestWireTarget(target)],
            threadID: rawThreadID
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        return Self.parsePullRequestActivityRecord(root)
    }

    public func loadPullRequestDiff(
        target: GoatPullRequestTarget,
        commit: String?,
        cursor: String?
    ) async throws -> PullRequestDiffPage {
        let (panel, cwd, rawThreadID) = try prTargetContext(target)
        var payload: [String: Any] = [
            "cwd": cwd,
            "pullRequest": pullRequestWireTarget(target),
        ]
        if let commit, !commit.isEmpty { payload["commit"] = commit }
        if let cursor, !cursor.isEmpty { payload["cursor"] = cursor }
        let raw = try await performPullRequestRPC(
            panel: panel,
            method: "pull_request_diff",
            payload: payload,
            threadID: rawThreadID
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        return Self.parsePullRequestDiffPage(root)
    }

    public func loadPullRequestWithheldDiff(
        target: GoatPullRequestTarget,
        path: String,
        revision: String?
    ) async throws -> DiffFileDetail {
        let (panel, cwd, rawThreadID) = try prTargetContext(target)
        var payload: [String: Any] = [
            "cwd": cwd,
            "pullRequest": pullRequestWireTarget(target),
            "path": path,
        ]
        // `ClientFrame::PullRequestDiff.revision` is `PullRequestDiffRevision { baseSha, headSha }`
        // (`crates/goat2-contracts/src/forge_pr.rs:448-455`); never send a bare String.
        if let revisionObj = Self.parsePullRequestDiffRevisionObject(revision) {
            payload["revision"] = revisionObj
        }
        let raw = try await performPullRequestRPC(
            panel: panel,
            method: "pull_request_diff",
            payload: payload,
            threadID: rawThreadID
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let page = Self.parsePullRequestDiffPage(root)
        if let match = page.files.first(where: { $0.summary.path == path }) ?? page.files.first {
            return match
        }
        return DiffFileDetail(summary: DiffFileSummaryItem(path: path, status: .modified, additions: 0, deletions: 0), hunks: [])
    }

    public func loadPullRequestChangeBreakdown(
        target: GoatPullRequestTarget
    ) async throws -> [PullRequestChangeBreakdownItem] {
        let page = try await loadPullRequestDiff(target: target, commit: nil, cursor: nil)
        var byDir: [String: (add: Int, del: Int)] = [:]
        for file in page.files {
            let comps = file.summary.path.split(separator: "/")
            let bucket = comps.count > 1 ? String(comps[0]) : "Root"
            var cur = byDir[bucket] ?? (0, 0)
            cur.add += file.summary.additions
            cur.del += file.summary.deletions
            byDir[bucket] = cur
        }
        return byDir.map { PullRequestChangeBreakdownItem(label: $0.key, additions: $0.value.add, deletions: $0.value.del) }
            .sorted { ($0.additions + $0.deletions) > ($1.additions + $1.deletions) }
    }

    public func loadPullRequestFilesViewed(target: GoatPullRequestTarget) async throws -> Set<String> {
        let (panel, cwd, rawThreadID) = try prTargetContext(target)
        let raw = try await performPullRequestRPC(
            panel: panel,
            method: "pull_request_viewed_files",
            payload: ["cwd": cwd, "pullRequest": pullRequestWireTarget(target)],
            threadID: rawThreadID
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let container = (root["pullRequestViewedFiles"] as? [String: Any]) ?? root
        // `PullRequestViewedFiles` (`crates/goat2-contracts/src/subscribe/command_types.rs:381-398`)
        // returns `{ files: [{ path, state: "viewed"|"unviewed"|"dismissed" }], truncated }`.
        if let filesArr = container["files"] as? [[String: Any]] {
            let viewedPaths = filesArr.compactMap { entry -> String? in
                guard let path = entry["path"] as? String, !path.isEmpty,
                      (entry["state"] as? String)?.lowercased() == "viewed" else {
                    return nil
                }
                return path
            }
            return Set(viewedPaths)
        }
        let paths = (container["paths"] as? [String]) ?? (container["viewedFiles"] as? [String]) ?? []
        return Set(paths)
    }

    public func setPullRequestFilesViewed(
        target: GoatPullRequestTarget,
        updates: [String: Bool]
    ) async throws -> Set<String> {
        let (panel, cwd, rawThreadID) = try prTargetContext(target)
        let pairs = Array(updates)
        let maxConcurrentUpdates = 4
        try await withThrowingTaskGroup(of: Void.self) { group in
            var nextIdx = 0
            func enqueue() {
                guard nextIdx < pairs.count else { return }
                let (path, viewed) = pairs[nextIdx]
                nextIdx += 1
                group.addTask { [weak self] in
                    guard let self else { return }
                    _ = try await self.performPullRequestRPC(
                        panel: panel,
                        method: "pull_request_set_file_viewed",
                        payload: [
                            "cwd": cwd,
                            "pullRequest": self.pullRequestWireTarget(target),
                            "input": ["path": path, "viewed": viewed],
                        ],
                        threadID: rawThreadID
                    )
                }
            }
            for _ in 0..<min(maxConcurrentUpdates, pairs.count) { enqueue() }
            for try await _ in group {
                enqueue()
            }
        }
        return try await loadPullRequestFilesViewed(target: target)
    }

    public func loadPullRequestStack(target: GoatPullRequestTarget) async throws -> PullRequestStackRecord? {
        let detail = try await loadPullRequestDetailV2(target: target)
        guard let pos = detail.entry.stack, pos.total > 1 else { return nil }
        return PullRequestStackRecord(
            number: target.number,
            baseBranch: detail.entry.baseBranch,
            layers: [
                PullRequestStackLayer(
                    projectId: target.projectId,
                    repository: target.repository,
                    number: target.number,
                    title: detail.entry.title,
                    headBranch: detail.entry.headBranch,
                    headSha: detail.entry.headSha,
                    state: detail.entry.state,
                    isDraft: detail.entry.isDraft,
                    position: pos.position,
                    total: pos.total,
                    isCurrent: true
                ),
            ],
            isFresh: true
        )
    }

    public func loadPullRequestLinkedThreads(target: GoatPullRequestTarget) async throws -> [PullRequestLinkedThread] {
        let (panel, cwd, rawThreadID) = try prTargetContext(target)
        let raw = try await performPullRequestRPC(
            panel: panel,
            method: "pull_request_linked_threads",
            payload: ["cwd": cwd, "pullRequest": pullRequestWireTarget(target)],
            threadID: rawThreadID
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let container = (root["pullRequestLinkedThreads"] as? [String: Any]) ?? root
        let arr = (container["threads"] as? [[String: Any]]) ?? []
        return arr.compactMap { row in
            guard let id = (row["id"] as? String) ?? (row["threadId"] as? String), !id.isEmpty else { return nil }
            let archivedAt = (row["archivedAt"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
            let isArchived = (archivedAt != nil && !(archivedAt?.isEmpty ?? true))
                || (row["isArchived"] as? Bool) ?? (row["archived"] as? Bool) ?? false
            return PullRequestLinkedThread(
                id: id,
                environmentId: panel.logicalEnvironmentID,
                title: (row["title"] as? String) ?? "Thread",
                isSettled: (row["settled"] as? Bool) ?? (row["isSettled"] as? Bool) ?? false,
                isArchived: isArchived
            )
        }
    }

    public func loadPullRequestReviewGuide(target: GoatPullRequestTarget) async throws -> PullRequestReviewGuideEnvelope {
        let detail = try await loadPullRequestDetailV2(target: target)
        return PullRequestReviewGuideEnvelope(
            enabled: false,
            canWrite: false,
            currentHeadSha: detail.entry.headSha,
            guide: nil,
            runState: .idle
        )
    }

    public func generatePullRequestReviewGuide(target: GoatPullRequestTarget) async throws -> PullRequestReviewGuideEnvelope {
        _ = target
        throw GoatCoreError.rpcFailure(message: "Review guides are not supported on this host yet.")
    }

    // MARK: - Pull Request Mutations

    public func runPullRequestAction(
        target: GoatPullRequestTarget,
        action: PullRequestMutationAction
    ) async throws -> PullRequestDetailRecord {
        let (panel, cwd, rawThreadID) = try prTargetContext(target)
        let input: [String: Any]
        switch action {
        case .merge(let method):
            input = ["action": "merge", "mergeMethod": Self.wireMergeMethod(method)]
        case .mergeStack:
            throw GoatCoreError.rpcFailure(message: "Stack merge is not supported over mobile WebSocket.")
        case .enableAutoMerge(let method):
            input = ["action": "enable-auto-merge", "mergeMethod": Self.wireMergeMethod(method)]
        case .disableAutoMerge:
            input = ["action": "disable-auto-merge"]
        case .close:
            input = ["action": "close"]
        case .reopen:
            input = ["action": "reopen"]
        case .ready:
            input = ["action": "ready"]
        case .draft:
            input = ["action": "draft"]
        case .revert:
            input = ["action": "revert"]
        case .deleteBranch:
            input = ["action": "delete-branch"]
        case .approveWorkflows:
            input = ["action": "approve-workflows"]
        case .updateBranch(let method):
            input = ["action": "update-branch", "updateMethod": method.lowercased()]
        }
        _ = try await performPullRequestRPC(
            panel: panel,
            method: "pull_request_run_action",
            payload: ["cwd": cwd, "pullRequest": pullRequestWireTarget(target), "input": input],
            threadID: rawThreadID
        )
        return try await loadPullRequestDetailV2(target: target, refresh: true)
    }

    public func updatePullRequest(
        target: GoatPullRequestTarget,
        update: PullRequestFieldUpdate
    ) async throws -> PullRequestDetailRecord {
        let (panel, cwd, rawThreadID) = try prTargetContext(target)
        var input: [String: Any] = [:]
        if let title = update.title { input["title"] = title }
        if let body = update.body { input["body"] = body }
        if let maintainer = update.maintainerCanModify { input["maintainerCanModify"] = maintainer }
        _ = try await performPullRequestRPC(
            panel: panel,
            method: "pull_request_update",
            payload: ["cwd": cwd, "pullRequest": pullRequestWireTarget(target), "input": input],
            threadID: rawThreadID
        )
        return try await loadPullRequestDetailV2(target: target, refresh: true)
    }

    public func submitPullRequestReview(target: GoatPullRequestTarget, submission: PRReviewSubmission) async throws {
        let (panel, cwd, rawThreadID) = try prTargetContext(target)
        let commentsPayload: [[String: Any]] = submission.comments.map { comment in
            var dict: [String: Any] = [
                "path": comment.path,
                "body": comment.body,
                "position": Self.wireReviewPosition(comment.position),
            ]
            if let oldPath = comment.oldPath, !oldPath.isEmpty { dict["oldPath"] = oldPath }
            return dict
        }
        _ = try await performPullRequestRPC(
            panel: panel,
            method: "pull_request_submit_review",
            payload: [
                "cwd": cwd,
                "pullRequest": pullRequestWireTarget(target),
                "input": [
                    "verdict": submission.verdict.rawValue,
                    "body": submission.body,
                    "comments": commentsPayload,
                    "expectedHeadSha": submission.expectedHeadSHA,
                ] as [String: Any],
            ],
            threadID: rawThreadID
        )
    }

    public func postPullRequestComment(target: GoatPullRequestTarget, body: String) async throws {
        let (panel, cwd, rawThreadID) = try prTargetContext(target)
        _ = try await performPullRequestRPC(
            panel: panel,
            method: "pull_request_comment",
            payload: ["cwd": cwd, "pullRequest": pullRequestWireTarget(target), "input": ["body": body]],
            threadID: rawThreadID
        )
    }

    public func updatePullRequestComment(
        target: GoatPullRequestTarget,
        commentID: String,
        kind: PullRequestCommentKind,
        body: String
    ) async throws {
        guard kind == .issueComment || kind == .reviewComment else {
            throw GoatCoreError.rpcFailure(message: "Editing review summaries is not supported by the forge wire contract.")
        }
        let (panel, cwd, rawThreadID) = try prTargetContext(target)
        _ = try await performPullRequestRPC(
            panel: panel,
            method: "pull_request_update_comment",
            payload: [
                "cwd": cwd,
                "pullRequest": pullRequestWireTarget(target),
                "input": ["commentId": commentID, "kind": kind.rawValue, "body": body],
            ],
            threadID: rawThreadID
        )
    }

    public func replyToPullRequestThread(
        target: GoatPullRequestTarget,
        threadID: String,
        body: String
    ) async throws -> ReviewThreadComment {
        let (panel, cwd, rawThreadID) = try prTargetContext(target)
        let raw = try await performPullRequestRPC(
            panel: panel,
            method: "pull_request_reply_thread",
            payload: [
                "cwd": cwd,
                "pullRequest": pullRequestWireTarget(target),
                "input": ["threadId": threadID, "body": body],
            ],
            threadID: rawThreadID
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let c = (root["comment"] as? [String: Any]) ?? root
        if let realID = (c["id"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !realID.isEmpty {
            return ReviewThreadComment(
                id: realID,
                authorLogin: ((c["author"] as? [String: Any])?["login"] as? String) ?? (c["authorLogin"] as? String),
                body: (c["body"] as? String) ?? body,
                createdAtMs: LiveGoatCoreClientProjections.uint64Value(c["createdAtMs"]) ?? UInt64(Date().timeIntervalSince1970 * 1000)
            )
        }
        // Real Rust host returns empty `CommandValue {}` (`pr_writes.rs:550-592`); re-sync the
        // authoritative timeline to retrieve the host-assigned comment ID and metadata.
        let activity = try await loadPullRequestActivity(target: target)
        if let thread = activity.discussions.first(where: { $0.id == threadID })?.thread {
            let trimmedBody = body.trimmingCharacters(in: .whitespacesAndNewlines)
            if let exact = thread.comments.last(where: {
                $0.body.trimmingCharacters(in: .whitespacesAndNewlines) == trimmedBody
            }) {
                return exact
            }
            if let latest = thread.comments.last {
                return latest
            }
        }
        throw GoatCoreError.rpcFailure(message: "Reply was posted, but the updated discussion could not be reloaded.")
    }

    public func setPullRequestThreadResolution(
        target: GoatPullRequestTarget,
        threadID: String,
        resolved: Bool
    ) async throws -> ReviewThread {
        let (panel, cwd, rawThreadID) = try prTargetContext(target)
        let raw = try await performPullRequestRPC(
            panel: panel,
            method: "pull_request_set_thread_resolution",
            payload: [
                "cwd": cwd,
                "pullRequest": pullRequestWireTarget(target),
                "input": ["threadId": threadID, "resolved": resolved],
            ],
            threadID: rawThreadID
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        if let threadObj = root["thread"] as? [String: Any] {
            return Self.parseReviewThread(threadObj, fallbackID: threadID, fallbackResolved: resolved)
        }
        if root["comments"] != nil {
            return Self.parseReviewThread(root, fallbackID: threadID, fallbackResolved: resolved)
        }
        // Real Rust host returns empty `CommandValue {}` (`pr_writes.rs:550-592`); reload the
        // timeline so existing comments and file location are preserved.
        if let activity = try? await loadPullRequestActivity(target: target),
           let fresh = activity.discussions.first(where: { $0.id == threadID })?.thread {
            return ReviewThread(
                id: fresh.id,
                path: fresh.path,
                line: fresh.line,
                side: fresh.side,
                isResolved: resolved,
                isOutdated: fresh.isOutdated,
                comments: fresh.comments,
                commentCount: fresh.commentCount
            )
        }
        return Self.parseReviewThread(root, fallbackID: threadID, fallbackResolved: resolved)
    }

    public func loadPullRequestThreadComments(
        target: GoatPullRequestTarget,
        threadID: String,
        cursor: String
    ) async throws -> PullRequestThreadCommentsPage {
        _ = cursor
        let activity = try await loadPullRequestActivity(target: target)
        if let disc = activity.discussions.first(where: { $0.id == threadID }) {
            return PullRequestThreadCommentsPage(
                comments: disc.thread.comments,
                metadataByID: disc.commentMetadataByID,
                nextCursor: nil
            )
        }
        return PullRequestThreadCommentsPage(comments: [])
    }

    public func setPullRequestReaction(
        target: GoatPullRequestTarget,
        subjectID: String?,
        content: PullRequestReactionKind,
        reacted: Bool
    ) async throws {
        let (panel, cwd, rawThreadID) = try prTargetContext(target)
        var input: [String: Any] = [
            "content": content.rawValue,
            "reacted": reacted,
        ]
        if let subjectID, !subjectID.isEmpty { input["subjectId"] = subjectID }
        _ = try await performPullRequestRPC(
            panel: panel,
            method: "pull_request_set_reaction",
            payload: ["cwd": cwd, "pullRequest": pullRequestWireTarget(target), "input": input],
            threadID: rawThreadID
        )
    }

    public func loadPullRequestLabelCandidates(target: GoatPullRequestTarget) async throws -> PullRequestLabelCandidatesResult {
        let (panel, cwd, rawThreadID) = try prTargetContext(target)
        let raw = try await performPullRequestRPC(
            panel: panel,
            method: "pull_request_label_candidates",
            payload: [
                "cwd": cwd,
                "pullRequest": pullRequestWireTarget(target),
                "input": [:] as [String: Any],
            ],
            threadID: rawThreadID
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let container = (root["pullRequestLabelCandidates"] as? [String: Any]) ?? root
        let arr = (container["candidates"] as? [[String: Any]]) ?? (container["labels"] as? [[String: Any]]) ?? []
        let labels: [PullRequestLabelItem] = arr.compactMap { row in
            guard let name = row["name"] as? String, !name.isEmpty else { return nil }
            return PullRequestLabelItem(
                name: name,
                color: row["color"] as? String,
                description: row["description"] as? String,
                isApplied: (row["isApplied"] as? Bool) ?? false
            )
        }
        return PullRequestLabelCandidatesResult(labels: labels, truncated: (container["truncated"] as? Bool) ?? false)
    }

    public func setPullRequestLabels(
        target: GoatPullRequestTarget,
        labels: [String],
        applied: Bool
    ) async throws -> [PullRequestLabelItem] {
        let (panel, cwd, rawThreadID) = try prTargetContext(target)
        let raw = try await performPullRequestRPC(
            panel: panel,
            method: "pull_request_set_labels",
            payload: [
                "cwd": cwd,
                "pullRequest": pullRequestWireTarget(target),
                "input": ["labels": labels, "applied": applied],
            ],
            threadID: rawThreadID
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        if let arr = root["labels"] as? [[String: Any]] {
            return arr.compactMap { row in
                guard let name = row["name"] as? String, !name.isEmpty else { return nil }
                return PullRequestLabelItem(name: name, color: row["color"] as? String, isApplied: true)
            }
        }
        // Real Rust host returns empty `CommandValue {}` (`pr_writes.rs:550-592`); re-fetch
        // authoritative applied labels so toggling one label never wipes sibling applied labels.
        // `PullRequestSummary.labels` is `Option<Box<Vec<_>>>` (`forge.rs:286`, omitted when absent),
        // so only trust `pull_request_get` when the `labels` array is explicitly serialized;
        // otherwise fall back to `pull_request_label_candidates`.
        let refreshRaw = try await performPullRequestRPC(
            panel: panel,
            method: "pull_request_get",
            payload: [
                "cwd": cwd,
                "pullRequest": pullRequestWireTarget(target),
                "includeDetail": true,
                "refresh": true,
            ],
            threadID: rawThreadID
        )
        let refreshRoot = LiveGoatCoreClientProjections.parseJSONObject(refreshRaw) ?? [:]
        let detailObj = (refreshRoot["pullRequestDetail"] as? [String: Any])
            ?? (refreshRoot["pullRequest"] as? [String: Any])
        let summaryObj = (detailObj?["summary"] as? [String: Any]) ?? detailObj
        if summaryObj?["labels"] is [[String: Any]] {
            let envLabel = resolvedEnvironmentLabel(for: panel)
            let refreshed = Self.parsePullRequestDetailRecord(
                refreshRoot,
                target: target,
                environmentLabel: envLabel
            )
            return refreshed.entry.labels
        }
        let candidates = try await loadPullRequestLabelCandidates(target: target)
        return candidates.labels.filter(\.isApplied)
    }

    public func loadPullRequestReviewerCandidates(
        target: GoatPullRequestTarget,
        query: String?
    ) async throws -> PullRequestReviewerCandidatesResult {
        let (panel, cwd, rawThreadID) = try prTargetContext(target)
        var input: [String: Any] = [:]
        if let query, !query.isEmpty { input["query"] = query }
        let raw = try await performPullRequestRPC(
            panel: panel,
            method: "pull_request_reviewer_candidates",
            payload: [
                "cwd": cwd,
                "pullRequest": pullRequestWireTarget(target),
                "input": input,
            ],
            threadID: rawThreadID
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let container = (root["pullRequestReviewerCandidates"] as? [String: Any]) ?? root
        let arr = (container["reviewers"] as? [[String: Any]]) ?? (container["candidates"] as? [[String: Any]]) ?? []
        let reviewers: [PullRequestReviewerEntry] = arr.compactMap { row in
            guard let login = (row["login"] as? String) ?? (row["id"] as? String), !login.isEmpty else { return nil }
            let kindRaw = ((row["kind"] as? String) ?? "").lowercased()
            return PullRequestReviewerEntry(
                id: (row["id"] as? String) ?? login,
                login: login,
                name: row["name"] as? String,
                avatarUrl: row["avatarUrl"] as? String,
                isTeam: (row["isTeam"] as? Bool) ?? (kindRaw == "team"),
                reviewState: row["reviewState"] as? String,
                isOutdated: (row["isOutdated"] as? Bool) ?? false,
                isRequested: (row["isRequested"] as? Bool) ?? false
            )
        }
        return PullRequestReviewerCandidatesResult(reviewers: reviewers, truncated: (container["truncated"] as? Bool) ?? false)
    }

    public func requestPullRequestReviewers(
        target: GoatPullRequestTarget,
        reviewers: [PullRequestReviewerInput],
        requested: Bool
    ) async throws {
        let (panel, cwd, rawThreadID) = try prTargetContext(target)
        _ = try await performPullRequestRPC(
            panel: panel,
            method: "pull_request_request_reviewers",
            payload: [
                "cwd": cwd,
                "pullRequest": pullRequestWireTarget(target),
                "input": [
                    "reviewers": reviewers.map { ["id": $0.id, "kind": $0.isTeam ? "team" : "user"] },
                    "requested": requested,
                ] as [String: Any],
            ],
            threadID: rawThreadID
        )
    }

    // MARK: - Thread Linked Pull Requests V2

    public func loadThreadLinkedPullRequests(thread: GoatThreadRef) async throws -> [ThreadLinkedPullRequestRecord] {
        let ctx = try resolveGitThreadContext(thread)
        var payload: [String: Any] = ["threadId": ctx.rawThreadID]
        if let remoteMachine = ctx.remoteMachine {
            payload["machine"] = remoteMachine.wireObject
        }
        let raw = try await performCanonicalRPC(
            environmentID: ctx.transportEnvID,
            method: "thread_pull_request",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        return Self.parseThreadLinkedPullRequests(
            root,
            environmentID: ctx.logicalEnvID,
            projectID: frames.threadCardMetadata(environmentID: ctx.logicalEnvID, rawThreadID: ctx.rawThreadID)?.projectID ?? ""
        )
    }

    public func linkThreadPullRequest(thread: GoatThreadRef, input: String) async throws -> [ThreadLinkedPullRequestRecord] {
        _ = try await linkThreadPullRequest(thread: thread, reference: input)
        return try await loadThreadLinkedPullRequests(thread: thread)
    }

    public func unlinkThreadPullRequest(
        thread: GoatThreadRef,
        pullRequestURL: String
    ) async throws -> [ThreadLinkedPullRequestRecord] {
        _ = try await unlinkThreadPullRequest(thread: thread, url: pullRequestURL)
        return try await loadThreadLinkedPullRequests(thread: thread)
    }

    public func setThreadPullRequestWatch(
        thread: GoatThreadRef,
        pullRequestURL: String,
        watching: Bool
    ) async throws -> [ThreadLinkedPullRequestRecord] {
        _ = try await setThreadPullRequestWatch(thread: thread, url: pullRequestURL, watching: watching)
        return try await loadThreadLinkedPullRequests(thread: thread)
    }
}

// MARK: - PullRequestCheckLogLoading

extension LiveGoatCoreClient: PullRequestCheckLogLoading {
    public func loadPullRequestCheckLog(
        target: GoatPullRequestTarget,
        checkURL: String
    ) async throws -> PullRequestCheckLogResult {
        let trimmedURL = checkURL.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedURL.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Check run has no log URL.")
        }
        let (panel, cwd, rawThreadID) = try prTargetContext(target)
        let raw = try await performPullRequestRPC(
            panel: panel,
            method: "pull_request_check_log",
            payload: [
                "cwd": cwd,
                "pullRequest": pullRequestWireTarget(target),
                "checkUrl": trimmedURL,
            ],
            threadID: rawThreadID
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        return Self.parsePullRequestCheckLog(root)
    }
}

extension CutoverGatedGoatCoreClient: PullRequestCheckLogLoading {
    public func loadPullRequestCheckLog(
        target: GoatPullRequestTarget,
        checkURL: String
    ) async throws -> PullRequestCheckLogResult {
        try await ensureCutoverAllowed(operation: "loading pull request check log")
        guard let loader = underlying as? any PullRequestCheckLogLoading else {
            throw GoatCoreError.coreBindingNotAttached(operation: "pullRequests.checkLog(#\(target.number))")
        }
        return try await loader.loadPullRequestCheckLog(target: target, checkURL: checkURL)
    }
}

extension DeferredLiveGoatCoreClient: PullRequestCheckLogLoading {
    func loadPullRequestCheckLog(
        target: GoatPullRequestTarget,
        checkURL: String
    ) async throws -> PullRequestCheckLogResult {
        guard let loader = resolveForPenPairing() as? any PullRequestCheckLogLoading else {
            throw GoatCoreError.coreBindingNotAttached(operation: "pullRequests.checkLog(#\(target.number))")
        }
        return try await loader.loadPullRequestCheckLog(target: target, checkURL: checkURL)
    }
}

extension PullRequestRoutingClient: PullRequestCheckLogLoading {
    public func loadPullRequestCheckLog(
        target: GoatPullRequestTarget,
        checkURL: String
    ) async throws -> PullRequestCheckLogResult {
        guard let loader = underlying as? any PullRequestCheckLogLoading else {
            throw GoatCoreError.coreBindingNotAttached(operation: "pullRequests.checkLog(#\(target.number))")
        }
        let outcome = try await executeRoutedRead(target: target) { dispatched in
            try await loader.loadPullRequestCheckLog(target: dispatched, checkURL: checkURL)
        }
        return outcome.result
    }
}

// MARK: - PullRequestRoutingVerifying

extension LiveGoatCoreClient: PullRequestRoutingVerifying {
    public var supportsPullRequestRoutingVerification: Bool { true }

    public func loadPullRequestRoutingOrigin(target: GoatPullRequestTarget) async throws -> PullRequestRoutingOriginIdentity? {
        let panel = try resolvePanelTransport(for: target.environmentId.isEmpty ? nil : target.environmentId)
        let rawThreadID: String? = target.threadId
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .flatMap { $0.isEmpty ? nil : HostScopedThreadID.rawThreadID(from: $0) }
        // `ClientFrame::ForgeProviders { machine: Some(_), thread_id: None }` is `LocalUiOnly`
        // (`phone_policy.rs:75-79`); only forward when bound to a thread on the remote peer.
        if panel.remoteMachine != nil, rawThreadID == nil {
            return nil
        }
        var payload: [String: Any] = [:]
        if let cwd = pullRequestProjectTargets(environmentID: panel.logicalEnvironmentID, projectID: target.projectId).first?.cwd {
            payload["cwd"] = cwd
        }
        let raw = try await performPullRequestRPC(
            panel: panel,
            method: "forge_providers",
            payload: payload,
            threadID: rawThreadID
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let targetHost = (target.host ?? "github.com").lowercased()
        guard let matched = Self.extractForgeProviderAccount(from: root, targetHost: targetHost, allowFallbackFirst: true) else {
            return nil
        }
        let proj = frames.catalog.liveProjects(environmentID: panel.logicalEnvironmentID).first(where: { $0.id == target.projectId })
        return PullRequestRoutingOriginIdentity(
            provider: matched.provider,
            host: matched.host,
            accountId: matched.accountID,
            projectTitle: proj?.title,
            workspaceRoot: proj?.workspaceRoot
        )
    }

    public func loadPullRequestRoutingIdentity(environmentID: String, host: String) async throws -> PullRequestRoutingAccountIdentity? {
        let panel = try resolvePanelTransport(for: environmentID)
        // Threadless `forge_providers` with `machine` is `LocalUiOnly` (`phone_policy.rs:75-79`).
        if panel.remoteMachine != nil {
            return nil
        }
        let raw = try await performPullRequestRPC(panel: panel, method: "forge_providers", payload: [:])
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        guard let matched = Self.extractForgeProviderAccount(from: root, targetHost: host.lowercased(), allowFallbackFirst: false) else {
            return nil
        }
        return PullRequestRoutingAccountIdentity(
            provider: matched.provider,
            host: matched.host,
            accountId: matched.accountID
        )
    }

    /// Parses `CommandValue.forgeProviders: Vec<ForgeProviderStatus>` (`crates/goat2-contracts/src/forge.rs:634-715`).
    private static func extractForgeProviderAccount(
        from root: [String: Any],
        targetHost: String,
        allowFallbackFirst: Bool
    ) -> (provider: String, host: String, accountID: String)? {
        let providers: [[String: Any]] = (root["forgeProviders"] as? [[String: Any]])
            ?? ((root["forgeProviders"] as? [String: Any])?["providers"] as? [[String: Any]])
            ?? (root["providers"] as? [[String: Any]])
            ?? []
        var candidates: [(provider: String, host: String, accountID: String, active: Bool)] = []
        for entry in providers {
            let kind = (entry["kind"] as? String) ?? (entry["provider"] as? String) ?? "github"
            if let auth = entry["auth"] as? [String: Any] {
                if let accounts = auth["accounts"] as? [[String: Any]], !accounts.isEmpty {
                    for acct in accounts {
                        let authenticated = (acct["authenticated"] as? Bool) ?? true
                        guard authenticated,
                              let accountID = acct["account"] as? String, !accountID.isEmpty else { continue }
                        let host = (acct["host"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? "github.com"
                        let active = (acct["active"] as? Bool) ?? false
                        candidates.append((kind, host, accountID, active))
                    }
                } else if let accountID = auth["account"] as? String, !accountID.isEmpty {
                    let status = ((auth["status"] as? String) ?? "").lowercased()
                    if status.isEmpty || status == "authenticated" {
                        let host = (auth["host"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? "github.com"
                        candidates.append((kind, host, accountID, true))
                    }
                }
            } else if let accountID = (entry["accountId"] as? String) ?? (entry["login"] as? String), !accountID.isEmpty {
                let host = (entry["host"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? "github.com"
                candidates.append((kind, host, accountID, true))
            }
        }
        if let exactActive = candidates.first(where: { $0.host.lowercased() == targetHost && $0.active }) {
            return (exactActive.provider, exactActive.host, exactActive.accountID)
        }
        if let exact = candidates.first(where: { $0.host.lowercased() == targetHost }) {
            return (exact.provider, exact.host, exact.accountID)
        }
        if allowFallbackFirst, let first = candidates.first {
            return (first.provider, first.host, first.accountID)
        }
        return nil
    }

    public func reportPullRequestRoutedState(target: GoatPullRequestTarget, state: PrState, isDraft: Bool) async {
        _ = (target, state, isDraft)
    }

    // MARK: - PAR-13 Pull Request Diff File Contents (`pull_request_diff_file_contents`)

    public func loadPullRequestDiffFileContents(
        target: GoatPullRequestTarget,
        commit: String? = nil,
        changeType: PullRequestDiffChangeType,
        oldPath: String,
        newPath: String
    ) async throws -> PullRequestDiffFileContentsSnapshot {
        let trimmedOld = oldPath.trimmingCharacters(in: .whitespacesAndNewlines)
        let trimmedNew = newPath.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedOld.isEmpty, !trimmedNew.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "pull_request_diff_file_contents requires non-empty oldPath and newPath.")
        }
        let ctx = try prTargetContext(target)
        var payload: [String: Any] = [
            "cwd": ctx.cwd,
            "pullRequest": pullRequestWireTarget(target),
            "changeType": changeType.rawValue,
            "oldPath": trimmedOld,
            "newPath": trimmedNew,
        ]
        if let commit = commit?.trimmingCharacters(in: .whitespacesAndNewlines), !commit.isEmpty {
            payload["commit"] = commit
        }
        let raw = try await performPullRequestRPC(
            panel: ctx.panel,
            method: "pull_request_diff_file_contents",
            payload: payload,
            threadID: ctx.rawThreadID
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let contentsObj = (root["pullRequestDiffFileContents"] as? [String: Any]) ?? root
        return PullRequestDiffFileContentsSnapshot(
            oldContents: (contentsObj["oldContents"] as? String) ?? "",
            newContents: (contentsObj["newContents"] as? String) ?? ""
        )
    }
}

extension LiveGoatCoreClient: GoatGitAndWorkspaceOpsClientProtocol {}

extension CutoverGatedGoatCoreClient: GoatGitAndWorkspaceOpsClientProtocol {
    public func loadVcsCommits(threadID: String, runID: String?) async throws -> LocalGitCommitListSnapshot {
        try await gated("loading git commits") { underlying in
            guard let ops = underlying as? any GoatGitAndWorkspaceOpsClientProtocol else {
                throw GoatCoreError.coreBindingNotAttached(operation: "loadVcsCommits")
            }
            return try await ops.loadVcsCommits(threadID: threadID, runID: runID)
        }
    }

    public func writeWorkspaceFile(
        environmentID: String?,
        cwd: String,
        threadID: String,
        relativePath: String,
        contents: String,
        expectedVersion: String?,
        textFormat: WorkspaceFileTextFormat?
    ) async throws -> WorkspaceFileWrittenResult {
        try await gated("writing workspace file") { underlying in
            guard let ops = underlying as? any GoatGitAndWorkspaceOpsClientProtocol else {
                throw GoatCoreError.coreBindingNotAttached(operation: "writeWorkspaceFile")
            }
            return try await ops.writeWorkspaceFile(
                environmentID: environmentID,
                cwd: cwd,
                threadID: threadID,
                relativePath: relativePath,
                contents: contents,
                expectedVersion: expectedVersion,
                textFormat: textFormat
            )
        }
    }

    public func deleteGitBranch(
        environmentID: String?,
        cwd: String,
        branch: String,
        force: Bool?,
        threadID: String?
    ) async throws -> GitDeleteBranchOutcome {
        try await gated("deleting git branch") { underlying in
            guard let ops = underlying as? any GoatGitAndWorkspaceOpsClientProtocol else {
                throw GoatCoreError.coreBindingNotAttached(operation: "deleteGitBranch")
            }
            return try await ops.deleteGitBranch(
                environmentID: environmentID,
                cwd: cwd,
                branch: branch,
                force: force,
                threadID: threadID
            )
        }
    }

    public func preparePullRequestThread(
        environmentID: String?,
        cwd: String,
        reference: String,
        mode: GitPreparePullRequestMode,
        threadID: String?
    ) async throws -> GitPreparePullRequestThreadOutcome {
        try await gated("preparing pull request thread") { underlying in
            guard let ops = underlying as? any GoatGitAndWorkspaceOpsClientProtocol else {
                throw GoatCoreError.coreBindingNotAttached(operation: "preparePullRequestThread")
            }
            return try await ops.preparePullRequestThread(
                environmentID: environmentID,
                cwd: cwd,
                reference: reference,
                mode: mode,
                threadID: threadID
            )
        }
    }

    public func loadPullRequestDiffFileContents(
        target: GoatPullRequestTarget,
        commit: String?,
        changeType: PullRequestDiffChangeType,
        oldPath: String,
        newPath: String
    ) async throws -> PullRequestDiffFileContentsSnapshot {
        try await gated("loading pull request diff file contents") { underlying in
            guard let ops = underlying as? any GoatGitAndWorkspaceOpsClientProtocol else {
                throw GoatCoreError.coreBindingNotAttached(operation: "loadPullRequestDiffFileContents")
            }
            return try await ops.loadPullRequestDiffFileContents(
                target: target,
                commit: commit,
                changeType: changeType,
                oldPath: oldPath,
                newPath: newPath
            )
        }
    }

    public func refreshVcsUpstream(
        environmentID: String?,
        cwd: String,
        threadID: String?,
        includePR: Bool?,
        includeBranchChanges: Bool?
    ) async throws -> ThreadGitStatusSummary {
        try await gated("refreshing git upstream") { underlying in
            guard let ops = underlying as? any GoatGitAndWorkspaceOpsClientProtocol else {
                throw GoatCoreError.coreBindingNotAttached(operation: "refreshVcsUpstream")
            }
            return try await ops.refreshVcsUpstream(
                environmentID: environmentID,
                cwd: cwd,
                threadID: threadID,
                includePR: includePR,
                includeBranchChanges: includeBranchChanges
            )
        }
    }

    public func loadWorkspaceGitStatus(
        environmentID: String?,
        cwd: String,
        threadID: String?
    ) async throws -> WorkspaceGitStatusSnapshot {
        try await gated("loading workspace git status") { underlying in
            guard let ops = underlying as? any GoatGitAndWorkspaceOpsClientProtocol else {
                throw GoatCoreError.coreBindingNotAttached(operation: "loadWorkspaceGitStatus")
            }
            return try await ops.loadWorkspaceGitStatus(
                environmentID: environmentID,
                cwd: cwd,
                threadID: threadID
            )
        }
    }

    public func searchWorkspaceContents(
        environmentID: String?,
        cwd: String,
        query: String,
        limit: Int,
        caseSensitive: Bool,
        wholeWord: Bool,
        useRegex: Bool,
        threadID: String?
    ) async throws -> WorkspaceSearchContentsSnapshot {
        try await gated("searching workspace contents") { underlying in
            guard let ops = underlying as? any GoatGitAndWorkspaceOpsClientProtocol else {
                throw GoatCoreError.coreBindingNotAttached(operation: "searchWorkspaceContents")
            }
            return try await ops.searchWorkspaceContents(
                environmentID: environmentID,
                cwd: cwd,
                query: query,
                limit: limit,
                caseSensitive: caseSensitive,
                wholeWord: wholeWord,
                useRegex: useRegex,
                threadID: threadID
            )
        }
    }
}

extension DeferredLiveGoatCoreClient: GoatGitAndWorkspaceOpsClientProtocol {
    func loadVcsCommits(threadID: String, runID: String?) async throws -> LocalGitCommitListSnapshot {
        guard let ops = resolveForPenPairing() as? any GoatGitAndWorkspaceOpsClientProtocol else {
            throw GoatCoreError.coreBindingNotAttached(operation: "loadVcsCommits")
        }
        return try await ops.loadVcsCommits(threadID: threadID, runID: runID)
    }

    func writeWorkspaceFile(
        environmentID: String?,
        cwd: String,
        threadID: String,
        relativePath: String,
        contents: String,
        expectedVersion: String?,
        textFormat: WorkspaceFileTextFormat?
    ) async throws -> WorkspaceFileWrittenResult {
        guard let ops = resolveForPenPairing() as? any GoatGitAndWorkspaceOpsClientProtocol else {
            throw GoatCoreError.coreBindingNotAttached(operation: "writeWorkspaceFile")
        }
        return try await ops.writeWorkspaceFile(
            environmentID: environmentID,
            cwd: cwd,
            threadID: threadID,
            relativePath: relativePath,
            contents: contents,
            expectedVersion: expectedVersion,
            textFormat: textFormat
        )
    }

    func deleteGitBranch(
        environmentID: String?,
        cwd: String,
        branch: String,
        force: Bool?,
        threadID: String?
    ) async throws -> GitDeleteBranchOutcome {
        guard let ops = resolveForPenPairing() as? any GoatGitAndWorkspaceOpsClientProtocol else {
            throw GoatCoreError.coreBindingNotAttached(operation: "deleteGitBranch")
        }
        return try await ops.deleteGitBranch(
            environmentID: environmentID,
            cwd: cwd,
            branch: branch,
            force: force,
            threadID: threadID
        )
    }

    func preparePullRequestThread(
        environmentID: String?,
        cwd: String,
        reference: String,
        mode: GitPreparePullRequestMode,
        threadID: String?
    ) async throws -> GitPreparePullRequestThreadOutcome {
        guard let ops = resolveForPenPairing() as? any GoatGitAndWorkspaceOpsClientProtocol else {
            throw GoatCoreError.coreBindingNotAttached(operation: "preparePullRequestThread")
        }
        return try await ops.preparePullRequestThread(
            environmentID: environmentID,
            cwd: cwd,
            reference: reference,
            mode: mode,
            threadID: threadID
        )
    }

    func loadPullRequestDiffFileContents(
        target: GoatPullRequestTarget,
        commit: String?,
        changeType: PullRequestDiffChangeType,
        oldPath: String,
        newPath: String
    ) async throws -> PullRequestDiffFileContentsSnapshot {
        guard let ops = resolveForPenPairing() as? any GoatGitAndWorkspaceOpsClientProtocol else {
            throw GoatCoreError.coreBindingNotAttached(operation: "loadPullRequestDiffFileContents")
        }
        return try await ops.loadPullRequestDiffFileContents(
            target: target,
            commit: commit,
            changeType: changeType,
            oldPath: oldPath,
            newPath: newPath
        )
    }

    func refreshVcsUpstream(
        environmentID: String?,
        cwd: String,
        threadID: String?,
        includePR: Bool?,
        includeBranchChanges: Bool?
    ) async throws -> ThreadGitStatusSummary {
        guard let ops = resolveForPenPairing() as? any GoatGitAndWorkspaceOpsClientProtocol else {
            throw GoatCoreError.coreBindingNotAttached(operation: "refreshVcsUpstream")
        }
        return try await ops.refreshVcsUpstream(
            environmentID: environmentID,
            cwd: cwd,
            threadID: threadID,
            includePR: includePR,
            includeBranchChanges: includeBranchChanges
        )
    }

    func loadWorkspaceGitStatus(
        environmentID: String?,
        cwd: String,
        threadID: String?
    ) async throws -> WorkspaceGitStatusSnapshot {
        guard let ops = resolveForPenPairing() as? any GoatGitAndWorkspaceOpsClientProtocol else {
            throw GoatCoreError.coreBindingNotAttached(operation: "loadWorkspaceGitStatus")
        }
        return try await ops.loadWorkspaceGitStatus(
            environmentID: environmentID,
            cwd: cwd,
            threadID: threadID
        )
    }

    func searchWorkspaceContents(
        environmentID: String?,
        cwd: String,
        query: String,
        limit: Int,
        caseSensitive: Bool,
        wholeWord: Bool,
        useRegex: Bool,
        threadID: String?
    ) async throws -> WorkspaceSearchContentsSnapshot {
        guard let ops = resolveForPenPairing() as? any GoatGitAndWorkspaceOpsClientProtocol else {
            throw GoatCoreError.coreBindingNotAttached(operation: "searchWorkspaceContents")
        }
        return try await ops.searchWorkspaceContents(
            environmentID: environmentID,
            cwd: cwd,
            query: query,
            limit: limit,
            caseSensitive: caseSensitive,
            wholeWord: wholeWord,
            useRegex: useRegex,
            threadID: threadID
        )
    }
}
