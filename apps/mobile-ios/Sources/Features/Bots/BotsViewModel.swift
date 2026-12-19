import Foundation
import Observation

/// Presentation ViewModel for the Bots tab (RN pinned faces + flat `BotRow` list,
/// filter compatibility, live status counts, and quick-prompt thread launch).
@Observable
@MainActor
public final class BotsViewModel {
    public static let maxPinnedBots: Int = 6

    public var searchQuery: String = ""
    public var ownedAgentsOnly: Bool = false
    /// Custom pinned member IDs (nil uses RN default: main bot pinned first so remaining bots appear as flat rows).
    public var customPinnedBotIDs: [String]?

    public var launchingBot: BotRosterItem?
    public var quickPromptText: String = ""
    public var selectedModelID: String?
    public private(set) var quickLaunchState: BotQuickLaunchState = .idle
    private var quickLaunchGeneration: UInt64 = 0

    public init() {}

    public func filteredBots(from bots: [BotRosterItem]) -> [BotRosterItem] {
        let ownershipFiltered = ownedAgentsOnly ? bots.filter(\.isOwnedAgent) : bots
        let trimmed = searchQuery.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return ownershipFiltered }
        return ownershipFiltered.filter {
            $0.name.localizedCaseInsensitiveContains(trimmed)
                || $0.roleSummary.localizedCaseInsensitiveContains(trimmed)
                || $0.machineName.localizedCaseInsensitiveContains(trimmed)
                || ($0.scheduleSummary?.cadenceLabel.localizedCaseInsensitiveContains(trimmed) ?? false)
        }
    }

    /// Resolves the primary/main bot ID (leads the pinned face grid).
    public func mainBotID(in bots: [BotRosterItem]) -> String? {
        bots.first(where: { $0.id == "bot-main" })?.id ?? bots.first?.id
    }

    /// Pinned bots shown in the RN `66x66` face grid (main bot always leads; max 6).
    public func pinnedBots(from bots: [BotRosterItem]) -> [BotRosterItem] {
        guard !bots.isEmpty else { return [] }
        let mainID = mainBotID(in: bots)
        let allowedIDs: [String]
        if let customPinnedBotIDs {
            var ordered: [String] = []
            if let mainID { ordered.append(mainID) }
            for id in customPinnedBotIDs where id != mainID && !ordered.contains(id) {
                ordered.append(id)
            }
            allowedIDs = Array(ordered.prefix(Self.maxPinnedBots))
        } else {
            allowedIDs = mainID.map { [$0] } ?? []
        }
        let byID = Dictionary(bots.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        return allowedIDs.compactMap { byID[$0] }
    }

    /// Resolves the main GOAT bot specifically for the RN Muse Dock `"Message GOAT"` action
    /// (`WorkspaceMuseDock.tsx:158-164`). Never falls back to an unrelated member bot such as Reviewer.
    public func resolveMainBot(in snapshot: WorkspaceSnapshot?) -> BotRosterItem? {
        guard let bots = snapshot?.bots, !bots.isEmpty else { return nil }
        return bots.first(where: { $0.id == "bot-main" })
            ?? bots.first(where: { $0.name.caseInsensitiveCompare("GOAT") == .orderedSame })
    }

    /// Remaining unpinned bots rendered as RN flat `BotRow`s under the `"Bots"` section header.
    public func unpinnedBots(from bots: [BotRosterItem]) -> [BotRosterItem] {
        let pinnedIDs = Set(pinnedBots(from: bots).map(\.id))
        let unpinned = bots.filter { !pinnedIDs.contains($0.id) }
        // RN priority: bots that need you surface first, then remaining bots in stable order.
        let needsYou = unpinned.filter { $0.needsYou || $0.activityState == .needsAttention }
        let rest = unpinned.filter { !$0.needsYou && $0.activityState != .needsAttention }
        return needsYou + rest
    }

    public func togglePin(botID: String, in bots: [BotRosterItem]) {
        guard botID != mainBotID(in: bots) else { return }
        let current = pinnedBots(from: bots).map(\.id).filter { $0 != mainBotID(in: bots) }
        if current.contains(botID) {
            customPinnedBotIDs = current.filter { $0 != botID }
        } else if current.count + 1 < Self.maxPinnedBots {
            customPinnedBotIDs = current + [botID]
        }
    }

    public func activeWorkingCount(in bots: [BotRosterItem]) -> Int {
        bots.filter { $0.activityState == .working }.count
    }

    public func scheduledCount(in bots: [BotRosterItem]) -> Int {
        bots.filter { $0.scheduleSummary?.isEnabled == true }.count
    }

    /// Selects the preferred bot for the Bots header `+` quick-launch action, falling back
    /// to pairing only when no active host or bots exist.
    public func resolvePrimaryHeaderAction(snapshot: WorkspaceSnapshot?) -> BotsPrimaryHeaderAction {
        guard let snapshot, let activeMachine = snapshot.activeMachine, !snapshot.bots.isEmpty else {
            return .pairMachine
        }
        let primary = snapshot.bots.first(where: {
            $0.isOwnedAgent && ($0.machineName == activeMachine.name || $0.machineName == activeMachine.id)
        })
            ?? snapshot.bots.first(where: {
                $0.machineName == activeMachine.name || $0.machineName == activeMachine.id
            })
            ?? snapshot.bots.first(where: \.isOwnedAgent)
            ?? snapshot.bots[0]
        return .quickLaunch(primary)
    }

    public func beginQuickLaunch(for bot: BotRosterItem) {
        quickLaunchGeneration &+= 1
        launchingBot = bot
        quickPromptText = ""
        selectedModelID = nil
        quickLaunchState = .idle
    }

    public func cancelQuickLaunch() {
        if quickLaunchState == .launching {
            quickLaunchGeneration &+= 1
            quickLaunchState = .idle
        }
    }

    public func submitQuickLaunch(using client: any GoatCoreClientProtocol) async -> ThreadSummary? {
        guard quickLaunchState != .launching, let bot = launchingBot else { return nil }
        let trimmed = quickPromptText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            quickLaunchState = .failed("Enter a prompt to launch \(bot.name).")
            return nil
        }
        quickLaunchGeneration &+= 1
        let gen = quickLaunchGeneration
        quickLaunchState = .launching
        do {
            let thread = try await client.launchBotPrompt(
                botID: bot.id,
                prompt: trimmed,
                modelID: selectedModelID
            )
            guard gen == quickLaunchGeneration else { return nil }
            quickLaunchState = .launched(thread)
            launchingBot = nil
            quickPromptText = ""
            return thread
        } catch {
            guard gen == quickLaunchGeneration else { return nil }
            quickLaunchState = .failed(error.localizedDescription)
            return nil
        }
    }
}
