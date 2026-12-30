import SwiftUI

/// What a connection's channel limit is becoming before it is saved (ChannelCommonParts.tsx:620-632, 728-771).
struct SettingsChannelScopeDraft: Equatable {
    var scope: SettingsBotChannelScope
    private(set) var problem: String?

    init(_ saved: SettingsBotChannelScope) { scope = saved }

    /// Adds a typed channel. False leaves the text in place, with the reason.
    mutating func add(_ text: String, platform: SettingsBotChannelPlatform) -> Bool {
        let typed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        let id = platform == .slack ? typed.uppercased() : typed
        guard !id.isEmpty else { return false }
        if platform == .slack, !SettingsSlackManifest.isValidChannelID(id) {
            problem = "Use a Slack channel ID that starts with C or G."
            return false
        }
        problem = scope.channelIDs.contains(id) ? "That channel is already chosen." : nil
        guard problem == nil else { return false }
        scope.channelIDs.append(id)
        return true
    }

    /// Slack takes no empty list: the bot would hear nothing at all.
    mutating func isReadyToSave(platform: SettingsBotChannelPlatform) -> Bool {
        problem = platform == .slack && scope.isListed && scope.channelIDs.isEmpty ? "Choose at least one channel." : nil
        return problem == nil
    }
}

/// All channels, or only the chosen ones.
struct SettingsChannelScopeEditor: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable var model: SettingsBotChannelsModel
    let connection: SettingsBotChannelConnection
    let saved: SettingsBotChannelScope
    @State private var draft: SettingsChannelScopeDraft
    @State private var showChannelPicker = false
    @State private var channelOptions: [SettingsBotChannelScopeOption] = []
    @State private var channelLoadState: SettingsChannelRoutingLoadState = .idle

    init(model: SettingsBotChannelsModel, connection: SettingsBotChannelConnection, saved: SettingsBotChannelScope) {
        self.model = model
        self.connection = connection
        self.saved = saved
        _draft = State(initialValue: SettingsChannelScopeDraft(saved))
    }

    private var t: SettingsChannelsL10n { SettingsChannelsL10n(locale) }

    var body: some View {
        let busy = model.isBusy(platform: connection.platform, connectionID: connection.id)
        let isSaving = model.activeOperation(platform: connection.platform, connectionID: connection.id) == "scope"
        VStack(alignment: .leading, spacing: 10) {
            Text(t("Where this bot listens"))
                .font(.subheadline.weight(.medium))
                .foregroundStyle(palette.foreground.color)
            SettingsWrapFlowLayout(spacing: 8, lineSpacing: 8) {
                choice("All channels", isListed: false)
                choice("Chosen channels only", isListed: true)
            }
            if draft.scope.isListed { chosenChannels }
            if let problem = draft.problem {
                Text(t(problem)).font(.caption).foregroundStyle(palette.danger.color)
            }
            if draft.scope != saved {
                Button(action: save) {
                    SettingsPrimaryPillLabel(title: t(isSaving ? "Saving..." : "Save channels"), compact: true)
                }
                .opacity(busy ? 0.55 : 1)
            }
        }
        .buttonStyle(.settingsRowAction)
        .disabled(busy)
        .onChange(of: saved) { _, saved in draft = SettingsChannelScopeDraft(saved) }
        .sheet(isPresented: $showChannelPicker) {
            SettingsChannelRoutingPickerSheet(
                kind: .channel,
                channels: channelOptions,
                state: channelLoadState,
                retry: loadChannelOptions,
                onSelect: { id, _ in
                    _ = draft.add(id, platform: connection.platform)
                    showChannelPicker = false
                },
                onTypedID: { id in
                    _ = draft.add(id, platform: connection.platform)
                }
            )
        }
    }

    private func choice(_ title: String, isListed: Bool) -> some View {
        let isSelected = draft.scope.isListed == isListed
        return Button { draft.scope.isListed = isListed } label: {
            SettingsOutlinedPillLabel(title: t(title), selected: isSelected, compact: true)
        }
        .accessibilityAddTraits(isSelected ? .isSelected : [])
    }

    @ViewBuilder private var chosenChannels: some View {
        if draft.scope.channelIDs.isEmpty {
            Text(t("No channel is chosen yet, so the bot hears nothing here."))
                .font(.caption)
                .foregroundStyle(palette.foregroundMuted.color)
                .fixedSize(horizontal: false, vertical: true)
        }
        ForEach(draft.scope.channelIDs.uniqued(), id: \.self) { id in
            HStack {
                VStack(alignment: .leading, spacing: 2) {
                    Text(channelOptions.first(where: { $0.id == id })?.name ?? id)
                        .font(.caption)
                        .foregroundStyle(palette.foreground.color)
                    if channelOptions.contains(where: { $0.id == id }) {
                        Text(id).font(.caption.monospaced()).foregroundStyle(palette.foregroundMuted.color)
                    }
                }
                Spacer(minLength: 8)
                Button { draft.scope.channelIDs.removeAll { $0 == id } } label: {
                    SettingsOutlinedPillLabel(title: t("Remove"), compact: true)
                }
            }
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

    private func save() {
        guard draft.isReadyToSave(platform: connection.platform) else { return }
        let scope = draft.scope
        Task { await model.run(.setScope(platform: connection.platform, connectionID: connection.id, scope: scope)) }
    }

    private func loadChannelOptions() {
        channelLoadState = .loading
        Task {
            do {
                channelOptions = try await model.loadChannelScopes(platform: connection.platform, connectionID: connection.id)
                channelLoadState = .loaded
            } catch {
                channelLoadState = .failed
            }
        }
    }
}
