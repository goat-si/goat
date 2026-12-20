import SwiftUI

/// A button that shares a List row with text or other controls. Borderless, so only the button is its hit area and a
/// tap elsewhere in the row runs nothing (pass-10 P10T2-06/07/10), and at least 44 pt tall like RN's row actions
/// (ChannelActionButton and the revoke buttons use min-h-11, MobileBotChannelsParts.tsx:61-90).
struct SettingsRowActionButtonStyle: PrimitiveButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        Button(role: configuration.role, action: configuration.trigger) {
            configuration.label
                .frame(minHeight: 44)
                .contentShape(Rectangle())
        }
        .buttonStyle(.borderless)
    }
}

extension PrimitiveButtonStyle where Self == SettingsRowActionButtonStyle {
    static var settingsRowAction: SettingsRowActionButtonStyle { .init() }
}
