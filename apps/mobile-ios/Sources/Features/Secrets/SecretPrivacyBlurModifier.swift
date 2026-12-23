import SwiftUI

/// Covers a secret screen the moment the app stops being active, so the app switcher never keeps a picture of it.
/// The form itself stays in memory: people leave to copy a password and come back.
struct SecretPrivacyBlurModifier: ViewModifier {
    @Environment(\.goatPalette) private var palette
    @Environment(\.scenePhase) private var scenePhase
    var forcedCover = false

    func body(content: Content) -> some View {
        let isCovered = forcedCover || scenePhase != .active
        content
            .accessibilityHidden(isCovered)
            .overlay {
                if isCovered {
                    ZStack {
                        palette.screen.color
                        VStack(spacing: 10) {
                            Image(systemName: "lock").font(.system(size: 26, weight: .regular)).accessibilityHidden(true)
                            Text(SecretVaultL10n.privacyShield()).goatScaledFont(size: 15, weight: .medium)
                        }
                        .foregroundStyle(palette.foregroundMuted.color)
                    }
                    .ignoresSafeArea()
                    .transition(.identity)
                }
            }
            .transaction(value: isCovered) { $0.animation = nil }
    }
}

extension View {
    func secretPrivacyCover() -> some View { modifier(SecretPrivacyBlurModifier()) }
}
