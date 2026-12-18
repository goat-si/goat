import SwiftUI

/// Appearance selector card (System / Light / Dark) in neutral ink chrome.
public struct SettingsAppearanceCard: View {
    @Environment(\.goatPalette) private var palette
    public let selected: AppearancePreference
    public let onSelect: (AppearancePreference) -> Void

    public init(selected: AppearancePreference, onSelect: @escaping (AppearancePreference) -> Void) {
        self.selected = selected
        self.onSelect = onSelect
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("Appearance")
                .font(GoatTokens.Typography.sectionTitle)
                .foregroundStyle(palette.foreground.color)
            Text("Theme applies across light (#FFFFFF) and dark (#181818) surfaces.")
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foregroundMuted.color)

            HStack(spacing: 8) {
                ForEach(AppearancePreference.allCases) { option in
                    GoatFilterChip(option.rawValue, isSelected: selected == option) {
                        onSelect(option)
                    }
                }
            }
        }
        .padding(GoatTokens.Layout.cardPadding)
        .frame(maxWidth: .infinity, alignment: .leading)
        .goatCardStyle(palette)
    }
}

/// Notification preferences card: push toggle, quiet hours toggle, and lock-screen privacy level.
public struct SettingsNotificationPrefsCard: View {
    @Environment(\.goatPalette) private var palette
    public let snapshot: SettingsSnapshot
    public let onTogglePush: (Bool) -> Void
    public let onToggleQuietHours: (Bool) -> Void
    public let onSelectPrivacy: (NotificationPrivacyMode) -> Void

    public init(
        snapshot: SettingsSnapshot,
        onTogglePush: @escaping (Bool) -> Void,
        onToggleQuietHours: @escaping (Bool) -> Void,
        onSelectPrivacy: @escaping (NotificationPrivacyMode) -> Void
    ) {
        self.snapshot = snapshot
        self.onTogglePush = onTogglePush
        self.onToggleQuietHours = onToggleQuietHours
        self.onSelectPrivacy = onSelectPrivacy
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Notification Preferences")
                .font(GoatTokens.Typography.sectionTitle)
                .foregroundStyle(palette.foreground.color)

            SettingsToggleRow(
                title: "Push notifications",
                subtitle: "Deliver approval requests and @mentions to this device.",
                isOn: snapshot.pushNotificationsEnabled,
                onToggle: onTogglePush
            )

            Divider().overlay(palette.border.color)

            SettingsToggleRow(
                title: "Quiet hours",
                subtitle: "Silence non-critical alerts during \(snapshot.quietHoursSummary).",
                isOn: snapshot.quietHoursEnabled,
                onToggle: onToggleQuietHours
            )

            Divider().overlay(palette.border.color)

            VStack(alignment: .leading, spacing: 8) {
                Text("Lock-screen privacy")
                    .font(GoatTokens.Typography.rowTitle)
                    .foregroundStyle(palette.foreground.color)
                ForEach(NotificationPrivacyMode.allCases) { mode in
                    Button {
                        onSelectPrivacy(mode)
                    } label: {
                        HStack(alignment: .top, spacing: 10) {
                            Image(systemName: snapshot.notificationPrivacy == mode ? "checkmark.circle.fill" : "circle")
                                .font(.system(size: 17, weight: .semibold))
                                .foregroundStyle(
                                    snapshot.notificationPrivacy == mode
                                        ? palette.primary.color
                                        : palette.iconMuted.color
                                )
                                .padding(.top, 2)
                            VStack(alignment: .leading, spacing: 2) {
                                Text(mode.displayTitle)
                                    .font(GoatTokens.Typography.body)
                                    .foregroundStyle(palette.foreground.color)
                                Text(mode.explanation)
                                    .font(GoatTokens.Typography.caption)
                                    .foregroundStyle(palette.foregroundMuted.color)
                                    .multilineTextAlignment(.leading)
                            }
                            Spacer(minLength: 4)
                        }
                        .padding(10)
                        .frame(minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
                        .background(palette.groupedCard.color)
                        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                    }
                    .buttonStyle(.plain)
                }
            }
        }
        .padding(GoatTokens.Layout.cardPadding)
        .frame(maxWidth: .infinity, alignment: .leading)
        .goatCardStyle(palette)
    }
}

/// Privacy & Security card covering `showAgentCursor`, biometric lock, and protected apps.
public struct SettingsPrivacySecurityCard: View {
    @Environment(\.goatPalette) private var palette
    public let snapshot: SettingsSnapshot
    public let isBusy: Bool
    public let onToggleAgentCursor: (Bool) -> Void
    public let onToggleBiometricLock: (Bool) -> Void
    public let onToggleProtectedApp: (String) -> Void

    public init(
        snapshot: SettingsSnapshot,
        isBusy: Bool,
        onToggleAgentCursor: @escaping (Bool) -> Void,
        onToggleBiometricLock: @escaping (Bool) -> Void,
        onToggleProtectedApp: @escaping (String) -> Void
    ) {
        self.snapshot = snapshot
        self.isBusy = isBusy
        self.onToggleAgentCursor = onToggleAgentCursor
        self.onToggleBiometricLock = onToggleBiometricLock
        self.onToggleProtectedApp = onToggleProtectedApp
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Text("Privacy & Security")
                    .font(GoatTokens.Typography.sectionTitle)
                    .foregroundStyle(palette.foreground.color)
                Spacer()
                Text("\(snapshot.protectedAppCount)/\(snapshot.protectedApps.count) protected")
                    .font(GoatTokens.Typography.badge)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .goatTabularDigits()
            }

            SettingsToggleRow(
                title: "Show agent cursor",
                subtitle: "Display live cursor indicator when an agent controls screen UI.",
                isOn: snapshot.showAgentCursor,
                onToggle: onToggleAgentCursor
            )

            Divider().overlay(palette.border.color)

            SettingsToggleRow(
                title: "Biometric lock & approvals",
                subtitle: "Require Face ID / Touch ID before unlocking protected sessions or approving actions.",
                isOn: snapshot.requireBiometricLock,
                isDisabled: isBusy,
                onToggle: onToggleBiometricLock
            )

            Divider().overlay(palette.border.color)

            VStack(alignment: .leading, spacing: 8) {
                Text("Protected apps")
                    .font(GoatTokens.Typography.rowTitle)
                    .foregroundStyle(palette.foreground.color)
                Text("Shielded apps block agent observation and synthetic input.")
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)

                if snapshot.protectedApps.isEmpty {
                    Text("No protected apps configured yet.")
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .padding(10)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(palette.groupedCard.color)
                        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                } else {
                    ForEach(snapshot.protectedApps) { app in
                        HStack(spacing: 10) {
                            Image(systemName: app.isProtected ? "lock.shield.fill" : "shield.slash")
                                .font(.system(size: 16, weight: .semibold))
                                .foregroundStyle(
                                    app.isProtected ? palette.statusOnline.color : palette.iconMuted.color
                                )
                            VStack(alignment: .leading, spacing: 2) {
                                Text(app.name)
                                    .font(GoatTokens.Typography.body)
                                    .foregroundStyle(palette.foreground.color)
                                Text("\(app.categoryLabel) · \(app.bundleIdentifier)")
                                    .font(GoatTokens.Typography.caption)
                                    .foregroundStyle(palette.foregroundMuted.color)
                                    .lineLimit(1)
                            }
                            Spacer(minLength: 8)
                            GoatSecondaryButton(app.isProtected ? "Protected" : "Allow") {
                                onToggleProtectedApp(app.id)
                            }
                        }
                        .padding(10)
                        .background(palette.groupedCard.color)
                        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                    }
                }
            }
        }
        .padding(GoatTokens.Layout.cardPadding)
        .frame(maxWidth: .infinity, alignment: .leading)
        .goatCardStyle(palette)
    }
}

/// Account card with explicit confirmation for Sign Out and a Sign Back In reverse path.
public struct SettingsAccountCard: View {
    @Environment(\.goatPalette) private var palette
    public let account: AccountSessionState
    public let isBusy: Bool
    public let onRequestSignOut: () -> Void
    public let onSignBackIn: () -> Void

    public init(
        account: AccountSessionState,
        isBusy: Bool,
        onRequestSignOut: @escaping () -> Void,
        onSignBackIn: @escaping () -> Void
    ) {
        self.account = account
        self.isBusy = isBusy
        self.onRequestSignOut = onRequestSignOut
        self.onSignBackIn = onSignBackIn
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Account")
                .font(GoatTokens.Typography.sectionTitle)
                .foregroundStyle(palette.foreground.color)

            switch account {
            case .signedIn(let displayName, let email, let initials, let workspaceLabel):
                HStack(spacing: 12) {
                    Text(initials)
                        .font(GoatTokens.Typography.rowTitle)
                        .foregroundStyle(palette.primaryForeground.color)
                        .frame(width: 40, height: 40)
                        .background(palette.primary.color)
                        .clipShape(Circle())
                    VStack(alignment: .leading, spacing: 2) {
                        Text(displayName)
                            .font(GoatTokens.Typography.rowTitle)
                            .foregroundStyle(palette.foreground.color)
                        Text("\(email) · \(workspaceLabel)")
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                    Spacer()
                }
                GoatSecondaryButton(
                    "Sign Out",
                    systemImage: "rectangle.portrait.and.arrow.right",
                    isDestructive: true,
                    isFullWidth: true,
                    isDisabled: isBusy,
                    action: onRequestSignOut
                )
            case .signedOut(let lastEmail):
                Text("Signed out (\(lastEmail)). Re-authenticate to resume cloud sync and notifications.")
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                GoatPrimaryButton(
                    "Sign Back In",
                    systemImage: "person.badge.key",
                    isFullWidth: true,
                    isDisabled: isBusy,
                    action: onSignBackIn
                )
            }
        }
        .padding(GoatTokens.Layout.cardPadding)
        .frame(maxWidth: .infinity, alignment: .leading)
        .goatCardStyle(palette)
    }
}

/// Reusable neutral-chrome toggle row meeting the `44pt` touch floor.
public struct SettingsToggleRow: View {
    @Environment(\.goatPalette) private var palette
    public let title: String
    public let subtitle: String
    public let isOn: Bool
    public let isDisabled: Bool
    public let onToggle: (Bool) -> Void

    public init(
        title: String,
        subtitle: String,
        isOn: Bool,
        isDisabled: Bool = false,
        onToggle: @escaping (Bool) -> Void
    ) {
        self.title = title
        self.subtitle = subtitle
        self.isOn = isOn
        self.isDisabled = isDisabled
        self.onToggle = onToggle
    }

    public var body: some View {
        Toggle(
            isOn: Binding(
                get: { isOn },
                set: { onToggle($0) }
            )
        ) {
            VStack(alignment: .leading, spacing: 2) {
                Text(title)
                    .font(GoatTokens.Typography.rowTitle)
                    .foregroundStyle(palette.foreground.color)
                Text(subtitle)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
        }
        .tint(palette.primary.color)
        .disabled(isDisabled)
        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
    }
}
