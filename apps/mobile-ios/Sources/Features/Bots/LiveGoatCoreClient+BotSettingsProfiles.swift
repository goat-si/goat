import Foundation

/// Live `GoatCoreBotSettingsCalling` bindings for Bot Profiles, Memory/Session reset, and Avatars
/// (`list_bots`, `update_bot`, `archive_bot`, `restore_bot`, `reset_bot_memory`, `clear_session`,
/// and Pen HTTP `/api/bots/avatars*`, `/api/media-gen/*`).
extension LiveGoatCoreClient {
    private static let allowedAvatarUploadMimes: Set<String> = [
        "image/png", "image/jpeg", "image/webp", "image/gif",
    ]
    private static let maxAvatarDownloadBytes: UInt64 = 10 * 1024 * 1024

    /// Reads local host bot profiles from the live `subscribe_cards` stream (`bot_changed` / `cards_caught_up`),
    /// matching RN (`packages/client-runtime/src/goat2/botMethods.ts:677-700`) because `ClientFrame::ListBots`
    /// without `machine` is `PhoneFramePolicy::LocalUiOnly` on live phone sockets (`phone_policy.rs:177`).
    /// Falls back to `list_bots` only when `subscribe_cards` has not delivered bots or `cards_caught_up`.
    func fetchRawBotProfiles(environmentID: String) async throws -> [[String: Any]] {
        var envSnap = frames.botSettings.snapshot(for: environmentID)
        if !envSnap.botsSnapshotReady && envSnap.botsByID.isEmpty {
            _ = await frames.botSettings.waitForBotsSnapshot(
                environmentID: environmentID,
                timeoutNanoseconds: min(botSettingsHostStatusWaitTimeoutNanoseconds, 500_000_000),
                isStillConnected: { [weak self] in
                    self?.botSettingsMachineSnapshot().statuses[environmentID] == .online
                }
            )
            envSnap = frames.botSettings.snapshot(for: environmentID)
        }
        if envSnap.botsSnapshotReady || !envSnap.botsByID.isEmpty {
            let decoded: [[String: Any]] = envSnap.botsByID.values.compactMap {
                LiveGoatCoreClientProjections.parseJSONObject($0)
            }
            return decoded.sorted { lhs, rhs in
                let lMain = ((lhs["role"] as? String)?.lowercased() == "main")
                let rMain = ((rhs["role"] as? String)?.lowercased() == "main")
                if lMain != rMain { return lMain }
                let lName = (lhs["name"] as? String) ?? ""
                let rName = (rhs["name"] as? String) ?? ""
                return lName.localizedCaseInsensitiveCompare(rName) == .orderedAscending
            }
        }
        let raw: String?
        do {
            raw = try await performCanonicalRPC(
                environmentID: environmentID,
                method: "list_bots",
                paramsJSON: "{}",
                clientRequestID: UUID().uuidString
            )
        } catch {
            GoatCoreLog.warning("BotSettings RPC list_bots failed env=\(environmentID) errorType=\(type(of: error))")
            throw error
        }
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(raw) else {
            GoatCoreLog.warning("BotSettings RPC list_bots decode failed env=\(environmentID) reason=malformed_json_object")
            throw GoatCoreError.rpcFailure(message: "Malformed list_bots response.")
        }
        guard let bots = root["bots"] as? [[String: Any]] else {
            GoatCoreLog.warning("BotSettings RPC list_bots decode failed env=\(environmentID) reason=missing_bots_array")
            return []
        }
        return bots
    }

    private func cacheUpdatedBotFromRPCResponse(_ raw: String?, environmentID: String) {
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(raw),
              let botObj = root["bot"] as? [String: Any] else {
            return
        }
        frames.botSettings.upsertBotProfileObject(environmentID: environmentID, botObject: botObj)
    }

    public func loadBotProfileSettings(environmentID: String) async throws -> SettingsBotProfileSnapshot {
        let envID = try requireConnectedBotSettingsEnvironment(environmentID)
        let rawBots = try await fetchRawBotProfiles(environmentID: envID)
        let bots = rawBots.compactMap(Self.parseSettingsBotProfile)
        let imageModels = await fetchAvailableImageModels(environmentID: envID)
        let connected = botSettingsMachineSnapshot().statuses[envID] == .online
        let latestSnap = frames.botSettings.snapshot(for: envID)
        return SettingsBotProfileSnapshot(
            environmentID: envID,
            connected: connected,
            writable: latestSnap.canWriteSettings(connected: connected),
            supportsProfileEditing: true,
            canManage: latestSnap.canOperate(connected: connected),
            supportsMemoryIsolation: latestSnap.hostMemory,
            supportsAvatarUpload: true,
            supportsColor: true,
            supportsInstructions: true,
            supportsTools: frames.botSettings.botWork.keepsBotTools(environmentID: envID),
            imageModels: imageModels,
            bots: bots
        )
    }

    public func renameBotProfile(environmentID: String, botID: String, name: String) async throws {
        let envID = try requireOperableBotSettingsEnvironment(
            environmentID,
            message: "Permission required to update bot profile."
        )
        let trimmed = name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Bot name cannot be empty.")
        }
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "update_bot",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["botId": botID, "name": trimmed]),
            clientRequestID: UUID().uuidString
        )
        cacheUpdatedBotFromRPCResponse(raw, environmentID: envID)
    }

    public func setBotProfileArchived(environmentID: String, botID: String, archived: Bool) async throws {
        let envID = try requireOperableBotSettingsEnvironment(
            environmentID,
            message: "Permission required to archive or restore bots."
        )
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: archived ? "archive_bot" : "restore_bot",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["botId": botID]),
            clientRequestID: UUID().uuidString
        )
        cacheUpdatedBotFromRPCResponse(raw, environmentID: envID)
    }

    public func resetSettingsBotMemory(environmentID: String, botID: String) async throws {
        let envID = try requireOperableBotSettingsEnvironment(
            environmentID,
            message: "Permission required to reset bot memory."
        )
        _ = try await performCanonicalRPC(
            environmentID: envID,
            method: "reset_bot_memory",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["botId": botID]),
            clientRequestID: UUID().uuidString
        )
    }

    public func resetSettingsBotSession(environmentID: String, threadID: String) async throws {
        let envID = try requireOperableBotSettingsEnvironment(
            environmentID,
            message: "Permission required to reset bot session."
        )
        let rawThreadID = (HostScopedThreadID.parse(threadID)?.threadID ?? threadID)
            .trimmingCharacters(in: .whitespacesAndNewlines)
        guard !rawThreadID.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Invalid bot session thread ID.")
        }
        _ = try await performCanonicalRPC(
            environmentID: envID,
            method: "clear_session",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON([
                "threadId": rawThreadID,
                "reason": "bot_session_reset",
            ]),
            clientRequestID: UUID().uuidString
        )
    }

    public func setSettingsBotMemoryIsolation(environmentID: String, botID: String, excluded: Bool) async throws {
        let envID = try requireOperableBotSettingsEnvironment(
            environmentID,
            message: "Permission required to update bot memory isolation."
        )
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "update_bot",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON([
                "botId": botID,
                "excludeSharedMemory": excluded,
            ]),
            clientRequestID: UUID().uuidString
        )
        cacheUpdatedBotFromRPCResponse(raw, environmentID: envID)
    }

    public func uploadSettingsBotAvatar(environmentID: String, data: Data, mimeType: String) async throws -> String {
        let envID = try requireConnectedBotSettingsEnvironment(environmentID)
        guard !data.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Avatar image data is empty.")
        }
        let normalized = Self.normalizeAvatarMime(mimeType)
        guard let normalized else {
            throw GoatCoreError.rpcFailure(message: "Unsupported avatar image format.")
        }
        let req = try makePenHttpRequest(
            environmentID: envID,
            method: "POST",
            path: "/api/bots/avatars",
            headers: [
                "Accept": "application/json",
                "Content-Type": normalized,
            ],
            bodyText: nil,
            timeoutMs: 60_000
        )
        let resp = try await bridge.penHttpUploadBytes(request: req, body: data)
        let parsed = LiveGoatCoreClientProjections.parseJSONObject(resp.body)
        guard (200..<300).contains(resp.status),
              let avatarPath = LiveGoatCoreClientBotSettingsStore.nonEmpty(parsed?["avatarPath"]),
              Self.isValidBotAvatarPath(avatarPath) else {
            let nestedErr = (parsed?["error"] as? [String: Any])?["message"]
            let msg = LiveGoatCoreClientBotSettingsStore.nonEmpty(nestedErr)
                ?? LiveGoatCoreClientBotSettingsStore.nonEmpty(parsed?["error"])
                ?? LiveGoatCoreClientBotSettingsStore.nonEmpty(parsed?["message"])
                ?? "Could not upload avatar (\(resp.status))."
            throw GoatCoreError.rpcFailure(message: msg)
        }
        return avatarPath
    }

    public func updateSettingsBotProfile(
        environmentID: String,
        botID: String,
        name: String,
        avatarImageURL: String
    ) async throws {
        let trimmedAvatar = avatarImageURL.trimmingCharacters(in: .whitespacesAndNewlines)
        let update = SettingsBotProfileUpdate(
            name: name,
            avatarImageURL: trimmedAvatar.isEmpty ? nil : trimmedAvatar,
            colorChanged: false,
            color: nil,
            avatarImageChanged: true
        )
        try await saveSettingsBotProfile(environmentID: environmentID, botID: botID, update: update)
    }

    public func saveSettingsBotProfile(
        environmentID: String,
        botID: String,
        update: SettingsBotProfileUpdate
    ) async throws {
        let envID = try requireOperableBotSettingsEnvironment(
            environmentID,
            message: "Permission required to save bot profile."
        )
        var params: [String: Any] = ["botId": botID]
        if let name = update.name?.trimmingCharacters(in: .whitespacesAndNewlines), !name.isEmpty {
            params["name"] = name
        }
        if let purpose = update.purpose {
            params["purpose"] = purpose
        }
        if let runtimeMode = update.runtimeMode {
            params["runtimeMode"] = runtimeMode
        }
        if let finalConfirm = update.finalConfirm {
            params["finalConfirm"] = finalConfirm
        }
        if let instructions = update.instructions {
            params["instructions"] = instructions
        }

        let needsFaceUpdate = update.colorChanged
            || update.avatarImageChanged
            || update.avatar != nil
            || update.avatarCrop != nil
        if needsFaceUpdate {
            let currentBots = try await fetchRawBotProfiles(environmentID: envID)
            guard let currentBot = currentBots.first(where: { ($0["botId"] as? String) == botID }) else {
                throw GoatCoreError.rpcFailure(message: "Could not load current bot profile before updating appearance.")
            }
            let existingFace = currentBot["face"] as? [String: Any] ?? [:]
            let isMainBot = (currentBot["role"] as? String)?.lowercased() == "main"
            let shape = update.avatar?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
                ?? LiveGoatCoreClientBotSettingsStore.nonEmpty(existingFace["shape"])
                ?? (isMainBot ? "goat" : "round")
            let defaultFaceColor = "#64748B"
            let color: String
            if update.colorChanged {
                color = update.color?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
                    ?? defaultFaceColor
            } else {
                color = LiveGoatCoreClientBotSettingsStore.nonEmpty(existingFace["color"]) ?? defaultFaceColor
            }
            let isGoat: Bool
            if let explicitAvatar = update.avatar?.trimmingCharacters(in: .whitespacesAndNewlines), !explicitAvatar.isEmpty {
                isGoat = isMainBot && explicitAvatar.lowercased() == "goat"
            } else {
                isGoat = isMainBot && ((existingFace["goat"] as? Bool) ?? true)
            }
            var face: [String: Any] = [
                "shape": shape,
                "color": color,
                "goat": isGoat,
            ]
            let clearedImage: Bool
            if update.avatarImageChanged {
                if let newURL = update.avatarImageURL?.trimmingCharacters(in: .whitespacesAndNewlines), !newURL.isEmpty {
                    guard Self.isValidBotAvatarPath(newURL) else {
                        throw GoatCoreError.rpcFailure(message: "Invalid host avatar path.")
                    }
                    face["imageUrl"] = newURL
                    clearedImage = false
                } else {
                    clearedImage = true
                }
            } else if let existingURL = LiveGoatCoreClientBotSettingsStore.nonEmpty(existingFace["imageUrl"]) {
                face["imageUrl"] = existingURL
                clearedImage = false
            } else {
                clearedImage = false
            }
            if !clearedImage {
                if let crop = update.avatarCrop?.trimmingCharacters(in: .whitespacesAndNewlines), !crop.isEmpty {
                    face["imageCrop"] = crop
                } else if let existingCrop = LiveGoatCoreClientBotSettingsStore.nonEmpty(existingFace["imageCrop"]) {
                    face["imageCrop"] = existingCrop
                }
            }
            params["face"] = face
        }

        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "update_bot",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: UUID().uuidString
        )
        cacheUpdatedBotFromRPCResponse(raw, environmentID: envID)
    }

    /// Creates a new member bot via canonical `create_bot` RPC
    /// (RN parity: `packages/client-runtime/src/goat2/botMethods.ts:1079-1114`, #6860 / #6827 Fleet Hub targeting).
    public func createBotProfile(_ request: NewBotRequest) async throws -> BotCreateResult {
        let resolvedEnvID = try resolveCreateBotHubEnvironmentID(requestedMachineID: request.machineID)
        let envID = try requireOperableBotSettingsEnvironment(
            resolvedEnvID,
            message: "Permission required to create a bot."
        )
        // A picked model or picture exists only on the computer it was picked on.
        guard envID == request.machineID || (request.model == nil && request.imagePath == nil) else {
            throw NewBotError.computerChanged(id: envID, name: botSettingsDisplayName(for: envID, record: botSettingsMachineSnapshot().records[envID]))
        }
        let trimmedName = request.name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedName.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Bot name cannot be empty.")
        }
        let trimmedPurpose = request.purpose.trimmingCharacters(in: .whitespacesAndNewlines)
        let rawShape = request.shapeID.trimmingCharacters(in: .whitespacesAndNewlines)
        let shape = rawShape.isEmpty ? "round" : rawShape
        let color = request.colorHex?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
            ?? BotFaceContractBridge.deriveBotFace(botID: trimmedName).colorHex
        var face: [String: Any] = [
            "shape": shape,
            "color": color,
            "goat": false,
        ]
        if let imagePath = request.imagePath {
            face["imageUrl"] = imagePath
            face["imageCrop"] = request.imageCrop
        }

        // Inherit the host's main bot default model selection (RN botMethods.ts:1084-1088).
        let existingBots = (try? await fetchRawBotProfiles(environmentID: envID)) ?? []
        let mainBot = existingBots.first(where: { ($0["role"] as? String)?.lowercased() == "main" }) ?? existingBots.first
        let inheritedSelection: [String: Any]
        if let sel = mainBot?["defaultModelSelection"] as? [String: Any],
           LiveGoatCoreClientBotSettingsStore.nonEmpty(sel["instanceId"]) != nil,
           LiveGoatCoreClientBotSettingsStore.nonEmpty(sel["model"]) != nil {
            inheritedSelection = sel
        } else if let firstChoice = frames.botSettings.snapshot(for: envID).modelChoices.first {
            inheritedSelection = [
                "instanceId": firstChoice.instanceID,
                "model": firstChoice.model,
            ]
        } else {
            inheritedSelection = [
                "instanceId": "codex",
                "model": "default",
            ]
        }

        let params: [String: Any] = [
            "name": trimmedName,
            "purpose": trimmedPurpose,
            "face": face,
            "modelSelection": request.model.map(Self.encodeModelSelection) ?? inheritedSelection,
        ]
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "create_bot",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: UUID().uuidString
        )
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(raw) else {
            throw GoatCoreError.rpcFailure(message: "Malformed create_bot response.")
        }
        let botObj = root["bot"] as? [String: Any]
        if let botObj {
            frames.botSettings.upsertBotProfileObject(environmentID: envID, botObject: botObj)
            notifyWorkspaceChanged()
        }
        let rawBotID = LiveGoatCoreClientBotSettingsStore.nonEmpty(botObj?["botId"])
            ?? LiveGoatCoreClientBotSettingsStore.nonEmpty(root["botId"])
        guard let rawBotID else {
            throw GoatCoreError.rpcFailure(message: "Host did not return a bot ID.")
        }
        let sessionThreadID = LiveGoatCoreClientBotSettingsStore.nonEmpty(botObj?["sessionThreadId"])
            ?? LiveGoatCoreClientBotSettingsStore.nonEmpty(root["threadId"])
            ?? LiveGoatCoreClientBotSettingsStore.nonEmpty(root["sessionThreadId"])
        return BotCreateResult(
            botID: HostScopedThreadID.format(environmentID: envID, threadID: rawBotID),
            machineID: envID,
            sessionThreadID: sessionThreadID
        )
    }

    public func generateSettingsBotAvatar(
        environmentID: String,
        prompt: String,
        model: String?
    ) async throws -> SettingsBotAvatarCandidate {
        let envID = try requireConnectedBotSettingsEnvironment(environmentID)
        var body: [String: Any] = [
            "prompt": prompt,
            "aspectRatio": "1:1",
        ]
        if let model = model?.trimmingCharacters(in: .whitespacesAndNewlines), !model.isEmpty {
            let parts = model.components(separatedBy: "::")
            if let provider = parts.first, !provider.isEmpty {
                body["provider"] = provider
            }
            if parts.count > 1, !parts[1].isEmpty {
                body["model"] = parts[1]
            }
        }
        let genRes = try await performPenHttpJSON(
            environmentID: envID,
            method: "POST",
            path: "/api/media-gen/generate-image",
            body: body,
            timeoutMs: 90_000
        )
        guard let libraryItemID = LiveGoatCoreClientBotSettingsStore.nonEmpty(genRes["libraryItemId"]) else {
            throw GoatCoreError.rpcFailure(message: "Image generator returned no image.")
        }
        let page = try await performPenHttpJSON(
            environmentID: envID,
            method: "GET",
            path: "/api/media-gen/library?kind=image&limit=10"
        )
        let items = page["items"] as? [[String: Any]] ?? []
        let match = items.first(where: { ($0["id"] as? String) == libraryItemID })
        let preview = LiveGoatCoreClientBotSettingsStore.nonEmpty(match?["thumbUrl"])
            ?? LiveGoatCoreClientBotSettingsStore.nonEmpty(match?["url"])
        guard let preview else {
            throw GoatCoreError.rpcFailure(message: "Generated avatar preview URL is unavailable.")
        }
        return SettingsBotAvatarCandidate(mediaID: libraryItemID, previewURL: preview)
    }

    public func adoptSettingsBotAvatar(environmentID: String, mediaID: String) async throws -> String {
        let envID = try requireConnectedBotSettingsEnvironment(environmentID)
        let res = try await performPenHttpJSON(
            environmentID: envID,
            method: "POST",
            path: "/api/bots/avatars/from-media",
            body: ["libraryItemId": mediaID],
            timeoutMs: 60_000
        )
        guard let avatarPath = LiveGoatCoreClientBotSettingsStore.nonEmpty(res["avatarPath"]),
              Self.isValidBotAvatarPath(avatarPath) else {
            throw GoatCoreError.rpcFailure(message: "Host did not return a valid adopted avatar path.")
        }
        return avatarPath
    }

    public func loadSettingsBotAvatar(environmentID: String, path: String) async throws -> Data {
        let envID = try requireConnectedBotSettingsEnvironment(environmentID)
        guard let safePath = Self.validatedHostAvatarRelativePath(path) else {
            throw GoatCoreError.rpcFailure(message: "Refused non-host avatar path.")
        }
        let req = try makePenHttpRequest(
            environmentID: envID,
            method: "GET",
            path: safePath,
            headers: [:],
            bodyText: nil,
            timeoutMs: 30_000
        )
        let resp = try await bridge.penHttpFetchData(request: req, maxBytes: Self.maxAvatarDownloadBytes)
        guard (200..<300).contains(resp.status), !resp.data.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Could not load bot avatar (\(resp.status)).")
        }
        return resp.data
    }

    private func fetchAvailableImageModels(environmentID: String) async -> [String] {
        guard let caps = try? await performPenHttpJSON(
            environmentID: environmentID,
            method: "GET",
            path: "/api/media-gen/capabilities",
            timeoutMs: 10_000
        ) else {
            return []
        }
        // Matches `MediaCapabilitiesResponse.models: Vec<MediaModelCapability>` (`media_gen.rs:377-487`).
        let rawModels = caps["models"] as? [[String: Any]] ?? []
        var seen: Set<String> = []
        var models: [String] = []
        for entry in rawModels {
            guard (entry["kind"] as? String) == "image",
                  (entry["configured"] as? Bool) == true,
                  let providerID = LiveGoatCoreClientBotSettingsStore.nonEmpty(entry["provider"]),
                  let modelID = LiveGoatCoreClientBotSettingsStore.nonEmpty(entry["modelId"]) else {
                continue
            }
            let ops = LiveGoatCoreClientBotSettingsStore.stringArray(entry["operations"])
            guard ops.contains("generate_image") else { continue }
            let key = "\(providerID)::\(modelID)"
            if seen.insert(key).inserted {
                models.append(key)
            }
        }
        return models
    }

    private static func normalizeAvatarMime(_ raw: String) -> String? {
        let lower = raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if lower == "image/jpg" { return "image/jpeg" }
        return allowedAvatarUploadMimes.contains(lower) ? lower : nil
    }

    /// Matches `crates/goat2-contracts/src/bot.rs:126-146` (`is_valid_bot_avatar_path`) on top of
    /// Rust `validate_bot_avatar_path` (`LANE-RS-8`).
    static func isValidBotAvatarPath(_ raw: String) -> Bool {
        guard BotFaceContractBridge.isValidHostAvatarPath(raw) else { return false }
        let prefix = "/api/bots/avatars/"
        guard raw.hasPrefix(prefix) else { return false }
        let filename = String(raw.dropFirst(prefix.count))
        guard filename.hasPrefix("av_") else { return false }
        let rest = filename.dropFirst(3)
        let parts = rest.split(separator: ".", omittingEmptySubsequences: false)
        guard parts.count == 2 else { return false }
        let hex = parts[0]
        let ext = parts[1]
        return hex.count == 32
            && hex.unicodeScalars.allSatisfy { ($0.value >= 0x30 && $0.value <= 0x39) || ($0.value >= 0x61 && $0.value <= 0x66) }
            && (ext == "png" || ext == "jpg" || ext == "webp" || ext == "gif")
    }

    private static func validatedHostAvatarRelativePath(_ raw: String) -> String? {
        BotFaceContractBridge.validateHostAvatarPath(raw)
    }

    static func parseSettingsBotProfile(_ obj: [String: Any]) -> SettingsBotProfile? {
        guard let id = LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["botId"]) else { return nil }
        let name = LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["name"]) ?? id
        let role = LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["role"])?.lowercased() ?? "member"
        let isMain = role == "main" || id == "goat" || id == "main"
        let archived = LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["archivedAt"]) != nil
        let face = obj["face"] as? [String: Any]
        let tools: SettingsBotTools? = (obj["tools"] as? [String: Any]).map { toolsObj -> SettingsBotTools in
            guard Set(toolsObj.keys).isSubset(of: ["mcpServers", "skills"]) else {
                return SettingsBotTools(mcpServers: .unknown, skills: .unknown)
            }
            return SettingsBotTools(
                mcpServers: parseToolSelection(toolsObj["mcpServers"], allowExcept: false),
                skills: parseToolSelection(toolsObj["skills"])
            )
        } ?? (obj["tools"] == nil || obj["tools"] is NSNull ? nil : SettingsBotTools(mcpServers: .unknown, skills: .unknown))
        return SettingsBotProfile(
            id: id,
            name: name,
            isMain: isMain,
            archived: archived,
            sessionThreadID: LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["sessionThreadId"]),
            excludeSharedMemory: (obj["excludeSharedMemory"] as? Bool) ?? false,
            avatarImageURL: LiveGoatCoreClientBotSettingsStore.nonEmpty(face?["imageUrl"]),
            color: LiveGoatCoreClientBotSettingsStore.nonEmpty(face?["color"]),
            purpose: LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["purpose"]),
            runtimeMode: LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["runtimeMode"]),
            finalConfirm: obj["finalConfirm"] as? Bool,
            instructions: LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["instructions"]),
            avatar: LiveGoatCoreClientBotSettingsStore.nonEmpty(face?["shape"]),
            avatarCrop: LiveGoatCoreClientBotSettingsStore.nonEmpty(face?["imageCrop"]),
            tools: tools
        )
    }

    static func parseToolSelection(_ raw: Any?, allowExcept: Bool = true) -> SettingsBotToolSelection {
        if let str = raw as? String, str == "all" { return .all }
        if let arr = raw as? [String] {
            return .names(arr)
        }
        if allowExcept, let dict = raw as? [String: Any], dict.count == 1, let names = dict["except"] as? [String] {
            return .except(names)
        }
        return .unknown
    }
}

private extension String {
    var nonEmpty: String? {
        isEmpty ? nil : self
    }
}
