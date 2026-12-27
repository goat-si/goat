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

    static func wireMergeMethod(_ method: PrMergeMethod) -> String {
        switch method {
        case .merge: return "merge"
        case .squash: return "squash"
        case .rebase: return "rebase"
        case .fastForward: return "fast-forward"
        }
    }

    static func wireReviewPosition(_ position: ReviewPosition) -> [String: Any] {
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

    func prTargetContext(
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

    /// For a write the host first asks the forge what is allowed and then writes (pr_writes.rs in goat2-host-forge). A shorter limit here
    /// reports a failure for a comment that is then posted, and the next try posts it twice. This covers two requests of 30 seconds. The
    /// host lets one GitHub call take up to 120 seconds with its retries, so a very slow GitHub can still end after this limit.
    static let forgeWriteTimeoutMs: UInt64 = 75_000
    private static let forgeWriteMethods: Set<String> = [
        "pull_request_run_action", "pull_request_update", "pull_request_comment", "pull_request_update_comment",
        "pull_request_submit_review", "pull_request_reply_thread", "pull_request_set_thread_resolution", "pull_request_set_reaction",
        "pull_request_set_file_viewed", "pull_request_request_reviewers", "pull_request_set_milestone", "pull_request_set_assignees",
        "pull_request_set_labels", "issue_write",
    ]

    func performPullRequestRPC(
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
            clientRequestID: UUID().uuidString,
            timeoutMs: Self.forgeWriteMethods.contains(method) ? Self.forgeWriteTimeoutMs : Self.defaultRpcTimeoutMs
        )
    }

    /// Rust phone policy (`crates/goat2-host-ws/src/ws/phone_policy.rs:420-445`) enforces
    /// `"source-control:write"` for all pull request mutations.
    func scopeCanWritePullRequests(transportEnvironmentID: String) -> Bool {
        let scopes = frames.botSettings.snapshot(for: transportEnvironmentID).scopes
        return scopes.map { $0.contains("source-control:write") } ?? false
    }

    /// Rust phone policy (`crates/goat2-host-ws/src/ws/phone_policy.rs:367`) enforces
    /// `"orchestration:operate"` for `WatchThreadPullRequest`.
    func scopeCanWatchPullRequests(transportEnvironmentID: String) -> Bool {
        let scopes = frames.botSettings.snapshot(for: transportEnvironmentID).scopes
        return scopes.map { $0.contains("orchestration:operate") } ?? false
    }

    func resolvedEnvironmentLabel(for panel: PanelTransportContext) -> String {
        if let remote = panel.remoteMachine {
            return remote.name
        }
        return lock.withLock { pairedMachines[panel.logicalEnvironmentID]?.displayName }
            ?? frames.hostLabel(for: panel.logicalEnvironmentID)
            ?? panel.logicalEnvironmentID
    }

    /// Runs `work` over `items` with at most `maxConcurrent` concurrent tasks, preserving order.
    static func runBounded<Item: Sendable, Result: Sendable>(
        _ items: [Item],
        maxConcurrent: Int = 4,
        _ work: @escaping @Sendable (Item) async -> Result
    ) async -> [Result] {
        guard !items.isEmpty else { return [] }
        var indexed: [(Int, Result)] = []
        indexed.reserveCapacity(items.count)
        await withTaskGroup(of: (Int, Result).self) { group in
            var next = 0
            func enqueue() {
                guard next < items.count else { return }
                let i = next; next += 1
                group.addTask { (i, await work(items[i])) }
            }
            for _ in 0..<min(maxConcurrent, items.count) { enqueue() }
            for await pair in group { indexed.append(pair); enqueue() }
        }
        return indexed.sorted { $0.0 < $1.0 }.map(\.1)
    }

    /// Throwing variant of `runBounded` for fan-out write/invalidation RPCs.
    static func runBoundedThrowing<Item: Sendable>(
        _ items: [Item],
        maxConcurrent: Int = 4,
        _ work: @escaping @Sendable (Item) async throws -> Void
    ) async throws {
        guard !items.isEmpty else { return }
        try await withThrowingTaskGroup(of: Void.self) { group in
            var next = 0
            func enqueue() {
                guard next < items.count else { return }
                let item = items[next]; next += 1
                group.addTask { try await work(item) }
            }
            for _ in 0..<min(maxConcurrent, items.count) { enqueue() }
            for try await _ in group { enqueue() }
        }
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
                projectOptions.append(
                    PullRequestProjectOption(
                        environmentId: id,
                        projectId: proj.id,
                        name: proj.title,
                        repositoryCanonicalKey: proj.repositoryIdentity
                    )
                )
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
            let onlineEnvs = state.order.filter { envID in
                let st = state.statuses[envID] ?? .offline
                return st == .online || st == .degraded
            }
            targetEnvs = onlineEnvs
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

        if targetEnvs.isEmpty && !state.order.isEmpty {
            if request.cursor?.isEmpty == false { throw GoatCoreError.rpcFailure(message: ForgeText.listOffline.string()) }
            return PullRequestListPage(
                items: [],
                nextCursor: nil,
                environments: envOptions,
                projects: projectOptions,
                labelFacets: [],
                authorFacets: [],
                errors: [],
                hasProviders: true
            )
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

        let requestCursor = request.cursor.flatMap { $0.isEmpty ? nil : $0 }
        let projectCursors = PullRequestProjectCursors(raw: requestCursor)
        let isSingleProjectQuery = queryPlans.count == 1 && projectCursors == nil
        let reachable = Set(queryPlans.map(\.panel.logicalEnvironmentID))
        if requestCursor != nil {
            // The first page already said which computers cannot be listed.
            errors = []
        }
        if let projectCursors {
            queryPlans = queryPlans.filter {
                projectCursors[PullRequestProjectCursors.key(environmentID: $0.panel.logicalEnvironmentID, projectID: $0.projectID)] != nil
            }
        }
        struct PlanOutcome: Sendable {
            let key: String
            let items: [PullRequestListEntry]
            let nextCursor: String?
            let error: String?
        }
        let planOutcomes: [PlanOutcome] = await Self.runBounded(queryPlans) { [weak self] plan in
            let key = PullRequestProjectCursors.key(environmentID: plan.panel.logicalEnvironmentID, projectID: plan.projectID)
            guard let self else { return PlanOutcome(key: key, items: [], nextCursor: nil, error: nil) }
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
            if let cursor = projectCursors?[key] ?? (isSingleProjectQuery ? requestCursor : nil),
               let cursorObj = LiveGoatCoreClientProjections.parseJSONObject(cursor) {
                payload["cursor"] = cursorObj
            }
            do {
                let raw = try await self.performPullRequestRPC(panel: plan.panel, method: "pull_request_list", payload: payload)
                let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
                let parsed = Self.parsePullRequestListResponse(
                    root, environmentID: plan.panel.logicalEnvironmentID,
                    environmentLabel: self.resolvedEnvironmentLabel(for: plan.panel),
                    defaultProjectID: plan.projectID, defaultProjectName: plan.projectName
                )
                return PlanOutcome(key: key, items: parsed.items, nextCursor: parsed.nextCursor, error: nil)
            } catch {
                return PlanOutcome(key: key, items: [], nextCursor: nil, error: error.localizedDescription)
            }
        }

        var items: [PullRequestListEntry] = []
        var seenEntryIDs = Set<String>()
        if requestCursor != nil, !planOutcomes.isEmpty, planOutcomes.allSatisfy({ $0.error != nil }) {
            throw GoatCoreError.rpcFailure(message: planOutcomes.compactMap(\.error).first ?? "")
        }
        // A computer that went offline since the last page continues from the same place later.
        var nextCursors = projectCursors?.outside(environmentIDs: reachable) ?? PullRequestProjectCursors()
        if planOutcomes.isEmpty, !nextCursors.byProject.isEmpty {
            throw GoatCoreError.rpcFailure(message: ForgeText.listOffline.string())
        }
        for outcome in planOutcomes {
            if let err = outcome.error {
                errors.append(err)
                // Load more asks this project again from the same place.
                nextCursors[outcome.key] = projectCursors?[outcome.key]
                continue
            }
            for item in outcome.items where seenEntryIDs.insert(item.id).inserted {
                items.append(item)
            }
            nextCursors[outcome.key] = outcome.nextCursor
        }
        let nextCursor = isSingleProjectQuery ? nextCursors.byProject.values.first : nextCursors.encoded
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
        let fetched = await Self.runBounded(missingRefs) { [weak self] ref -> (String, PullRequestDiffCounts?) in
            guard let self else { return (ref.key, nil) }
            let target = GoatPullRequestTarget(
                environmentId: panel.logicalEnvironmentID, projectId: ref.projectId,
                repository: ref.repository, number: ref.number, host: ref.host
            )
            guard let detail = try? await self.loadPullRequestDetailV2(target: target) else { return (ref.key, nil) }
            return (ref.key, PullRequestDiffCounts(
                additions: detail.entry.additions, deletions: detail.entry.deletions, changedFiles: detail.entry.changedFiles
            ))
        }
        for (key, diffCounts) in fetched {
            guard let diffCounts else { continue }
            counts[key] = diffCounts
            lock.withLock {
                if cachedPRStatsByKey.count > 128 { cachedPRStatsByKey.removeAll() }
                cachedPRStatsByKey["\(panel.logicalEnvironmentID)::\(key)"] = (fetchedAt: Date(), counts: diffCounts)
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
            let projectTargets = pullRequestProjectTargets(environmentID: panel.logicalEnvironmentID, projectID: nil)
            try await Self.runBoundedThrowing(projectTargets) { [weak self] proj in
                guard let self else { return }
                _ = try await self.performPullRequestRPC(
                    panel: panel,
                    method: "pull_request_list",
                    payload: ["cwd": proj.cwd, "state": "open", "involvement": "all", "limit": 1, "refresh": true]
                )
            }
        }
    }

    public func searchPullRequestFilterOptions(
        request: PullRequestFilterOptionsRequest
    ) async throws -> PullRequestFilterOptionsResult {
        let (order, statuses) = lock.withLock { (machineOrder, connectionStatusByEnv) }
        let preferredEnv = PullRequestEnvironmentFallback.firstOnlineEnvironmentID(
            candidates: request.environmentIds,
            statuses: statuses,
            fallbackOrder: order
        )
        let envID = try resolveEnvironmentID(explicit: preferredEnv)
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
}

extension LiveGoatCoreClient: PullRequestEnvironmentCatalogProviding {
    public func cachedPullRequestEnvironmentsAndProjects() -> (
        environments: [PullRequestEnvironmentOption],
        projects: [PullRequestProjectOption]
    )? {
        let state: (
            order: [String],
            records: [String: PersistedPairedMachineRecord],
            statuses: [String: MachineConnectionStatus]
        ) = lock.withLock {
            (machineOrder, pairedMachines, connectionStatusByEnv)
        }
        guard !state.order.isEmpty else { return nil }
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
                projectOptions.append(
                    PullRequestProjectOption(
                        environmentId: id,
                        projectId: proj.id,
                        name: proj.title,
                        repositoryCanonicalKey: proj.repositoryIdentity
                    )
                )
            }
        }
        return (environments: envOptions, projects: projectOptions)
    }
}

extension CutoverGatedGoatCoreClient: PullRequestEnvironmentCatalogProviding {
    public func cachedPullRequestEnvironmentsAndProjects() -> (
        environments: [PullRequestEnvironmentOption],
        projects: [PullRequestProjectOption]
    )? {
        guard cutoverGate.allowsClientStartupSync else { return nil }
        return (underlying as? any PullRequestEnvironmentCatalogProviding)?.cachedPullRequestEnvironmentsAndProjects()
    }
}

extension DeferredLiveGoatCoreClient: PullRequestEnvironmentCatalogProviding {
    public func cachedPullRequestEnvironmentsAndProjects() -> (
        environments: [PullRequestEnvironmentOption],
        projects: [PullRequestProjectOption]
    )? {
        (resolvedClientIfReady() as? any PullRequestEnvironmentCatalogProviding)?.cachedPullRequestEnvironmentsAndProjects()
    }
}
