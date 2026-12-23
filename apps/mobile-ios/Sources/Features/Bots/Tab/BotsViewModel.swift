import Foundation
import Observation

/// Bounded 7-day persisted bot roster cache matching RN `keptSummaryPersistence.ts` / `keptSummaryStore.ts:17`
/// so cold launch (`0/21` connecting) and offline states immediately display the last known bot roster
/// instead of a blank screen above the offline strip.
public final class BotRosterDiskCache: @unchecked Sendable {
    public static let shared = BotRosterDiskCache()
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
    private let ioQueue = DispatchQueue(label: "si.goat.native.bot-roster-cache", qos: .utility)
    private var scopesByKey: [String: CachedScopeEnvelope]?
    private let rustSessionStore = RustBotSessionStoreBridge()

    public init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
    }

    public func save(bots: [BotRosterItem], scopeKey: String, now: Date = Date()) {
        guard !bots.isEmpty else { return }
        let normalizedKey = Self.normalizeScopeKey(scopeKey)
        let nowMs = Int64(now.timeIntervalSince1970 * 1_000)
        // Never invoke Rust `BotSessionStoreHandle` FFI synchronously on MainActor (`P1-6`).
        ioQueue.async { [rustSessionStore] in
            _ = rustSessionStore.hydrateHotShellBots(
                scopeKey: normalizedKey,
                bots: bots,
                nowMs: nowMs
            )
        }
        persistToDefaults(bots: bots, normalizedKey: normalizedKey, now: now)
    }

    /// Persists the bot roster and hydrates Rust `BotSessionStoreHandle` strictly off MainActor (`P1-6`).
    public func saveAsync(bots: [BotRosterItem], scopeKey: String, now: Date = Date()) {
        guard !bots.isEmpty else { return }
        let normalizedKey = Self.normalizeScopeKey(scopeKey)
        let nowMs = Int64(now.timeIntervalSince1970 * 1_000)
        ioQueue.async { [self] in
            _ = self.rustSessionStore.hydrateHotShellBots(
                scopeKey: normalizedKey,
                bots: bots,
                nowMs: nowMs
            )
            self.persistToDefaults(bots: bots, normalizedKey: normalizedKey, now: now)
        }
    }

    /// Loads offline-sanitized cached bots strictly off MainActor (`P1-6`).
    public func loadOfflineBotsAsync(
        scopeKey: String,
        machines: [MachineSummary],
        now: Date = Date()
    ) async -> [BotRosterItem] {
        guard !machines.isEmpty else { return [] }
        return await withCheckedContinuation { continuation in
            ioQueue.async { [self] in
                let loaded = self.loadOfflineBots(scopeKey: scopeKey, machines: machines, now: now)
                continuation.resume(returning: loaded)
            }
        }
    }

    /// Forgets the saved names, roles and faces of one computer's bots, for a computer that was revoked or removed.
    /// Other computers keep theirs. A roster saved after this call counts as new.
    public func removeMachine(_ environmentID: String) {
        guard !environmentID.isEmpty else { return }
        dropBots(of: environmentID)
        // A save that was already on its way finishes first and is cleaned too.
        ioQueue.async { [self] in dropBots(of: environmentID) }
    }

    private func dropBots(of environmentID: String) {
        lock.withLock {
            ensureLoadedLocked()
            let kept = (scopesByKey ?? [:]).compactMapValues { scope -> CachedScopeEnvelope? in
                let bots = scope.bots.filter { $0.machineID != environmentID }
                return bots.isEmpty ? nil : CachedScopeEnvelope(savedAt: scope.savedAt, bots: bots)
            }
            scopesByKey = kept
            // Written every time: an older save may have reached the disk after the memory was already clean.
            if let encoded = try? JSONEncoder().encode(kept) { defaults.set(encoded, forKey: Self.storageKey) }
        }
    }

    /// Awaits completion of all queued off-MainActor cache writes (deterministic test hook).
    internal func waitForPendingIO() async {
        await withCheckedContinuation { continuation in
            ioQueue.async {
                continuation.resume()
            }
        }
    }

    /// The faces of every saved roster, off the main thread. Faces do not expire with the roster they came with.
    func loadKnownFaces() async -> [String: BotFaceDescriptor] {
        await withCheckedContinuation { continuation in
            ioQueue.async { [self] in
                continuation.resume(returning: lock.withLock {
                    ensureLoadedLocked()
                    return knownFacesLocked()
                })
            }
        }
    }

    private func knownFacesLocked() -> [String: BotFaceDescriptor] {
        var faces: [String: BotFaceDescriptor] = [:]
        for scope in (scopesByKey ?? [:]).values.sorted(by: { $0.savedAt < $1.savedAt }) {
            for bot in scope.bots { if let face = bot.face { faces[BotKnownFaces.key(bot.machineID, bot.id)] = face } }
        }
        return faces
    }

    private func persistToDefaults(bots: [BotRosterItem], normalizedKey: String, now: Date) {
        // A roster restored at launch has no faces. It must not wipe the ones saved with the last live roster.
        let known: [String: BotFaceDescriptor] = bots.allSatisfy { $0.face != nil } ? [:] : lock.withLock {
            ensureLoadedLocked()
            return knownFacesLocked()
        }
        let dtos = bots.map { bot in
            CachedBotDTO(
                id: bot.id,
                name: bot.name,
                roleSummary: bot.roleSummary,
                machineID: bot.machineID,
                activeThreadID: bot.activeThreadID,
                isOwnedAgent: bot.isOwnedAgent,
                face: bot.face ?? known[BotKnownFaces.key(bot.machineID, bot.id)]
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
    public let hiddenStore: any BotHiddenStore
    public let rosterCache: BotRosterDiskCache
    public var computerID: String {
        didSet {
            if computerID != oldValue {
                cachedPinnedIDs = nil
                cachedProjection = nil
                cachedOfflineFallback = nil
                offlinePreloadKey = nil
                preloadedOfflineBots = []
                hiddenOpen = false
            }
        }
    }
    public private(set) var showAllUnpinned = false
    /// Collapsible `"Hidden bots (N)"` fold state (RN `MobileBotRosterView.tsx:132`, default `false`).
    public private(set) var hiddenOpen = false
    public private(set) var hiddenRevision = 0
    public private(set) var recoveryVisible = false
    /// True while an in-place `Try again` refresh is running from `BotsPendingSkeleton` / `BotsConnectionCard`.
    public private(set) var isRetryingSync = false
    /// Offline-sanitized cached bots preloaded off MainActor for cold-start rendering (`P1-6`).
    public private(set) var preloadedOfflineBots: [BotRosterItem] = []
    /// Bumped on every pin write. The store is not observable, so views read this to redraw after a pin change
    /// (RN notifies its subscribers on every write, mobileBotPinned.ts:57).
    public private(set) var pinRevision = 0

    @ObservationIgnored private var cachedPinnedIDs: (computerID: String, revision: Int, ids: [String]?)?
    @ObservationIgnored private var cachedProjection: (
        bots: [BotRosterItem],
        computerID: String,
        pinRevision: Int,
        hiddenRevision: Int,
        showAll: Bool,
        projection: BotsRosterProjection
    )?
    @ObservationIgnored private var cachedOfflineFallback: (scopeKey: String, machineIDs: [String], bots: [BotRosterItem])?
    @ObservationIgnored private var offlinePreloadKey: (scopeKey: String, machineIDs: [String])?
    @ObservationIgnored private var offlinePreloadGeneration: UInt64 = 0
    /// Computers removed since the last preload began. What it reads may be from before.
    @ObservationIgnored private var forgottenDuringPreload: Set<String> = []
    @ObservationIgnored private var lastPersistedSignature: (scopeKey: String, bots: [BotRosterItem])?
    @ObservationIgnored internal var perfProjectionComputeCount: Int = 0

    public init(
        pinStore: any BotPinStore = UserDefaultsBotPinStore(),
        hiddenStore: any BotHiddenStore = UserDefaultsBotHiddenStore(),
        rosterCache: BotRosterDiskCache = .shared,
        computerID: String = ""
    ) {
        self.pinStore = pinStore
        self.hiddenStore = hiddenStore
        self.rosterCache = rosterCache
        self.computerID = computerID
        BotKnownFaces.shared.watch(self)
    }

    /// Lets go of the bots of a computer that was removed or that removed this phone. The saved rosters are clean already.
    func forgetMachine(_ environmentID: String) {
        forgottenDuringPreload.insert(environmentID)
        // The same roster has to be saved again when the computer comes back.
        lastPersistedSignature = nil
        cachedOfflineFallback = nil
        cachedProjection = nil
        let kept = preloadedOfflineBots.filter { $0.machineID != environmentID }
        if kept.count != preloadedOfflineBots.count { preloadedOfflineBots = kept }
    }

    /// Persists the last non-empty live bot roster for offline/cold-start hydration.
    public func recordLiveRoster(_ bots: [BotRosterItem], now: Date = Date()) {
        guard !bots.isEmpty else { return }
        BotKnownFaces.shared.record(bots)
        let scope = computerID
        if let lastPersistedSignature,
           lastPersistedSignature.scopeKey == scope,
           lastPersistedSignature.bots == bots {
            return
        }
        lastPersistedSignature = (scopeKey: scope, bots: bots)
        cachedOfflineFallback = nil
        offlinePreloadKey = nil
        rosterCache.save(bots: bots, scopeKey: scope, now: now)
    }

    /// Persists the live bot roster (JSON + UserDefaults + Rust FFI) strictly off MainActor (`P1-6`).
    public func recordLiveRosterAsync(_ bots: [BotRosterItem], now: Date = Date()) {
        guard !bots.isEmpty else { return }
        BotKnownFaces.shared.record(bots)
        let scope = computerID
        if let lastPersistedSignature,
           lastPersistedSignature.scopeKey == scope,
           lastPersistedSignature.bots == bots {
            return
        }
        lastPersistedSignature = (scopeKey: scope, bots: bots)
        cachedOfflineFallback = nil
        offlinePreloadKey = nil
        rosterCache.saveAsync(bots: bots, scopeKey: scope, now: now)
    }

    /// Performs an in-place workspace & bot roster refresh when the user taps `Try again` on the Bots tab.
    /// Never pushes a route or leaves the Bots tab; deduplicates concurrent taps.
    public func retrySync(
        using refresh: () async -> Void,
        machines: () -> [MachineSummary]
    ) async {
        guard !isRetryingSync else { return }
        isRetryingSync = true
        defer { isRetryingSync = false }
        offlinePreloadKey = nil
        cachedOfflineFallback = nil
        await refresh()
        let latestMachines = machines()
        if !latestMachines.isEmpty {
            await preloadOfflineBotsIfNeeded(for: latestMachines)
        }
    }

    /// Preloads offline-sanitized cached bots off MainActor so `BotsTabView` never decodes `UserDefaults` on MainActor.
    public func preloadOfflineBotsIfNeeded(for machines: [MachineSummary], now: Date = Date()) async {
        let machineIDs = machines.map(\.id)
        let scope = computerID
        if let offlinePreloadKey,
           offlinePreloadKey.scopeKey == scope,
           offlinePreloadKey.machineIDs == machineIDs {
            return
        }
        offlinePreloadGeneration &+= 1
        let gen = offlinePreloadGeneration
        forgottenDuringPreload = []
        let read = await rosterCache.loadOfflineBotsAsync(scopeKey: scope, machines: machines, now: now)
        guard !Task.isCancelled, gen == offlinePreloadGeneration, computerID == scope else { return }
        let loaded = read.filter { !forgottenDuringPreload.contains($0.machineID) }
        offlinePreloadKey = (scopeKey: scope, machineIDs: machineIDs)
        cachedOfflineFallback = (scopeKey: scope, machineIDs: machineIDs, bots: loaded)
        if preloadedOfflineBots != loaded {
            preloadedOfflineBots = loaded
        }
    }

    /// Returns persisted offline-sanitized bots when the live workspace has not yet hydrated (`0/21` cold start).
    public func cachedOfflineBots(for machines: [MachineSummary], now: Date = Date()) -> [BotRosterItem] {
        let machineIDs = machines.map(\.id)
        let scope = computerID
        if let cachedOfflineFallback,
           cachedOfflineFallback.scopeKey == scope,
           cachedOfflineFallback.machineIDs == machineIDs {
            return Self.facing(cachedOfflineFallback.bots, machines)
        }
        let loaded = rosterCache.loadOfflineBots(scopeKey: scope, machines: machines, now: now)
        cachedOfflineFallback = (scopeKey: scope, machineIDs: machineIDs, bots: loaded)
        return Self.facing(loaded, machines)
    }

    /// The saved bots of a computer that is being reached say so. The status is not part of what is saved.
    private static func facing(_ bots: [BotRosterItem], _ machines: [MachineSummary]) -> [BotRosterItem] {
        let connecting = Set(machines.filter { $0.status == .connecting }.map(\.id))
        guard !connecting.isEmpty else { return bots }
        return bots.map { bot in
            guard connecting.contains(bot.machineID) else { return bot }
            var bot = bot
            bot.faceFacts = BotFaceFacts(isConnecting: true)
            return bot
        }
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
        let hidRev = hiddenRevision
        let showAll = showAllUnpinned
        let currentComputerID = computerID
        if let cachedProjection,
           cachedProjection.computerID == currentComputerID,
           cachedProjection.pinRevision == rev,
           cachedProjection.hiddenRevision == hidRev,
           cachedProjection.showAll == showAll,
           cachedProjection.bots == bots {
            return cachedProjection.projection
        }
        perfProjectionComputeCount &+= 1
        let entries = BotRosterEntry.entries(from: bots)
        var botsByCanonical: [String: BotRosterItem] = [:]
        botsByCanonical.reserveCapacity(bots.count)
        var hasWorking = false
        for bot in bots {
            let key = "\(bot.machineID)::\(bot.id)"
            if botsByCanonical[key] == nil {
                botsByCanonical[key] = bot
            }
            if bot.activityState == .working {
                hasWorking = true
            }
        }
        var botsByID: [String: BotRosterItem] = [:]
        botsByID.reserveCapacity(entries.count)
        for entry in entries {
            let rawID = HostScopedThreadID.parse(entry.id)?.threadID ?? entry.id
            let key = "\(entry.machineID)::\(rawID)"
            if let matched = botsByCanonical[key] ?? bots.first(where: { entry.matches($0) }) {
                botsByID[entry.id] = matched
            }
        }
        let sections = BotRosterSections.resolve(
            entries: entries,
            customPinnedIds: resolvedPinnedIDs(),
            showAll: showAll,
            hiddenIDs: Set(hiddenStore.hiddenIDs(for: currentComputerID))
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
            hiddenRevision: hidRev,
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

    public func toggleHiddenBots() {
        hiddenOpen.toggle()
    }

    public func hide(botID: String, in bots: [BotRosterItem]) {
        let entries = BotRosterEntry.entries(from: bots)
        guard entries.contains(where: { $0.id == botID && $0.kind == .member }) else { return }
        var ids = hiddenStore.hiddenIDs(for: computerID)
        guard !ids.contains(botID) else { return }
        ids.append(botID)
        hiddenStore.setHiddenIDs(ids, for: computerID)
        hiddenRevision += 1
        cachedProjection = nil
    }

    public func unhide(botID: String) {
        var ids = hiddenStore.hiddenIDs(for: computerID)
        let before = ids.count
        ids.removeAll { $0 == botID }
        guard ids.count != before else { return }
        hiddenStore.setHiddenIDs(ids, for: computerID)
        hiddenRevision += 1
        cachedProjection = nil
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
