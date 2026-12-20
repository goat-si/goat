import Foundation
import Observation

/// Bounded 7-day persisted bot roster cache matching RN `keptSummaryPersistence.ts` / `keptSummaryStore.ts:17`
/// so cold launch (`0/21` connecting) and offline states immediately display the last known bot roster
/// instead of a blank screen above the offline strip.
public final class BotRosterDiskCache: @unchecked Sendable {
    public static let storageKey = "goat.bots-roster-cache.v1"
    public static let ttlSeconds: TimeInterval = 7 * 24 * 60 * 60
    public static let maxScopes = 32

    private struct CachedBotDTO: Codable, Equatable {
        let id: String
        let name: String
        let roleSummary: String
        let machineID: String
        let activeThreadID: String?
        let isOwnedAgent: Bool
        let face: BotFaceDescriptor?
    }

    private struct CachedScopeEnvelope: Codable, Equatable {
        let savedAt: TimeInterval
        let bots: [CachedBotDTO]
    }

    private let defaults: UserDefaults
    private let lock = NSLock()
    private var scopesByKey: [String: CachedScopeEnvelope]?
    private let rustSessionStore = RustBotSessionStoreBridge()

    public init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
    }

    public func save(bots: [BotRosterItem], scopeKey: String, now: Date = Date()) {
        guard !bots.isEmpty else { return }
        let normalizedKey = Self.normalizeScopeKey(scopeKey)
        _ = rustSessionStore.hydrateHotShellBots(
            scopeKey: normalizedKey,
            bots: bots,
            nowMs: Int64(now.timeIntervalSince1970 * 1_000)
        )
        let dtos = bots.map { bot in
            CachedBotDTO(
                id: bot.id,
                name: bot.name,
                roleSummary: bot.roleSummary,
                machineID: bot.machineID,
                activeThreadID: bot.activeThreadID,
                isOwnedAgent: bot.isOwnedAgent,
                face: bot.face
            )
        }
        let encoded: Data? = lock.withLock {
            ensureLoadedLocked()
            var map = scopesByKey ?? [:]
            let timestamp = now.timeIntervalSince1970
            let sameScoped = map[normalizedKey]?.bots == dtos
            let sameAll = map[Self.allScopeKey]?.bots == dtos
            if sameScoped && sameAll {
                return nil
            }
            let envelope = CachedScopeEnvelope(savedAt: timestamp, bots: dtos)
            map[normalizedKey] = envelope
            if normalizedKey != Self.allScopeKey {
                map[Self.allScopeKey] = envelope
            }
            if map.count > Self.maxScopes {
                let oldestKeys = map
                    .filter { $0.key != Self.allScopeKey }
                    .sorted { $0.value.savedAt < $1.value.savedAt }
                    .prefix(max(0, map.count - Self.maxScopes))
                    .map(\.key)
                for key in oldestKeys { map.removeValue(forKey: key) }
            }
            scopesByKey = map
            return try? JSONEncoder().encode(map)
        }
        if let encoded {
            defaults.set(encoded, forKey: Self.storageKey)
        }
    }

    /// Loads offline-sanitized cached bots for `scopeKey` strictly filtered to currently paired `machines`.
    public func loadOfflineBots(
        scopeKey: String,
        machines: [MachineSummary],
        now: Date = Date()
    ) -> [BotRosterItem] {
        guard !machines.isEmpty else { return [] }
        let normalizedKey = Self.normalizeScopeKey(scopeKey)
        let envelope: CachedScopeEnvelope? = lock.withLock {
            ensureLoadedLocked()
            return scopesByKey?[normalizedKey]
        }
        guard let envelope else { return [] }
        let age = now.timeIntervalSince1970 - envelope.savedAt
        guard age >= 0, age <= Self.ttlSeconds else { return [] }
        let pairedIDs = Set(machines.map(\.id))
        return envelope.bots.compactMap { dto in
            guard !dto.machineID.isEmpty, pairedIDs.contains(dto.machineID) else {
                return nil
            }
            return BotRosterItem(
                id: dto.id,
                name: dto.name,
                roleSummary: dto.roleSummary,
                machineID: dto.machineID,
                activityState: .offline,
                needsYou: false,
                unreadCount: 0,
                activeThreadID: dto.activeThreadID,
                isOwnedAgent: dto.isOwnedAgent,
                ownedAskCount: 0,
                workingStartedAt: nil,
                latestAnswerExcerpt: nil,
                face: dto.face
            )
        }
    }

    private static let allScopeKey = "__all__"

    private static func normalizeScopeKey(_ raw: String) -> String {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? allScopeKey : trimmed
    }

    private func ensureLoadedLocked() {
        guard scopesByKey == nil else { return }
        guard let data = defaults.data(forKey: Self.storageKey),
              let decoded = try? JSONDecoder().decode([String: CachedScopeEnvelope].self, from: data) else {
            scopesByKey = [:]
            return
        }
        scopesByKey = decoded
    }
}

/// Cached derived roster projection for `BotsTabView`, eliminating O(N²) dictionary scans,
/// repeated `BotRosterEntry.entries(from:)` passes, and per-render `UserDefaults` reads.
public struct BotsRosterProjection: Sendable, Equatable {
    public let botsByID: [String: BotRosterItem]
    public let sections: BotRosterSections
    public let hasWorkingBot: Bool
}

/// Bots tab presentation. Pins follow mobileBotPinned.ts and rosterSections in BotsTabScreen.tsx.
@Observable
@MainActor
public final class BotsViewModel {
    public let pinStore: any BotPinStore
    public let rosterCache: BotRosterDiskCache
    public var computerID: String {
        didSet {
            if computerID != oldValue {
                cachedPinnedIDs = nil
                cachedProjection = nil
                cachedOfflineFallback = nil
            }
        }
    }
    public private(set) var showAllUnpinned = false
    public private(set) var recoveryVisible = false
    /// Bumped on every pin write. The store is not observable, so views read this to redraw after a pin change
    /// (RN notifies its subscribers on every write, mobileBotPinned.ts:57).
    public private(set) var pinRevision = 0

    @ObservationIgnored private var cachedPinnedIDs: (computerID: String, revision: Int, ids: [String]?)?
    @ObservationIgnored private var cachedProjection: (
        bots: [BotRosterItem],
        computerID: String,
        pinRevision: Int,
        showAll: Bool,
        projection: BotsRosterProjection
    )?
    @ObservationIgnored private var cachedOfflineFallback: (scopeKey: String, machineIDs: [String], bots: [BotRosterItem])?
    @ObservationIgnored private var lastPersistedSignature: (scopeKey: String, bots: [BotRosterItem])?
    @ObservationIgnored internal var perfProjectionComputeCount: Int = 0

    public init(
        pinStore: any BotPinStore = UserDefaultsBotPinStore(),
        rosterCache: BotRosterDiskCache = BotRosterDiskCache(),
        computerID: String = ""
    ) {
        self.pinStore = pinStore
        self.rosterCache = rosterCache
        self.computerID = computerID
    }

    /// Persists the last non-empty live bot roster for offline/cold-start hydration.
    public func recordLiveRoster(_ bots: [BotRosterItem], now: Date = Date()) {
        guard !bots.isEmpty else { return }
        let scope = computerID
        if let lastPersistedSignature,
           lastPersistedSignature.scopeKey == scope,
           lastPersistedSignature.bots == bots {
            return
        }
        lastPersistedSignature = (scopeKey: scope, bots: bots)
        cachedOfflineFallback = nil
        rosterCache.save(bots: bots, scopeKey: scope, now: now)
    }

    /// Returns persisted offline-sanitized bots when the live workspace has not yet hydrated (`0/21` cold start).
    public func cachedOfflineBots(for machines: [MachineSummary], now: Date = Date()) -> [BotRosterItem] {
        let machineIDs = machines.map(\.id)
        let scope = computerID
        if let cachedOfflineFallback,
           cachedOfflineFallback.scopeKey == scope,
           cachedOfflineFallback.machineIDs == machineIDs {
            return cachedOfflineFallback.bots
        }
        let loaded = rosterCache.loadOfflineBots(scopeKey: scope, machines: machines, now: now)
        cachedOfflineFallback = (scopeKey: scope, machineIDs: machineIDs, bots: loaded)
        return loaded
    }

    private func resolvedPinnedIDs() -> [String]? {
        if let cachedPinnedIDs,
           cachedPinnedIDs.computerID == computerID,
           cachedPinnedIDs.revision == pinRevision {
            return cachedPinnedIDs.ids
        }
        let ids = pinStore.pinnedIDs(for: computerID)
        cachedPinnedIDs = (computerID: computerID, revision: pinRevision, ids: ids)
        return ids
    }

    public func rosterProjection(for bots: [BotRosterItem]) -> BotsRosterProjection {
        let rev = pinRevision
        let showAll = showAllUnpinned
        let currentComputerID = computerID
        if let cachedProjection,
           cachedProjection.computerID == currentComputerID,
           cachedProjection.pinRevision == rev,
           cachedProjection.showAll == showAll,
           cachedProjection.bots == bots {
            return cachedProjection.projection
        }
        perfProjectionComputeCount &+= 1
        var botsByID: [String: BotRosterItem] = [:]
        botsByID.reserveCapacity(bots.count)
        var hasWorking = false
        for bot in bots {
            if botsByID[bot.id] == nil {
                botsByID[bot.id] = bot
            }
            if bot.activityState == .working {
                hasWorking = true
            }
        }
        let entries = BotRosterEntry.entries(from: bots)
        let sections = BotRosterSections.resolve(
            entries: entries,
            customPinnedIds: resolvedPinnedIDs(),
            showAll: showAll
        )
        let projection = BotsRosterProjection(
            botsByID: botsByID,
            sections: sections,
            hasWorkingBot: hasWorking
        )
        cachedProjection = (
            bots: bots,
            computerID: currentComputerID,
            pinRevision: rev,
            showAll: showAll,
            projection: projection
        )
        return projection
    }

    public func sections(for bots: [BotRosterItem]) -> BotRosterSections {
        rosterProjection(for: bots).sections
    }

    public func pin(botID: String, in bots: [BotRosterItem]) {
        let entries = BotRosterEntry.entries(from: bots)
        guard entries.contains(where: { $0.id == botID && $0.kind == .member }) else { return }
        let live = Set(entries.map(\.id))
        let defaults = BotRosterSections.resolve(entries: entries, customPinnedIds: nil, showAll: false).defaultPinnedIds
        var base = (resolvedPinnedIDs() ?? defaults).filter { live.contains($0) }
        guard !base.contains(botID) else { return }
        base.append(botID)
        let saved = Array(base.prefix(BotRosterSections.maxPinnedBots))
        pinStore.setPinnedIDs(saved, for: computerID)
        pinRevision += 1
        cachedPinnedIDs = (computerID: computerID, revision: pinRevision, ids: saved)
        cachedProjection = nil
    }

    public func unpin(botID: String, in bots: [BotRosterItem]) {
        let entries = BotRosterEntry.entries(from: bots)
        guard entries.contains(where: { $0.id == botID && $0.kind == .member }) else { return }
        let live = Set(entries.map(\.id))
        let defaults = BotRosterSections.resolve(entries: entries, customPinnedIds: nil, showAll: false).defaultPinnedIds
        let base = (resolvedPinnedIDs() ?? defaults).filter { live.contains($0) && $0 != botID }
        pinStore.setPinnedIDs(base, for: computerID)
        pinRevision += 1
        cachedPinnedIDs = (computerID: computerID, revision: pinRevision, ids: base)
        cachedProjection = nil
    }

    public func toggleShowAll() {
        showAllUnpinned.toggle()
    }

    public func armRecovery(delaySeconds: Int?, using scheduler: any BotsRecoveryScheduling) {
        recoveryVisible = false
        scheduler.cancel()
        guard let delaySeconds else { return }
        scheduler.schedule(afterSeconds: delaySeconds) { [weak self] in
            self?.recoveryVisible = true
        }
    }
}
