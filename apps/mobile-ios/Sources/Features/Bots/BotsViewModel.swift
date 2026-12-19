import Foundation
import Observation

/// Bots tab presentation. Pins follow mobileBotPinned.ts and rosterSections in BotsTabScreen.tsx.
@Observable
@MainActor
public final class BotsViewModel {
    public let pinStore: any BotPinStore
    public var computerID: String
    public private(set) var showAllUnpinned = false
    public private(set) var recoveryVisible = false
    /// Bumped on every pin write. The store is not observable, so views read this to redraw after a pin change
    /// (RN notifies its subscribers on every write, mobileBotPinned.ts:57).
    public private(set) var pinRevision = 0

    public init(pinStore: any BotPinStore = UserDefaultsBotPinStore(), computerID: String = "") {
        self.pinStore = pinStore
        self.computerID = computerID
    }

    public func sections(for bots: [BotRosterItem]) -> BotRosterSections {
        _ = pinRevision
        return BotRosterSections.resolve(
            entries: BotRosterEntry.entries(from: bots),
            customPinnedIds: pinStore.pinnedIDs(for: computerID),
            showAll: showAllUnpinned
        )
    }

    public func pin(botID: String, in bots: [BotRosterItem]) {
        let entries = BotRosterEntry.entries(from: bots)
        guard entries.contains(where: { $0.id == botID && $0.kind == .member }) else { return }
        let live = Set(entries.map(\.id))
        let defaults = BotRosterSections.resolve(entries: entries, customPinnedIds: nil, showAll: false).defaultPinnedIds
        var base = (pinStore.pinnedIDs(for: computerID) ?? defaults).filter { live.contains($0) }
        guard !base.contains(botID) else { return }
        base.append(botID)
        pinStore.setPinnedIDs(Array(base.prefix(BotRosterSections.maxPinnedBots)), for: computerID)
        pinRevision += 1
    }

    public func unpin(botID: String, in bots: [BotRosterItem]) {
        let entries = BotRosterEntry.entries(from: bots)
        guard entries.contains(where: { $0.id == botID && $0.kind == .member }) else { return }
        let live = Set(entries.map(\.id))
        let defaults = BotRosterSections.resolve(entries: entries, customPinnedIds: nil, showAll: false).defaultPinnedIds
        let base = (pinStore.pinnedIDs(for: computerID) ?? defaults).filter { live.contains($0) && $0 != botID }
        pinStore.setPinnedIDs(base, for: computerID)
        pinRevision += 1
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
