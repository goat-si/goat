import SwiftUI

/// One full-width action row on Machine detail: Reconnect, Remove and Add route
/// (RN SettingsEnvironmentDetailRouteScreen.tsx SettingsActionRow).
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
        .buttonStyle(.plain)
        .accessibilityLabel(accessibilityLabel)
    }
}
