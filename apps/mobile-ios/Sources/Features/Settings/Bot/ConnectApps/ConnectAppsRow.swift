import SwiftUI

/// Icon, name, one plain line, and the state or the next step. Large text moves the button under the words.
struct ConnectAppsRow: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.dynamicTypeSize) private var typeSize
    let app: ConnectApp
    let isBusy: Bool
    let onOpen: () -> Void
    let onAct: () -> Void

    var body: some View {
        let language = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        let stacks = typeSize.isAccessibilitySize
        let layout = stacks ? AnyLayout(VStackLayout(alignment: .leading, spacing: 4)) : AnyLayout(HStackLayout(alignment: .center, spacing: 10))
        layout {
            Button(action: onOpen) {
                HStack(alignment: stacks ? .top : .center, spacing: 12) {
                    SettingsConnectorBrandChip(id: app.brandID, edge: 40)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(app.name)
                            .goatScaledFont(size: 16, weight: .semibold)
                            .foregroundStyle(palette.foreground.color)
                            .goatSingleLineLabel()
                        Text(subtitle(language))
                            .goatScaledFont(size: 13)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(stacks ? nil : 3)
                            .multilineTextAlignment(.leading)
                            .fixedSize(horizontal: false, vertical: true)
                        if app.action == .setUpClient, app.state != .connecting {
                            Text(ConnectAppsText.setUpHint.string(language))
                                .goatScaledFont(size: 12, weight: .medium)
                                .foregroundStyle(palette.foregroundMuted.color)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                    }
                    Spacer(minLength: 0)
                }
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityElement(children: .combine)
            .accessibilityHint(ConnectAppsText.actionDetails.string(language))
            ConnectAppsActionButton(app: app, isBusy: isBusy, onAct: onAct)
                .padding(.leading, stacks ? 52 : 0)
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 6)
    }

    private func subtitle(_ language: Locale) -> String {
        if app.state == .connected, let account = app.accountName { return account }
        return ConnectAppsWords.about(app, locale: language)
    }
}

/// The state in words when there is nothing to do, else one button in the quiet style of the list.
struct ConnectAppsActionButton: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let app: ConnectApp
    let isBusy: Bool
    let onAct: () -> Void

    var body: some View {
        let language = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        let title = ConnectAppsWords.button(app).string(language)
        switch app.state {
        case .connected where app.action != .signInAgain:
            HStack(spacing: 4) {
                Image(systemName: "checkmark").font(.system(size: 11, weight: .bold)).accessibilityHidden(true)
                Text(title).goatScaledFont(size: 13, weight: .medium).lineLimit(1)
            }
            .foregroundStyle(palette.statusOnline.color)
            .fixedSize()
            .accessibilityElement(children: .combine)
        case .connecting:
            HStack(spacing: 6) {
                ProgressView().controlSize(.mini).tint(palette.iconMuted.color)
                Text(title).goatScaledFont(size: 13, weight: .medium).lineLimit(1)
            }
            .foregroundStyle(palette.foregroundMuted.color)
            .fixedSize()
        case _ where app.isUnavailable:
            Text(title)
                .goatScaledFont(size: 13, weight: .medium)
                .foregroundStyle(palette.foregroundMuted.color)
                .multilineTextAlignment(.trailing)
                .lineLimit(2)
                .frame(maxWidth: 110, alignment: .trailing)
        default:
            Button(action: onAct) {
                HStack(spacing: 6) {
                    if app.asksToSignIn { ConnectAppsDot() }
                    Text(title)
                        .goatScaledFont(size: 13, weight: .semibold)
                        .lineLimit(1)
                }
                .foregroundStyle(palette.foreground.color)
                .padding(.horizontal, 12)
                .frame(minHeight: 32)
                .background(palette.groupedCard.color, in: Capsule())
                .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .fixedSize()
            .disabled(isBusy)
            .opacity(isBusy ? 0.55 : 1)
            .accessibilityLabel("\(title), \(app.name)")
        }
    }
}
