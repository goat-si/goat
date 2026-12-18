import Foundation
import Observation

/// Presentation ViewModel for the Bots tab (search, `OwnedAgentsOnly` filter, live status counts,
/// and quick-prompt thread launch).
@Observable
@MainActor
public final class BotsViewModel {
    public var searchQuery: String = ""
    public var ownedAgentsOnly: Bool = false

    public var launchingBot: BotRosterItem?
    public var quickPromptText: String = ""
    public var selectedModelID: String?
    public private(set) var quickLaunchState: BotQuickLaunchState = .idle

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

    public func activeWorkingCount(in bots: [BotRosterItem]) -> Int {
        bots.filter { $0.activityState == .working }.count
    }

    public func scheduledCount(in bots: [BotRosterItem]) -> Int {
        bots.filter { $0.scheduleSummary?.isEnabled == true }.count
    }

    public func beginQuickLaunch(for bot: BotRosterItem) {
        launchingBot = bot
        quickPromptText = ""
        selectedModelID = nil
        quickLaunchState = .idle
    }

    public func submitQuickLaunch(using client: any GoatCoreClientProtocol) async -> ThreadSummary? {
        guard let bot = launchingBot else { return nil }
        let trimmed = quickPromptText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            quickLaunchState = .failed("Enter a prompt to launch \(bot.name).")
            return nil
        }
        quickLaunchState = .launching
        do {
            let thread = try await client.launchBotPrompt(
                botID: bot.id,
                prompt: trimmed,
                modelID: selectedModelID
            )
            quickLaunchState = .launched(thread)
            launchingBot = nil
            quickPromptText = ""
            return thread
        } catch {
            quickLaunchState = .failed(error.localizedDescription)
            return nil
        }
    }
}
