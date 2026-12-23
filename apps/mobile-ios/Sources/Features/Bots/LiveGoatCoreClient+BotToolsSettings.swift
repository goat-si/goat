import Foundation

/// The MCP servers and skills a bot may use, and how long its computer keeps the 1-hour cache warm.
struct SettingsBotToolsSnapshot: Equatable, Sendable {
    struct Bot: Identifiable, Equatable, Sendable {
        let id: String
        let name: String
        let tools: SettingsBotTools
        /// Minutes, or nil when the cache is left alone (`cachePolicy.keepwarmWindowMinutes`).
        let cacheWindow: Int?
    }

    var bots: [Bot]
    var isWritable: Bool
    /// The computer keeps tool limits (`host_status.botTools`). An older one would drop them and answer ok.
    var supportsTools: Bool
    /// It knows "all but these" for skills (`host_status.botSkillsDenylist`).
    var supportsExcept: Bool
    /// It serves the cache requests (`host_status.botCacheKeepwarm`).
    var supportsCache: Bool
}

enum SettingsBotToolKind: Sendable, CaseIterable { case mcpServers, skills }

/// The computer has another list than the one the person changed.
struct SettingsBotToolsChanged: Error {}

protocol SettingsBotToolsServing: Sendable {
    func loadSettingsBotTools(environmentID: String) async throws -> SettingsBotToolsSnapshot
    /// Changes one list, if the computer still has the one the change started from. The other list goes along as it is there.
    func saveSettingsBotTools(
        environmentID: String, botID: String, kind: SettingsBotToolKind, selection: SettingsBotToolSelection, editedFrom original: SettingsBotToolSelection
    ) async throws
    func saveSettingsBotCacheWindow(environmentID: String, botID: String, minutes: Int?) async throws
}

extension SettingsBotTools {
    static let everything = SettingsBotTools(mcpServers: .all, skills: .all)

    subscript(kind: SettingsBotToolKind) -> SettingsBotToolSelection { kind == .mcpServers ? mcpServers : skills }

    func replacing(_ kind: SettingsBotToolKind, with selection: SettingsBotToolSelection) -> SettingsBotTools {
        kind == .mcpServers ? .init(mcpServers: selection, skills: skills) : .init(mcpServers: mcpServers, skills: selection)
    }

    /// `update_bot.tools` replaces both lists. Nil while one of them has a form this app does not know, because sending
    /// anything would erase it.
    var wire: [String: Any]? {
        func value(_ selection: SettingsBotToolSelection) -> Any? {
            switch selection {
            case .all: "all"
            case .names(let names): names
            case .except(let names): ["except": names]
            case .unknown: nil
            }
        }
        guard let mcpServers = value(mcpServers), let skills = value(skills) else { return nil }
        return ["mcpServers": mcpServers, "skills": skills]
    }
}

extension SettingsBotToolSelection {
    /// The host's limits (goat2-host-core bot/tools.rs MAX_NAMES).
    static let maxNames = 256, maxNameLength = 256

    var names: [String] {
        switch self {
        case .names(let names), .except(let names): names
        case .all, .unknown: []
        }
    }

    /// One name per line, trimmed, each once (web ToolsCard.tsx toolNames).
    static func names(in text: String) -> [String] {
        var seen = Set<String>()
        return text.split(whereSeparator: \.isNewline).map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty && seen.insert($0).inserted }
    }

    private var allowsAll: Bool { self == .all || self == .except([]) }

    /// Whether this allows less than `saved`, which stops the bot's running work (web ToolsCard.tsx narrows). A GOAT skill
    /// goes by its name with and without `goat:`.
    func narrows(_ saved: SettingsBotToolSelection, kind: SettingsBotToolKind) -> Bool {
        if allowsAll { return false }
        if saved.allowsAll { return true }
        if case .except = saved, case .names = self { return true }
        func spellings(_ name: String) -> [[String]] {
            guard kind == .skills else { return [[name]] }
            let base = name.hasPrefix("goat:") ? String(name.dropFirst(5)) : name
            return [[base, "goat:" + base], [base]]
        }
        func keeps(_ selection: SettingsBotToolSelection, _ names: [String]) -> Bool {
            if case .except(let out) = selection { return !names.contains(where: out.contains) }
            return names.contains(where: selection.names.contains)
        }
        return (saved.names + names).flatMap(spellings).contains { keeps(saved, $0) && !keeps(self, $0) }
    }
}

extension LiveGoatCoreClient: SettingsBotToolsServing {
    func loadSettingsBotTools(environmentID: String) async throws -> SettingsBotToolsSnapshot {
        let envID = try requireConnectedBotSettingsEnvironment(environmentID)
        let profiles = try await fetchRawBotProfiles(environmentID: envID)
        let work = frames.botSettings.botWork
        let bots = profiles.compactMap { profile -> (isMain: Bool, bot: SettingsBotToolsSnapshot.Bot)? in
            guard let parsed = Self.parseSettingsBotProfile(profile), !parsed.archived else { return nil }
            return (parsed.isMain, .init(
                id: parsed.id, name: parsed.name, tools: parsed.tools ?? .everything,
                cacheWindow: ((profile["cachePolicy"] as? [String: Any])?["keepwarmWindowMinutes"] as? NSNumber)?.intValue
            ))
        }
        return SettingsBotToolsSnapshot(
            bots: (bots.filter(\.isMain) + bots.filter { !$0.isMain }).map(\.bot),
            isWritable: frames.botSettings.snapshot(for: envID).canOperate(connected: true),
            supportsTools: work.keepsBotTools(environmentID: envID),
            supportsExcept: work.keepsSkillDenylist(environmentID: envID),
            supportsCache: work.keepsFastReplies(environmentID: envID) && work.keepsCacheWarm(environmentID: envID)
        )
    }

    func saveSettingsBotTools(
        environmentID: String, botID: String, kind: SettingsBotToolKind, selection: SettingsBotToolSelection, editedFrom original: SettingsBotToolSelection
    ) async throws {
        try await updateBot(environmentID: environmentID, botID: botID) { envID, profile in
            guard self.frames.botSettings.botWork.keepsBotTools(environmentID: envID) else {
                throw GoatCoreError.rpcFailure(message: BotL10n.toolsUpdateNeeded(GoatL10n.activeLocale))
            }
            let saved = Self.parseSettingsBotProfile(profile)?.tools ?? .everything
            guard saved[kind] == original || saved.wire == nil else { throw SettingsBotToolsChanged() }
            guard saved.wire != nil, let tools = saved.replacing(kind, with: selection).wire else {
                throw GoatCoreError.rpcFailure(message: BotL10n.toolsUnknownForm(GoatL10n.activeLocale))
            }
            return ["tools": tools]
        }
    }

    func saveSettingsBotCacheWindow(environmentID: String, botID: String, minutes: Int?) async throws {
        try await updateBot(environmentID: environmentID, botID: botID) { _, profile in
            // The host replaces the whole policy, so the choice to compact goes along unchanged.
            var policy = (profile["cachePolicy"] as? [String: Any]) ?? [:]
            policy["keepwarmWindowMinutes"] = minutes
            return ["cachePolicy": policy]
        }
    }

    /// Builds the change from the bot as its computer has it now, never from what a page showed earlier.
    private func updateBot(
        environmentID: String, botID: String, _ change: (String, [String: Any]) throws -> [String: Any]
    ) async throws {
        let envID = try requireOperableBotSettingsEnvironment(environmentID, message: "Permission required to update bot profile.")
        guard let profile = try await fetchRawBotProfiles(environmentID: envID).first(where: { ($0["botId"] as? String) == botID }) else {
            throw GoatCoreError.rpcFailure(message: "This bot is no longer available on that computer.")
        }
        var params = try change(envID, profile)
        params["botId"] = botID
        let raw = try await performCanonicalRPC(
            environmentID: envID, method: "update_bot", paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: UUID().uuidString
        )
        if let bot = LiveGoatCoreClientProjections.parseJSONObject(raw)?["bot"] as? [String: Any] {
            frames.botSettings.upsertBotProfileObject(environmentID: envID, botObject: bot)
        }
    }
}

extension DeferredLiveGoatCoreClient: SettingsBotToolsServing {}
extension CutoverGatedGoatCoreClient: SettingsBotToolsServing {}

extension MobileBotForwarding {
    func loadSettingsBotTools(environmentID: String) async throws -> SettingsBotToolsSnapshot {
        try await mobileLiveClient(self).loadSettingsBotTools(environmentID: environmentID)
    }
    func saveSettingsBotTools(
        environmentID: String, botID: String, kind: SettingsBotToolKind, selection: SettingsBotToolSelection, editedFrom original: SettingsBotToolSelection
    ) async throws {
        try await mobileLiveClient(self).saveSettingsBotTools(
            environmentID: environmentID, botID: botID, kind: kind, selection: selection, editedFrom: original
        )
    }
    func saveSettingsBotCacheWindow(environmentID: String, botID: String, minutes: Int?) async throws {
        try await mobileLiveClient(self).saveSettingsBotCacheWindow(environmentID: environmentID, botID: botID, minutes: minutes)
    }
}
