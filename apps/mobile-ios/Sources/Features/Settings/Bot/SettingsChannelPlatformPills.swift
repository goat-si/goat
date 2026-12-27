import SwiftUI

/// RN's Channels platform filter (SettingsChannelsRouteScreen.tsx:148-180): a wrapping row of pill tabs, All first.
/// The selected pill is filled with ink and labeled in the screen color; each pill is at least 44 pt and exposes its
/// selected state. Each pill has its own button style, so a tap on the list row background selects nothing.
struct SettingsChannelPlatformPills: View {
    struct Option: Equatable {
        let platform: SettingsBotChannelPlatform?
        let label: String
    }

    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let platforms: [SettingsBotChannelPlatform]
    let selection: SettingsBotChannelPlatform?
    let select: (SettingsBotChannelPlatform?) -> Void

    /// Pure, so it is not tied to the main actor the View conformance gives the type.
    nonisolated static func options(_ platforms: [SettingsBotChannelPlatform]) -> [Option] {
        [Option(platform: nil, label: "All")] + platforms.map { Option(platform: $0, label: $0.label) }
    }

    private var t: SettingsChannelsL10n { SettingsChannelsL10n(locale) }

    var body: some View {
        GoatBotWrapLayout(spacing: 8) {
            ForEach(Self.options(platforms), id: \.label) { option in
                pill(option, selected: option.platform == selection)
            }
        }
        .padding(.vertical, 4)
    }

    private func pill(_ option: Option, selected: Bool) -> some View {
        Button(t(option.label)) { select(option.platform) }
            .buttonStyle(SettingsChannelPillStyle(selected: selected, palette: palette))
            .fixedSize()
        .accessibilityLabel(t(option.label))
        .accessibilityAddTraits(selected ? [.isSelected] : [])
    }
}

/// One pill: label, fill, outline and hit shape share one frame.
private struct SettingsChannelPillStyle: ButtonStyle {
    let selected: Bool
    let palette: GoatColorPalette

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.subheadline.weight(.medium))
            .foregroundStyle(selected ? palette.screen.color : palette.foreground.color)
            .padding(.horizontal, 16)
            .frame(minWidth: 44)
            .frame(height: 44)
            .background(shape.fill(selected ? palette.foreground.color : palette.card.color))
            .overlay(shape.strokeBorder(selected ? Color.clear : palette.border.color, lineWidth: 1))
            .contentShape(shape)
            .opacity(configuration.isPressed ? 0.75 : 1)
    }

    /// RN rounded-full on a 44 pt pill.
    private var shape: RoundedRectangle { RoundedRectangle(cornerRadius: 22, style: .circular) }
}
