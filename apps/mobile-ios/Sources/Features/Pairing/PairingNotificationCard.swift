import SwiftUI

extension PairingViewModel {
    /// Shown only while there is something to do: iOS has not been asked yet, or the person turned alerts off.
    var showsNotificationCard: Bool { notificationPermission == .undetermined || notificationPermission == .disabled }

    func refreshNotificationPermission() async {
        guard let notifications = services.notifications else { return }
        notificationPermission = await notifications.currentPermission()
    }

    /// Asks iOS. It asks a person only once, so after a no the card points to Settings.
    func enableNotifications() async {
        guard let notifications = services.notifications, notificationPermission == .undetermined else { return }
        _ = await notifications.requestPermission()
        notificationPermission = await notifications.currentPermission()
    }
}

/// Alerts, offered where a computer is paired (RN ConnectionsNewRouteScreen.tsx `handleEnableNotifications`).
struct PairingNotificationCard: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.scenePhase) private var scenePhase
    @Bindable var viewModel: PairingViewModel
    let onOpenSettings: () -> Void

    var body: some View {
        Group {
            if viewModel.showsNotificationCard { card }
        }
        .onChange(of: scenePhase) { _, phase in
            // Back from iOS Settings.
            guard phase == .active else { return }
            Task { await viewModel.refreshNotificationPermission() }
        }
    }

    private var card: some View {
        let isOff = viewModel.notificationPermission == .disabled
        let locale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        return VStack(alignment: .leading, spacing: 12) {
            HStack(alignment: .top, spacing: 12) {
                Image(systemName: isOff ? "bell.slash" : "bell")
                    .font(.title3)
                    .foregroundStyle(palette.iconMuted.color)
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 4) {
                    Text(PairingCopy.notificationsTitle(locale: locale))
                        .font(.callout.weight(.medium))
                        .foregroundStyle(palette.foreground.color)
                    Text(isOff ? PairingCopy.notificationsOff(locale: locale) : PairingCopy.notificationsBody(locale: locale))
                        .font(.subheadline)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            if isOff {
                PairingPillButton(title: GoatL10n.string(.paletteOpenSettings, locale: locale), action: onOpenSettings)
            } else {
                PairingPillButton(title: PairingCopy.notificationsEnable(locale: locale)) {
                    Task { await viewModel.enableNotifications() }
                }
            }
        }
        .modifier(PairingCardBackground(padding: 16))
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("pairing-notification-card")
    }
}
