import Foundation

/// Build 18 P0 transport bindings (strictly inside `Sources/Features/Bots/`):
/// 1. `B18-BOT-01` (#6860): Fleet Hub target resolution & CreateBot forwarding / fail-closed guard.
/// 2. `B18-BOT-02`: `list_bot_proposals` & `resolve_bot_proposal` canonical RPCs.
/// 3. Real Bot Files: `list_bot_artifacts` / `read_bot_artifact` with real `artifact_list` + `artifact_get`
///    `rawBytes` hydration and `artifact_read_text` previews on GOAT 2 Rust hosts (never hardcoded `sizeBytes: 0`).
extension LiveGoatCoreClient {
    // MARK: - 1. #6860 Fleet Hub Target Resolution for Bots

    public func goatBotCreationHubTarget(
        machines: [MachineSummary],
        primaryMachineID: String?
    ) -> BotHubTargetSnapshot {
        let state = botSettingsMachineSnapshot()
        var candidates: [BotHubTargetCandidate] = []
        var seenEnvs: Set<String> = []
        var poolReadings: [String: BotPoolReading] = [:]

        let summaryByID = Dictionary(machines.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        let orderedEnvIDs = state.order + machines.map(\.id).filter { !state.order.contains($0) }

        for envID in orderedEnvIDs where seenEnvs.insert(envID).inserted {
            let record = state.records[envID]
            let summary = summaryByID[envID]
            let isOnline = (state.statuses[envID] == .online) || (summary?.status.countsAsOnline == true)
            let name = summary?.name ?? botSettingsDisplayName(for: envID, record: record)
            let localNode = frames.catalog.localNodeID(forTransport: envID) ?? record?.nodeID ?? envID
            let isRemote = HostScopedThreadID.parse(envID) != nil || envID.hasPrefix("remote::")
            candidates.append(BotHubTargetCandidate(
                environmentID: envID,
                nodeID: localNode,
                name: name,
                available: isOnline,
                isRemoteRelay: isRemote
            ))

            if !isRemote {
                let envSnap = frames.botSettings.snapshot(for: envID)
                if let ownerNodeID = envSnap.poolOwner?.nodeID ?? frames.catalog.poolOwner(for: envID)?.nodeID {
                    poolReadings[envID] = .ready(ownerNodeID: ownerNodeID)
                } else if envSnap.poolMembershipObserved {
                    // P1-1: Auto-Hub host reported `poolOwner` (e.g. `phase: "waiting"` / `"recovering"`) or `poolMain`
                    // without a ready owner -> NEVER misclassify as `.standalone`.
                    poolReadings[envID] = .waiting
                } else if envSnap.poolBrainSupported {
                    if let primary = envSnap.poolBrainPrimaryNodeID ?? envSnap.poolBrainPrimarySetNodeID {
                        poolReadings[envID] = .ready(ownerNodeID: primary)
                    } else {
                        poolReadings[envID] = .standalone
                    }
                } else if envSnap.hostStatusReceived {
                    poolReadings[envID] = .standalone
                }
            }
        }

        // Also include known remote fleet peers so unpaired Hubs resolve by human name instead of raw nodeId.
        for envID in state.order {
            let peers = frames.botSettings.snapshot(for: envID).fleetPeers
            for peer in peers where seenEnvs.insert("remote::\(envID)::\(peer.nodeID)").inserted {
                if !candidates.contains(where: { !$0.isRemoteRelay && ($0.nodeID == peer.nodeID || $0.environmentID == peer.nodeID) }) {
                    candidates.append(BotHubTargetCandidate(
                        environmentID: "remote::\(envID)::\(peer.nodeID)",
                        nodeID: peer.nodeID,
                        name: peer.name,
                        available: peer.isOnline,
                        isRemoteRelay: true
                    ))
                }
            }
        }

        let effectivePrimary = primaryMachineID ?? state.activeID
        let target = BotHubTargetResolver.resolve(
            primaryEnvironmentID: effectivePrimary,
            candidates: candidates,
            poolReadings: poolReadings
        )

        let hubEnvID = target.directEnvironmentID
        let hubName: String? = switch target {
        case .direct(_, let name, let isHub) where isHub: name
        case .offline(let name), .unpaired(let name): name
        default: nil
        }

        let allowedMachines: [NewBotSheetModel.MachineChoice] = candidates.compactMap { candidate in
            guard candidate.available,
                  !candidate.isRemoteRelay,
                  BotHubTargetResolver.localBotCommandsAllowed(
                      environmentID: candidate.environmentID,
                      candidates: candidates,
                      poolReadings: poolReadings
                  ) else {
                return nil
            }
            let isHub = (candidate.environmentID == hubEnvID && target.isHubTarget)
            return NewBotSheetModel.MachineChoice(id: candidate.environmentID, name: candidate.name, isHub: isHub)
        }

        return BotHubTargetSnapshot(
            target: target,
            allowedMachines: allowedMachines,
            hubEnvironmentID: hubEnvID,
            hubName: hubName
        )
    }

    /// Enforces #6860 / #6827 Auto-Hub targeting on `createBotProfile`:
    /// if `requestedMachineID` is a pooled secondary host, automatically targets the directly paired
    /// online Fleet Hub, or fails closed with an actionable message if the Hub is waiting/offline/unpaired.
    func resolveCreateBotHubEnvironmentID(requestedMachineID: String) throws -> String {
        let state = botSettingsMachineSnapshot()
        let machines: [MachineSummary] = state.order.compactMap { envID -> MachineSummary? in
            guard let rec = state.records[envID] else { return nil }
            let status = state.statuses[envID] ?? .offline
            return MachineSummary(
                id: envID,
                name: botSettingsDisplayName(for: envID, record: rec),
                transportLabel: "Pen Relay",
                status: status,
                activeThreadCount: 0
            )
        }
        let snapshot = goatBotCreationHubTarget(machines: machines, primaryMachineID: requestedMachineID)
        switch snapshot.target {
        case .standalone:
            return requestedMachineID
        case .direct(let hubEnvID, _, _):
            return hubEnvID
        case .waiting:
            throw GoatCoreError.rpcFailure(message: BotHubCreationTarget.waiting.blockNotice() ?? "Finding your default machine…")
        case .offline(let name):
            throw GoatCoreError.rpcFailure(message: BotHubCreationTarget.offline(name: name).blockNotice() ?? "\(name) is offline.")
        case .unpaired(let name):
            throw GoatCoreError.rpcFailure(
                message: BotHubCreationTarget.unpaired(name: name).blockNotice()
                    ?? "Bots on \(name) are created from a computer, or pair this phone with it."
            )
        }
    }

    // MARK: - 2. Bot Chat Proposals (`list_bot_proposals` & `resolve_bot_proposal`)

    private func proposalEnvironmentID(for botID: String) throws -> String {
        let target = try confirmedBotTarget(botID, thread: nil)
        let state = botSettingsMachineSnapshot()
        // `ListBotProposals` / `ResolveBotProposal` are 1-hop frames with no `machine` field; prefer
        // a directly paired online connection to `target.botEnvironmentID` when available.
        if state.records[target.botEnvironmentID] != nil, state.statuses[target.botEnvironmentID] == .online {
            return target.botEnvironmentID
        }
        if target.remoteMachine != nil {
            let label = botSettingsDisplayName(for: target.botEnvironmentID, record: state.records[target.botEnvironmentID])
            throw GoatCoreError.rpcFailure(message: "Pair directly with \(label) to review bot proposals.")
        }
        return target.transportEnvironmentID
    }

    public func goatBotListProposals(botID: String) async throws -> [GoatBotProposal] {
        let envID = try proposalEnvironmentID(for: botID)
        let envSnap = frames.botSettings.snapshot(for: envID)
        guard envSnap.botProposals else { return [] }
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "list_bot_proposals",
            paramsJSON: "{}",
            clientRequestID: UUID().uuidString,
            timeoutMs: 10_000
        )
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(raw) else { return [] }
        return GoatBotProposalProjection.parseList(fromRoot: root)
    }

    public func goatBotResolveProposal(
        botID: String,
        proposalID: String,
        accept: Bool
    ) async throws -> GoatBotProposalResolution {
        let trimmedID = proposalID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedID.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Invalid proposal ID.")
        }
        let envID = try proposalEnvironmentID(for: botID)
        _ = try requireOperableBotSettingsEnvironment(
            envID,
            message: "Permission required to resolve a bot proposal."
        )
        let params: [String: Any] = [
            "proposalId": trimmedID,
            "accept": accept,
        ]
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "resolve_bot_proposal",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw)
        var createdBotID: String?
        if let botObj = root?["bot"] as? [String: Any] {
            frames.botSettings.upsertBotProfileObject(environmentID: envID, botObject: botObj)
            createdBotID = LiveGoatCoreClientBotSettingsStore.nonEmpty(botObj["botId"])
            notifyWorkspaceChanged()
        } else if let rawBotID = LiveGoatCoreClientBotSettingsStore.nonEmpty(root?["botId"]) {
            createdBotID = rawBotID
        }
        return GoatBotProposalResolution(
            proposalID: trimmedID,
            status: accept ? .accepted : .dismissed,
            createdBotID: createdBotID
        )
    }

    // MARK: - 3. Real Bot Files (`list_bot_artifacts` + hydrated `artifact_list`/`artifact_get`)

    public func goatBotListFiles(botID: String) async throws -> GoatBotFilesListing {
        let target = try confirmedBotTarget(botID, thread: nil)
        let state = botSettingsMachineSnapshot()
        let envID: String
        if state.records[target.botEnvironmentID] != nil, state.statuses[target.botEnvironmentID] == .online {
            envID = target.botEnvironmentID
        } else if target.remoteMachine != nil {
            let label = botSettingsDisplayName(for: target.botEnvironmentID, record: state.records[target.botEnvironmentID])
            return GoatBotFilesListing(files: [], truncated: false, supported: false, machineLabel: label)
        } else {
            envID = target.transportEnvironmentID
        }
        _ = try requireConnectedBotSettingsEnvironment(envID)
        let machineLabel = botSettingsDisplayName(for: envID, record: state.records[envID])

        // 1. Try canonical `list_bot_artifacts` first (real bot workspace folder listing).
        do {
            let raw = try await performCanonicalRPC(
                environmentID: envID,
                method: "list_bot_artifacts",
                paramsJSON: "{}",
                clientRequestID: UUID().uuidString,
                timeoutMs: 12_000
            )
            if let root = LiveGoatCoreClientProjections.parseJSONObject(raw),
               let parsed = Self.parseDirectBotArtifactsListing(root, machineLabel: machineLabel) {
                return parsed
            }
        } catch is CancellationError {
            throw CancellationError()
        } catch {
            if !Self.isUnsupportedBotArtifactsError(error) {
                throw error
            }
        }

        // 2. Fallback for GOAT 2 Rust hosts serving the durable artifact store (`artifact_list` + `artifact_get`):
        //    hydrates REAL `rawBytes` from `ArtifactVersionRecord` (bounded concurrency, NEVER hardcoded 0).
        return try await listHydratedArtifactFiles(environmentID: envID, machineLabel: machineLabel)
    }

    public func goatBotReadFilePreview(
        botID: String,
        file: GoatBotArtifactFile
    ) async throws -> GoatBotFilePreview {
        let target = try confirmedBotTarget(botID, thread: nil)
        let state = botSettingsMachineSnapshot()
        // P1-2: Fail closed on remote relay or when the bot's owning host is not directly online
        // (never send 1-hop `artifact_read_text` / `read_bot_artifact` to a secondary transport host).
        guard target.remoteMachine == nil,
              state.records[target.botEnvironmentID] != nil,
              state.statuses[target.botEnvironmentID] == .online else {
            let label = botSettingsDisplayName(for: target.botEnvironmentID, record: state.records[target.botEnvironmentID])
            throw GoatCoreError.rpcFailure(message: "Pair directly with \(label) to preview bot files.")
        }
        let envID = target.botEnvironmentID
        _ = try requireConnectedBotSettingsEnvironment(envID)

        if let artifactID = file.artifactID, !artifactID.isEmpty {
            let version = max(1, file.latestVersion ?? 1)
            let raw = try await performCanonicalRPC(
                environmentID: envID,
                method: "artifact_read_text",
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["artifactId": artifactID, "version": version]),
                clientRequestID: UUID().uuidString,
                timeoutMs: 15_000
            )
            guard let root = LiveGoatCoreClientProjections.parseJSONObject(raw),
                  let textObj = root["artifactText"] as? [String: Any],
                  let text = textObj["text"] as? String else {
                return .unavailable(BotL10n.chatPreviewUnavailable(GoatL10n.activeLocale))
            }
            let maxChars = 64_000
            if text.count > maxChars {
                return .text(String(text.prefix(maxChars)), truncated: true)
            }
            return .text(text, truncated: false)
        }

        guard Self.isSafeBotArtifactRelativePath(file.relativePath) else {
            throw GoatCoreError.rpcFailure(message: "Invalid bot file path.")
        }
        let params: [String: Any] = [
            "relativePath": file.relativePath,
            "offset": 0,
            "limit": 65_536,
        ]
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "read_bot_artifact",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: UUID().uuidString,
            timeoutMs: 15_000
        )
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(raw) else {
            return .unavailable(BotL10n.chatPreviewUnavailable(GoatL10n.activeLocale))
        }
        return Self.parseBotArtifactReadPreview(root, file: file)
    }

    private func listHydratedArtifactFiles(
        environmentID: String,
        machineLabel: String
    ) async throws -> GoatBotFilesListing {
        let raw: String?
        do {
            raw = try await performCanonicalRPC(
                environmentID: environmentID,
                method: "artifact_list",
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["limit": 100]),
                clientRequestID: UUID().uuidString,
                timeoutMs: 12_000
            )
        } catch is CancellationError {
            throw CancellationError()
        } catch {
            if Self.isUnsupportedBotArtifactsError(error) {
                return GoatBotFilesListing(files: [], truncated: false, supported: false, machineLabel: machineLabel)
            }
            throw error
        }

        guard let root = LiveGoatCoreClientProjections.parseJSONObject(raw),
              let listObj = root["artifactList"] as? [String: Any],
              let rawArtifacts = listObj["artifacts"] as? [[String: Any]] else {
            return GoatBotFilesListing(files: [], truncated: false, supported: true, machineLabel: machineLabel)
        }
        let nextCursor = (listObj["nextCursor"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let truncated = !nextCursor.isEmpty

        struct ArtifactListStub: Sendable {
            let artifactID: String
            let title: String
            let kind: String
            let latestVersion: Int
            let updatedAt: Date
        }

        let stubs: [ArtifactListStub] = rawArtifacts.compactMap { entry in
            guard let id = LiveGoatCoreClientBotSettingsStore.nonEmpty(entry["artifactId"]),
                  let kind = LiveGoatCoreClientBotSettingsStore.nonEmpty(entry["kind"]) else { return nil }
            let title = (entry["title"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            let latestVersion = (entry["latestVersion"] as? Int)
                ?? (entry["latestVersion"] as? NSNumber)?.intValue
                ?? 1
            let updatedMs = (entry["updatedAtMs"] as? Double)
                ?? (entry["updatedAtMs"] as? NSNumber)?.doubleValue
                ?? 0
            return ArtifactListStub(
                artifactID: id,
                title: title,
                kind: kind,
                latestVersion: max(1, latestVersion),
                updatedAt: Date(timeIntervalSince1970: updatedMs / 1000.0)
            )
        }

        // Hydrate real `rawBytes` from `artifact_get` with bounded concurrency (max 4, cap first 40 newest).
        let sortedStubs = stubs.sorted { $0.updatedAt > $1.updatedAt }
        let hydrateTargets = Array(sortedStubs.prefix(40))
        var rawBytesByArtifactID: [String: Int64] = [:]

        if !hydrateTargets.isEmpty {
            await withTaskGroup(of: (String, Int64)?.self) { group in
                var index = 0
                let maxConcurrency = 4
                func enqueue() {
                    guard index < hydrateTargets.count else { return }
                    let stub = hydrateTargets[index]
                    index += 1
                    group.addTask { [weak self] in
                        guard let self else { return nil }
                        guard let detailRaw = try? await self.performCanonicalRPC(
                            environmentID: environmentID,
                            method: "artifact_get",
                            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["artifactId": stub.artifactID]),
                            clientRequestID: UUID().uuidString,
                            timeoutMs: 8_000
                        ),
                        let detailRoot = LiveGoatCoreClientProjections.parseJSONObject(detailRaw),
                        let detailObj = detailRoot["artifactDetail"] as? [String: Any],
                        let versions = detailObj["versions"] as? [[String: Any]] else {
                            return nil
                        }
                        let matched = versions.first(where: {
                            ((($0["version"] as? Int) ?? ($0["version"] as? NSNumber)?.intValue) == stub.latestVersion)
                        }) ?? versions.last
                        if let rawBytes = (matched?["rawBytes"] as? Int64)
                            ?? (matched?["rawBytes"] as? Int).map(Int64.init)
                            ?? (matched?["rawBytes"] as? NSNumber)?.int64Value {
                            return (stub.artifactID, max(0, rawBytes))
                        }
                        return nil
                    }
                }
                for _ in 0..<min(maxConcurrency, hydrateTargets.count) { enqueue() }
                while let pair = await group.next() {
                    if let (id, bytes) = pair { rawBytesByArtifactID[id] = bytes }
                    enqueue()
                }
            }
        }

        let files: [GoatBotArtifactFile] = sortedStubs.map { stub in
            let ext = GoatBotFilesFormatting.defaultExtension(forArtifactKind: stub.kind)
            let rawBase = stub.title.isEmpty ? stub.artifactID : stub.title
            // P2-4: sanitize `/` and `\` in artifact titles so `fileName` never splits/truncates the title.
            let baseName = rawBase
                .replacingOccurrences(of: "/", with: "-")
                .replacingOccurrences(of: "\\", with: "-")
            let hasExt = !(baseName as NSString).pathExtension.isEmpty
            let fileName = (hasExt || ext.isEmpty) ? baseName : "\(baseName).\(ext)"
            let path = "\(stub.kind)/\(fileName)"
            return GoatBotArtifactFile(
                relativePath: path,
                // P1-3: nil when not hydrated (items > 40 or failed artifact_get) instead of fake `0 B`.
                sizeBytes: rawBytesByArtifactID[stub.artifactID],
                modifiedAt: stub.updatedAt,
                mimeType: GoatBotFilesFormatting.defaultMimeType(forArtifactKind: stub.kind),
                artifactID: stub.artifactID,
                artifactKind: stub.kind,
                latestVersion: stub.latestVersion
            )
        }
        return GoatBotFilesListing(files: files, truncated: truncated, supported: true, machineLabel: machineLabel)
    }

    private static func parseDirectBotArtifactsListing(
        _ root: [String: Any],
        machineLabel: String
    ) -> GoatBotFilesListing? {
        let container = (root["botArtifacts"] as? [String: Any]) ?? root
        guard let rawItems = (container["artifacts"] as? [[String: Any]])
            ?? (container["files"] as? [[String: Any]]) else {
            return nil
        }
        let truncated = (container["truncated"] as? Bool) ?? false
        let files: [GoatBotArtifactFile] = rawItems.compactMap { entry in
            guard let relativePath = LiveGoatCoreClientBotSettingsStore.nonEmpty(entry["relativePath"])
                ?? LiveGoatCoreClientBotSettingsStore.nonEmpty(entry["path"]) else {
                return nil
            }
            let size: Int64? = (entry["size"] as? Int64)
                ?? (entry["sizeBytes"] as? Int64)
                ?? (entry["size"] as? Int).map(Int64.init)
                ?? (entry["sizeBytes"] as? Int).map(Int64.init)
                ?? (entry["size"] as? NSNumber)?.int64Value
                ?? (entry["sizeBytes"] as? NSNumber)?.int64Value
            let modifiedAt: Date = {
                if let str = entry["modifiedAt"] as? String ?? entry["updatedAt"] as? String,
                   let parsed = RFC3339FastParser.parseDate(str)
                    ?? (try? Date(str, strategy: Date.ISO8601FormatStyle(includingFractionalSeconds: true)))
                    ?? (try? Date(str, strategy: .iso8601)) {
                    return parsed
                }
                if let ms = (entry["modifiedAtMs"] as? Double) ?? (entry["updatedAtMs"] as? Double) {
                    return Date(timeIntervalSince1970: ms / 1000.0)
                }
                return Date(timeIntervalSince1970: 0)
            }()
            return GoatBotArtifactFile(
                relativePath: relativePath,
                sizeBytes: size.map { max(0, $0) },
                modifiedAt: modifiedAt,
                mimeType: LiveGoatCoreClientBotSettingsStore.nonEmpty(entry["mimeType"]),
                artifactID: LiveGoatCoreClientBotSettingsStore.nonEmpty(entry["artifactId"]),
                artifactKind: LiveGoatCoreClientBotSettingsStore.nonEmpty(entry["kind"]),
                latestVersion: (entry["latestVersion"] as? Int) ?? (entry["latestVersion"] as? NSNumber)?.intValue
            )
        }.sorted { $0.modifiedAt > $1.modifiedAt }
        return GoatBotFilesListing(files: files, truncated: truncated, supported: true, machineLabel: machineLabel)
    }

    private static func parseBotArtifactReadPreview(
        _ root: [String: Any],
        file: GoatBotArtifactFile
    ) -> GoatBotFilePreview {
        let status = (root["status"] as? String)?.lowercased() ?? "chunk"
        if status == "too_large" {
            let sizeDetail = file.sizeLabel.map { " (\($0))" } ?? ""
            return .unavailable(BotL10n.chatPreviewTooLarge(sizeDetail, GoatL10n.activeLocale))
        }
        if status == "not_found" {
            return .unavailable(BotL10n.chatPreviewFileGone(GoatL10n.activeLocale))
        }
        let eof = (root["eof"] as? Bool) ?? true
        if let text = root["text"] as? String {
            return .text(text, truncated: !eof)
        }
        let mime = LiveGoatCoreClientBotSettingsStore.nonEmpty(root["mimeType"]) ?? file.mimeType ?? ""
        if let dataB64 = root["dataBase64"] as? String ?? root["bytesBase64"] as? String,
           let rawData = Data(base64Encoded: dataB64) {
            if mime.lowercased().hasPrefix("image/") || file.kind == .image {
                return .image(rawData, mimeType: mime.isEmpty ? "image/png" : mime)
            }
            if let decodedText = String(data: rawData, encoding: .utf8) {
                return .text(decodedText, truncated: !eof)
            }
        }
        return .unavailable(BotL10n.chatPreviewUnsupportedType(GoatL10n.activeLocale))
    }

    /// Client-side path-traversal guard before sending `read_bot_artifact` (`P1-2`).
    static func isSafeBotArtifactRelativePath(_ path: String) -> Bool {
        let trimmed = path.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty,
              !trimmed.hasPrefix("/"),
              !trimmed.contains("\\"),
              !trimmed.contains("\0") else {
            return false
        }
        let segments = trimmed.split(separator: "/", omittingEmptySubsequences: false)
        return !segments.contains { $0.isEmpty || $0 == "." || $0 == ".." }
    }

    /// Recognizes unsupported `list_bot_artifacts` / `artifact_list` rejections across both legacy and
    /// GOAT 2 Rust hosts (`connection.rs` emits `code: "bad_frame", message: "not a valid list_bot_artifacts frame"`, `P0-1`).
    private static func isUnsupportedBotArtifactsError(_ error: any Error) -> Bool {
        let lower = error.localizedDescription.lowercased()
        return lower.contains("bad_frame")
            || lower.contains("not a valid ")
            || lower.contains("unknown variant")
            || lower.contains("not_available")
            || lower.contains("not available")
            || lower.contains("unsupported")
            || lower.contains("unknown method")
            || lower.contains("local_ui_only")
    }
}

// MARK: - Shipping-app Forwarding (CutoverGatedGoatCoreClient & DeferredLiveGoatCoreClient)

/// P0-2: Unwraps synchronously ONLY through `GoatCoreClientForwarding.readyForwardingTarget` so
/// `BootstrapCutoverGate` is never bypassed and `DeferredLiveGoatCoreClient` is never lazily booted on MainActor.
func unwrapReadySyncLiveBotClient(_ client: any GoatCoreClientProtocol) -> LiveGoatCoreClient? {
    if let live = client as? LiveGoatCoreClient { return live }
    if let forwarding = client as? any GoatCoreClientForwarding,
       let ready = forwarding.readyForwardingTarget {
        return unwrapReadySyncLiveBotClient(ready)
    }
    return nil
}

extension MobileBotForwarding {
    public func goatBotCreationHubTarget(
        machines: [MachineSummary],
        primaryMachineID: String?
    ) -> BotHubTargetSnapshot {
        if let live = unwrapReadySyncLiveBotClient(self) {
            return live.goatBotCreationHubTarget(machines: machines, primaryMachineID: primaryMachineID)
        }
        let online = machines.filter { $0.status.countsAsOnline }.map {
            NewBotSheetModel.MachineChoice(id: $0.id, name: $0.name)
        }
        return BotHubTargetSnapshot(target: .standalone, allowedMachines: online)
    }

    public func goatBotListProposals(botID: String) async throws -> [GoatBotProposal] {
        try await mobileLiveClient(self).goatBotListProposals(botID: botID)
    }

    public func goatBotResolveProposal(
        botID: String,
        proposalID: String,
        accept: Bool
    ) async throws -> GoatBotProposalResolution {
        try await mobileLiveClient(self).goatBotResolveProposal(botID: botID, proposalID: proposalID, accept: accept)
    }

    public func goatBotListFiles(botID: String) async throws -> GoatBotFilesListing {
        try await mobileLiveClient(self).goatBotListFiles(botID: botID)
    }

    public func goatBotReadFilePreview(
        botID: String,
        file: GoatBotArtifactFile
    ) async throws -> GoatBotFilePreview {
        try await mobileLiveClient(self).goatBotReadFilePreview(botID: botID, file: file)
    }
}
