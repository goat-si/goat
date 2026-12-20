import SwiftUI

/// A Provider accounts error line. RN marks it accessibilityRole="alert" (SettingsProviderAccountsRouteScreen.tsx:421,
/// CodexHomeRouteStatus.tsx:408), so VoiceOver announces it when it appears or changes (P16M-03).
struct SettingsProviderErrorLine: View {
    @Environment(\.goatPalette) private var palette
    let text: String

    var body: some View {
        Text(text)
            .foregroundStyle(palette.danger.color)
            .onChange(of: text, initial: true) { _, message in
                AccessibilityNotification.Announcement(message).post()
            }
    }
}
