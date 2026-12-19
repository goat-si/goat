import Foundation

/// Live `GoatCoreBotSettingsCalling` bindings for Bot Profiles, Memory/Session reset, and Avatars
/// (`list_bots`, `update_bot`, `archive_bot`, `restore_bot`, `reset_bot_memory`, `clear_session`,
/// and Pen HTTP `/api/bots/avatars*`, `/api/media-gen/*`).
extension LiveGoatCoreClient {
    private static let allowedAvatarUploadMimes: Set<String> = [
        "image/png", "image/jpeg", "image/webp", "image/gif",
    ]
    private static let maxAvatarDownloadBytes: UInt64 = 10 * 1024 * 1024

    func fetchRawBotProfiles(environmentID: String) async throws -> [[String: Any]] {
        let raw = try await performCanonicalRPC(
            environmentID: environmentID,
            method: "list_bots",
            paramsJSON: "{}",
            clientRequestID: UUID().uuidString
        )
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(raw) else {
            throw GoatCoreError.rpcFailure(message: "Malformed list_bots response.")
        }
        return root["bots"] as? [[String: Any]] ?? []
    }

    public func loadBotProfileSettings(environmentID: String) async throws -> SettingsBotProfileSnapshot {
        let envID = try requireConnectedBotSettingsEnvironment(environmentID)
        let rawBots = try await fetchRawBotProfiles(environmentID: envID)
        let bots = rawBots.compactMap(Self.parseSettingsBotProfile)
        let envSnap = frames.botSettings.snapshot(for: envID)
        let imageModels = await fetchAvailableImageModels(environmentID: envID)
        return SettingsBotProfileSnapshot(
            environmentID: envID,
            connected: true,
            writable: envSnap.canWriteSettings,
            supportsProfileEditing: true,
            canManage: envSnap.canOperate,
            supportsMemoryIsolation: envSnap.hostMemory,
            supportsAvatarUpload: true,
            supportsColor: true,
            supportsInstructions: true,
            supportsTools: true,
            imageModels: imageModels,
            bots: bots
        )
    }

    public func renameBotProfile(environmentID: String, botID: String, name: String) async throws {
        let envID = try requireConnectedBotSettingsEnvironment(environmentID)
        let trimmed = name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Bot name cannot be empty.")
        }
        _ = try await performCanonicalRPC(
            environmentID: envID,
            method: "update_bot",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["botId": botID, "name": trimmed]),
            clientRequestID: UUID().uuidString
        )
    }

    public func setBotProfileArchived(environmentID: String, botID: String, archived: Bool) async throws {
        let envID = try requireConnectedBotSettingsEnvironment(environmentID)
        _ = try await performCanonicalRPC(
            environmentID: envID,
            method: archived ? "archive_bot" : "restore_bot",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["botId": botID]),
            clientRequestID: UUID().uuidString
        )
    }

    public func resetSettingsBotMemory(environmentID: String, botID: String) async throws {
        let envID = try requireConnectedBotSettingsEnvironment(environmentID)
        _ = try await performCanonicalRPC(
            environmentID: envID,
            method: "reset_bot_memory",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["botId": botID]),
            clientRequestID: UUID().uuidString
        )
    }

    public func resetSettingsBotSession(environmentID: String, threadID: String) async throws {
        let envID = try requireConnectedBotSettingsEnvironment(environmentID)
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
        let envID = try requireConnectedBotSettingsEnvironment(environmentID)
        _ = try await performCanonicalRPC(
            environmentID: envID,
            method: "update_bot",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON([
                "botId": botID,
                "excludeSharedMemory": excluded,
            ]),
            clientRequestID: UUID().uuidString
        )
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
              avatarPath.hasPrefix("/api/bots/avatars/") else {
            let msg = LiveGoatCoreClientBotSettingsStore.nonEmpty(parsed?["message"])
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
        let envID = try requireConnectedBotSettingsEnvironment(environmentID)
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
            let currentBots = (try? await fetchRawBotProfiles(environmentID: envID)) ?? []
            let currentBot = currentBots.first(where: { ($0["botId"] as? String) == botID })
            let existingFace = currentBot?["face"] as? [String: Any] ?? [:]
            let shape = update.avatar
                ?? LiveGoatCoreClientBotSettingsStore.nonEmpty(existingFace["shape"])
                ?? "classic"
            let color: String
            if update.colorChanged {
                color = update.color?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
                    ?? LiveGoatCoreClientBotSettingsStore.nonEmpty(existingFace["color"])
                    ?? "slate"
            } else {
                color = LiveGoatCoreClientBotSettingsStore.nonEmpty(existingFace["color"]) ?? "slate"
            }
            let isGoat = (existingFace["goat"] as? Bool) ?? ((currentBot?["role"] as? String) == "main")
            var face: [String: Any] = [
                "shape": shape,
                "color": color,
                "goat": isGoat,
            ]
            if update.avatarImageChanged {
                if let newURL = update.avatarImageURL?.trimmingCharacters(in: .whitespacesAndNewlines), !newURL.isEmpty {
                    guard newURL.hasPrefix("/api/bots/avatars/") else {
                        throw GoatCoreError.rpcFailure(message: "Invalid host avatar path.")
                    }
                    face["imageUrl"] = newURL
                }
            } else if let existingURL = LiveGoatCoreClientBotSettingsStore.nonEmpty(existingFace["imageUrl"]) {
                face["imageUrl"] = existingURL
            }
            if let crop = update.avatarCrop?.trimmingCharacters(in: .whitespacesAndNewlines), !crop.isEmpty {
                face["imageCrop"] = crop
            } else if let existingCrop = LiveGoatCoreClientBotSettingsStore.nonEmpty(existingFace["imageCrop"]) {
                face["imageCrop"] = existingCrop
            }
            params["face"] = face
        }

        _ = try await performCanonicalRPC(
            environmentID: envID,
            method: "update_bot",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: UUID().uuidString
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
              avatarPath.hasPrefix("/api/bots/avatars/") else {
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
        let providers = caps["providers"] as? [[String: Any]] ?? []
        var models: [String] = []
        for provider in providers {
            guard (provider["enabled"] as? Bool) != false,
                  (provider["configured"] as? Bool) != false,
                  let providerID = LiveGoatCoreClientBotSettingsStore.nonEmpty(provider["id"]) else {
                continue
            }
            let imageModels = LiveGoatCoreClientBotSettingsStore.stringArray(provider["imageModels"])
            for model in imageModels where !model.isEmpty {
                models.append("\(providerID)::\(model)")
            }
        }
        return models
    }

    private static func normalizeAvatarMime(_ raw: String) -> String? {
        let lower = raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if lower == "image/jpg" { return "image/jpeg" }
        return allowedAvatarUploadMimes.contains(lower) ? lower : nil
    }

    private static func validatedHostAvatarRelativePath(_ raw: String) -> String? {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.hasPrefix("/api/bots/avatars/") || trimmed.hasPrefix("/api/media-gen/") else {
            return nil
        }
        if trimmed.contains("..") || trimmed.contains("\\") || trimmed.contains("://") {
            return nil
        }
        if trimmed.unicodeScalars.contains(where: { $0.value <= 0x20 || $0.value == 0x7F }) {
            return nil
        }
        return trimmed
    }

    private static func parseSettingsBotProfile(_ obj: [String: Any]) -> SettingsBotProfile? {
        guard let id = LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["botId"]) else { return nil }
        let name = LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["name"]) ?? id
        let role = LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["role"])?.lowercased() ?? "member"
        let isMain = role == "main" || id == "goat" || id == "main"
        let archived = LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["archivedAt"]) != nil
        let face = obj["face"] as? [String: Any]
        let tools = (obj["tools"] as? [String: Any]).map { toolsObj -> SettingsBotTools in
            SettingsBotTools(
                mcpServers: parseToolSelection(toolsObj["mcpServers"]),
                skills: parseToolSelection(toolsObj["skills"])
            )
        }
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

    private static func parseToolSelection(_ raw: Any?) -> SettingsBotToolSelection {
        if let str = raw as? String, str == "all" { return .all }
        if let arr = raw as? [Any] {
            return .names(arr.compactMap { $0 as? String })
        }
        if let dict = raw as? [String: Any], let names = dict["names"] as? [Any] {
            return .names(names.compactMap { $0 as? String })
        }
        return .all
    }
}

private extension String {
    var nonEmpty: String? {
        isEmpty ? nil : self
    }
}
