import SwiftUI

/// Which of the bot's Slack tools the people writing to it may use. RN: MobileSlackChannelParts.tsx; web:
/// SlackWorkspaceTools.tsx, one per connected workspace.
struct SettingsSlackToolSection: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable var model: SettingsBotChannelsModel
    let saved: SettingsSlackToolOptIns
    let hasUserToken: Bool?
    let isSaving: Bool
    let connectionID: String?
    /// Inside a connection's own card the tools are one more part of it, so they draw no card of their own.
    var isNested = false
    let operation: (SettingsSlackToolOptIns) -> SettingsBotChannelOperation
    @State private var draft: SettingsSlackToolOptIns
    @State private var showChannelPicker = false
    @State private var channelOptions: [SettingsBotChannelScopeOption] = []
    @State private var channelLoadState: SettingsChannelRoutingLoadState = .idle
    @State private var validation: String?
    @State private var showManifest = false

    init(
        model: SettingsBotChannelsModel, saved: SettingsSlackToolOptIns, hasUserToken: Bool?, isSaving: Bool,
        connectionID: String? = nil,
        isNested: Bool = false, operation: @escaping (SettingsSlackToolOptIns) -> SettingsBotChannelOperation
    ) {
        self.model = model
        self.saved = saved
        self.hasUserToken = hasUserToken
        self.isSaving = isSaving
        self.connectionID = connectionID
        self.isNested = isNested
        self.operation = operation
        _draft = State(initialValue: saved)
    }

    private var t: SettingsChannelsL10n { SettingsChannelsL10n(locale) }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            VStack(alignment: .leading, spacing: 12) {
                Text(t("Agent tools"))
                    .font(.headline)
                    .foregroundStyle(palette.foreground.color)
                Text(t("These switches apply to people writing to the bot in Slack. Your GOAT conversations can use these tools; search still needs its opt-in and your user token."))
                    .font(.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                Toggle(t("Member lookup"), isOn: $draft.members).tint(palette.primary.color)
                Text(t("Let people in Slack look up members.")).font(.caption).foregroundStyle(palette.foregroundMuted.color)
                Toggle(t("Channel history"), isOn: $draft.history).tint(palette.primary.color)
                Text(t("Let people in Slack read the channels you allow.")).font(.caption).foregroundStyle(palette.foregroundMuted.color)
                if draft.history {
                    if draft.historyChannelIDs.isEmpty {
                        Text(t("Add at least one channel. History stays off until a channel is allowed."))
                            .font(.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                    ForEach(draft.historyChannelIDs.uniqued(), id: \.self) { id in
                        HStack {
                            VStack(alignment: .leading, spacing: 2) {
                                Text(channelOptions.first(where: { $0.id == id })?.name ?? id)
                                    .font(.caption)
                                if channelOptions.contains(where: { $0.id == id }) {
                                    Text(id).font(.caption.monospaced()).foregroundStyle(palette.foregroundMuted.color)
                                }
                            }
                            Spacer()
                            Button {
                                draft.historyChannelIDs.removeAll { $0 == id }
                            } label: {
                                SettingsOutlinedPillLabel(title: t("Remove"), compact: true)
                            }
                        }
                        .buttonStyle(.settingsRowAction)
                    }
                    Button {
                        showChannelPicker = true
                        loadChannelOptions()
                    } label: {
                        SettingsOutlinedPillLabel(title: SettingsChannelRoutingL10n.channelPickerTitle(locale), compact: false)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .accessibilityLabel(SettingsChannelRoutingL10n.channelPickerTitle(locale))
                }
                if let validation {
                    Text(t(validation)).font(.caption).foregroundStyle(palette.danger.color)
                }
                Toggle(t("Search"), isOn: $draft.search).tint(palette.primary.color)
                Text(t("Allow Slack search. This switch and your user token are required in your GOAT conversations too."))
                    .font(.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                if draft.search {
                    Text(t(hasUserToken == true ? "A user token is saved on the computer." : "Search needs a user token. Add it in the GOAT desktop app: Settings › Channels › Slack."))
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
                Text(t("New permissions work after you add them to your Slack app and reinstall it. The manifest includes the tools turned on above."))
                    .font(.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                SettingsWrapFlowLayout(spacing: 8, lineSpacing: 8) {
                    Button {
                        Task { await model.run(operation(draft)) }
                    } label: {
                        SettingsPrimaryPillLabel(title: t(isSaving ? "Saving..." : "Save tools"), compact: true)
                    }
                    .disabled(model.busy || draft == saved)
                    .opacity(model.busy || draft == saved ? 0.5 : 1)

                    Button {
                        showManifest.toggle()
                    } label: {
                        SettingsOutlinedPillLabel(
                            title: t(showManifest ? "Hide the Slack app manifest" : "Show the Slack app manifest with these permissions"),
                            compact: true
                        )
                    }
                }
            }
            .modifier(SettingsOptionalPanelCard(isShown: !isNested))
            .buttonStyle(.settingsRowAction)
            .disabled(model.busy)

            if showManifest {
                SettingsSlackManifestSection(options: draft)
            }
        }
        .onChange(of: saved) { _, saved in draft = saved }
        .sheet(isPresented: $showChannelPicker) {
            SettingsChannelRoutingPickerSheet(
                kind: .channel,
                channels: channelOptions,
                state: channelLoadState,
                retry: loadChannelOptions,
                onSelect: { id, _ in addHistoryChannel(id) },
                onTypedID: { id in addHistoryChannel(id) }
            )
        }
    }

    private func addHistoryChannel(_ rawID: String) {
        let id = SettingsChannelRoutingSelection.typedID(rawID, platform: .slack) ?? ""
        guard SettingsSlackManifest.isValidChannelID(id) else {
            validation = "Use a Slack channel ID that starts with C or G."
            return
        }
        if !draft.historyChannelIDs.contains(id) { draft.historyChannelIDs.append(id) }
        validation = nil
        showChannelPicker = false
    }

    private func loadChannelOptions() {
        // An older computer has no connection to list channels from. The typed ID is the way there.
        guard let connectionID else {
            channelLoadState = .loaded
            return
        }
        channelLoadState = .loading
        Task {
            do {
                channelOptions = try await model.loadChannelScopes(platform: .slack, connectionID: connectionID)
                channelLoadState = .loaded
            } catch {
                channelLoadState = .failed
            }
        }
    }
}

private struct SettingsOptionalPanelCard: ViewModifier {
    @Environment(\.goatPalette) private var palette
    let isShown: Bool

    func body(content: Content) -> some View {
        if isShown { content.settingsPanelCard(palette) } else { content }
    }
}
