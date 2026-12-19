import SwiftUI

/// RN's Channels platform filter (SettingsChannelsRouteScreen.tsx:148-180): a wrapping row of pill tabs, All first.
/// The selected pill is filled with ink and labeled in the screen color; each pill is at least 44 pt and exposes its
/// selected state. The pills are borderless buttons, so a tap on the list row's background selects nothing.
struct SettingsChannelPlatformPills: View {
    struct Option: Equatable {
        let platform: SettingsBotChannelPlatform?
        let label: String
    }

    @Environment(\.goatPalette) private var palette
    let platforms: [SettingsBotChannelPlatform]
    let selection: SettingsBotChannelPlatform?
    let select: (SettingsBotChannelPlatform?) -> Void

    /// Pure, so it is not tied to the main actor the View conformance gives the type.
    nonisolated static func options(_ platforms: [SettingsBotChannelPlatform]) -> [Option] {
        [Option(platform: nil, label: "All")] + platforms.map { Option(platform: $0, label: $0.label) }
    }

    var body: some View {
        GoatBotWrapLayout(spacing: 8) {
            ForEach(Self.options(platforms), id: \.label) { option in
                pill(option, selected: option.platform == selection)
            }
        }
        .padding(.vertical, 4)
    }

    private func pill(_ option: Option, selected: Bool) -> some View {
        Button { select(option.platform) } label: {
            Text(option.label)
                .font(.subheadline.weight(.medium))
                .foregroundStyle(selected ? palette.screen.color : palette.foreground.color)
                .padding(.horizontal, 16)
                .frame(minWidth: 44, minHeight: 44)
                .background(Capsule().fill(selected ? palette.foreground.color : palette.card.color))
                .overlay(Capsule().strokeBorder(selected ? Color.clear : palette.border.color, lineWidth: 1))
                .contentShape(Capsule())
        }
        .buttonStyle(.borderless)
        .accessibilityLabel(option.label)
        .accessibilityAddTraits(selected ? [.isSelected] : [])
    }
}
