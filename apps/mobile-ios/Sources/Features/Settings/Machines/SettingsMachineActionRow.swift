import SwiftUI

/// One full-width action row on Machine detail: Reconnect, Remove and Add route
/// (RN SettingsEnvironmentDetailRouteScreen.tsx SettingsActionRow).
/// A row that is one button keeps List's default button style, so the whole cell takes the tap; a plain style left
/// only the label tappable (device finding on 436a59e9fe8b). The Machines pages follow the same rule.
struct SettingsMachineActionRow: View {
    @Environment(\.goatPalette) private var palette
    let title: String
    let systemImage: String
    var destructive = false
    let accessibilityLabel: String
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Label(title, systemImage: systemImage)
                .font(.body)
                .foregroundStyle(destructive ? palette.danger.color : palette.foreground.color)
        }
        .accessibilityLabel(accessibilityLabel)
    }
}
