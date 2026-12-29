import SwiftUI

/// The pin switch on a bot's own page. The long press and the swipe of the list cannot be seen, this can.
struct BotPinSwitch: Equatable {
    var isPinned: Bool
    /// How many bots are pinned when there is no room for this one.
    var fullAt: Int?

    var canChange: Bool { isPinned || fullAt == nil }
}

extension BotsViewModel {
    /// The computer whose pins the Bots tab shows.
    static func shownComputerID(in workspace: WorkspaceViewModel) -> String {
        workspace.fleetUI.selectedEnvironmentId ?? workspace.snapshot?.activeMachine?.id ?? ""
    }

    /// The bots the tab lists: the live ones, else the saved ones of paired computers.
    func listedBots(in workspace: WorkspaceViewModel) -> [BotRosterItem] {
        let machines = workspace.snapshot?.machines ?? []
        var bots = workspace.snapshot?.bots ?? []
        if bots.isEmpty {
            let pairedIDs = Set(machines.map(\.id))
            bots = preloadedOfflineBots.filter { pairedIDs.contains($0.machineID) }.withReach(of: machines)
        }
        return BotsRosterScope.filtered(bots, selectedMachineID: workspace.fleetUI.selectedEnvironmentId)
    }

    /// The Bots tab may not have been shown yet, for example after a notification opened a chat.
    func prepareForPinSwitch(in workspace: WorkspaceViewModel) {
        computerID = Self.shownComputerID(in: workspace)
        guard workspace.snapshot?.bots.isEmpty != false, let machines = workspace.snapshot?.machines, !machines.isEmpty else { return }
        Task { await preloadOfflineBotsIfNeeded(for: machines) }
    }

    /// Nil for a bot whose place cannot change: the main bot, a hidden one, or one the tab does not list.
    func pinSwitch(for bot: GoatBotFullBot, in workspace: WorkspaceViewModel) -> BotPinSwitch? {
        let bots = listedBots(in: workspace)
        guard let entry = pinEntry(for: bot, in: bots) else { return nil }
        let sections = sections(for: bots)
        if sections.pinned.contains(entry) { return BotPinSwitch(isPinned: true) }
        guard sections.unpinned.contains(entry) else { return nil }
        return BotPinSwitch(isPinned: false, fullAt: sections.canPinMore ? nil : sections.pinned.count)
    }

    func setPinned(_ pinned: Bool, bot: GoatBotFullBot, in workspace: WorkspaceViewModel) {
        let bots = listedBots(in: workspace)
        guard let entry = pinEntry(for: bot, in: bots) else { return }
        if pinned { pin(botID: entry.id, in: bots) } else { unpin(botID: entry.id, in: bots) }
    }

    private func pinEntry(for bot: GoatBotFullBot, in bots: [BotRosterItem]) -> BotRosterEntry? {
        let projection = rosterProjection(for: bots)
        let id = HostScopedThreadID.rawThreadID(from: bot.id)
        let machineID = HostScopedThreadID.parse(bot.id)?.environmentID ?? bot.machineID
        let sections = projection.sections
        let named = (sections.pinned + sections.unpinned).filter { entry in
            entry.kind == .member && projection.botsByID[entry.id].map { HostScopedThreadID.rawThreadID(from: $0.id) == id } == true
        }
        // A Hub can answer for a bot from another computer than the one that lists it.
        return named.first { projection.botsByID[$0.id]?.machineID == machineID } ?? (bot.isHubHosted && named.count == 1 ? named.first : nil)
    }
}

struct BotPinSwitchRow: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let pin: BotPinSwitch
    let onChange: (Bool) -> Void

    var body: some View {
        let locale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        Toggle(isOn: Binding(get: { pin.isPinned }, set: { onChange($0) })) {
            VStack(alignment: .leading, spacing: 2) {
                Label(BotL10n.pinToTop(locale), systemImage: "pin")
                    .font(.subheadline.weight(.medium))
                    .foregroundStyle(palette.foreground.color)
                Text(pin.fullAt.map { BotL10n.pinsFull($0, locale) } ?? BotL10n.pinToTopDetail(locale))
                    .font(.footnote)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .tint(palette.primary.color)
        .disabled(!pin.canChange)
        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
    }
}
