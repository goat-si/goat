import SwiftUI

public struct SettingsBotChannelScopeOption: Identifiable, Equatable, Sendable {
    public let id: String
    public let name: String
    public let isPrivate: Bool
    public let isMember: Bool
    public let kind: String?

    public init(id: String, name: String, isPrivate: Bool = false, isMember: Bool = false, kind: String? = nil) {
        self.id = id
        self.name = name
        self.isPrivate = isPrivate
        self.isMember = isMember
        self.kind = kind
    }
}

public struct SettingsBotChannelBotOption: Identifiable, Equatable, Sendable {
    public let id: String
    public let name: String

    public init(id: String, name: String) {
        self.id = id
        self.name = name
    }
}

enum SettingsChannelRoutingPickerKind: Equatable {
    case channel
    case bot
}

enum SettingsChannelRoutingLoadState: Equatable {
    case idle
    case loading
    case loaded
    case failed
}

enum SettingsChannelRoutingSelection {
    static func typedID(_ raw: String, platform: SettingsBotChannelPlatform) -> String? {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        return platform == .slack ? trimmed.uppercased() : trimmed
    }

    static func filtered(_ options: [SettingsBotChannelScopeOption], query: String) -> [SettingsBotChannelScopeOption] {
        let needle = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !needle.isEmpty else { return options }
        return options.filter { option in
            option.name.localizedCaseInsensitiveContains(needle) || option.id.localizedCaseInsensitiveContains(needle)
        }
    }

    static func filtered(_ options: [SettingsBotChannelBotOption], query: String) -> [SettingsBotChannelBotOption] {
        let needle = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !needle.isEmpty else { return options }
        return options.filter { option in
            option.name.localizedCaseInsensitiveContains(needle) || option.id.localizedCaseInsensitiveContains(needle)
        }
    }
}

struct SettingsChannelRoutingPickerSheet: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let kind: SettingsChannelRoutingPickerKind
    let channels: [SettingsBotChannelScopeOption]
    let bots: [SettingsBotChannelBotOption]
    let state: SettingsChannelRoutingLoadState
    let errorMessage: String?
    let initialID: String
    let retry: () -> Void
    let onSelect: (String, String?) -> Void
    let onTypedID: (String) -> Void
    @State private var query = ""
    @State private var typedID: String

    init(
        kind: SettingsChannelRoutingPickerKind,
        channels: [SettingsBotChannelScopeOption] = [],
        bots: [SettingsBotChannelBotOption] = [],
        state: SettingsChannelRoutingLoadState,
        errorMessage: String? = nil,
        initialID: String = "",
        retry: @escaping () -> Void,
        onSelect: @escaping (String, String?) -> Void,
        onTypedID: @escaping (String) -> Void
    ) {
        self.kind = kind
        self.channels = channels
        self.bots = bots
        self.state = state
        self.errorMessage = errorMessage
        self.initialID = initialID
        self.retry = retry
        self.onSelect = onSelect
        self.onTypedID = onTypedID
        _typedID = State(initialValue: initialID)
    }

    private var isBot: Bool { kind == .bot }
    private var filteredChannels: [SettingsBotChannelScopeOption] { SettingsChannelRoutingSelection.filtered(channels, query: query) }
    private var filteredBots: [SettingsBotChannelBotOption] { SettingsChannelRoutingSelection.filtered(bots, query: query) }

    var body: some View {
        NavigationStack {
            VStack(alignment: .leading, spacing: 12) {
                TextField(SettingsChannelRoutingL10n.searchPlaceholder(locale), text: $query)
                    .settingsBorderedInput(useScreenBackground: false)
                    .accessibilityLabel(SettingsChannelRoutingL10n.searchPlaceholder(locale))

                if state == .loading {
                    ProgressView(SettingsChannelRoutingL10n.loading(locale))
                        .frame(maxWidth: .infinity, alignment: .center)
                        .padding(.vertical, 18)
                } else if state == .failed {
                    VStack(alignment: .leading, spacing: 8) {
                        Text(errorMessage.map { SettingsChannelsL10n(locale)($0) } ?? (isBot ? SettingsChannelRoutingL10n.botListFailed(locale) : SettingsChannelRoutingL10n.channelListFailed(locale)))
                            .font(.subheadline)
                            .foregroundStyle(palette.danger.color)
                        Button(SettingsChannelRoutingL10n.retry(locale), action: retry)
                            .buttonStyle(.bordered)
                            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                    }
                }

                let hasOptions = isBot ? !filteredBots.isEmpty : !filteredChannels.isEmpty
                if state != .loading, hasOptions {
                    ScrollView {
                        LazyVStack(alignment: .leading, spacing: 4) {
                            if isBot {
                                ForEach(filteredBots) { option in
                                    optionButton(title: option.name, id: option.id) {
                                        onSelect(option.id, option.name)
                                    }
                                }
                            } else {
                                ForEach(filteredChannels) { option in
                                    optionButton(title: option.name, id: option.id) {
                                        onSelect(option.id, option.name)
                                    }
                                }
                            }
                        }
                    }
                } else if state == .loaded || state == .failed {
                    Text(SettingsChannelRoutingL10n.empty(locale, bot: isBot))
                        .font(.subheadline)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .fixedSize(horizontal: false, vertical: true)
                }

                VStack(alignment: .leading, spacing: 8) {
                    TextField(SettingsChannelRoutingL10n.typedIDPlaceholder(locale, bot: isBot), text: $typedID)
                        .settingsBorderedInput(useScreenBackground: false)
                        #if os(iOS)
                        .textInputAutocapitalization(.never)
                        #endif
                        .autocorrectionDisabled()
                    Button {
                        let value = typedID.trimmingCharacters(in: .whitespacesAndNewlines)
                        guard !value.isEmpty else { return }
                        onTypedID(value)
                        dismiss()
                    } label: {
                        SettingsOutlinedPillLabel(title: SettingsChannelRoutingL10n.useTypedID(locale), compact: true)
                    }
                    .disabled(typedID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
                .padding(.top, 4)
            }
            .padding(20)
            .background(palette.sheet.color)
            .navigationTitle(isBot ? SettingsChannelRoutingL10n.botPickerTitle(locale) : SettingsChannelRoutingL10n.channelPickerTitle(locale))
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button(GoatL10n.string(.actionCancel, locale: locale)) { dismiss() } }
            }
        }
    }

    private func optionButton(title: String, id: String, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(title).foregroundStyle(palette.foreground.color)
                    Text(id).font(.caption.monospaced()).foregroundStyle(palette.foregroundMuted.color)
                }
                Spacer(minLength: 8)
                Image(systemName: "chevron.right")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .contentShape(Rectangle())
        }
        .buttonStyle(.settingsRowAction)
        .accessibilityLabel("\(title), \(id)")
    }
}
