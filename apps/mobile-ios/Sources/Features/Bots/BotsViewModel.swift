import Foundation
import Observation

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
    public var computerID: String {
        didSet {
            if computerID != oldValue {
                cachedPinnedIDs = nil
                cachedProjection = nil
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
    @ObservationIgnored internal var perfProjectionComputeCount: Int = 0

    public init(pinStore: any BotPinStore = UserDefaultsBotPinStore(), computerID: String = "") {
        self.pinStore = pinStore
        self.computerID = computerID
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
        var base = (pinStore.pinnedIDs(for: computerID) ?? defaults).filter { live.contains($0) }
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
        let base = (pinStore.pinnedIDs(for: computerID) ?? defaults).filter { live.contains($0) && $0 != botID }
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
