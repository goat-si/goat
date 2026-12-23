import SwiftUI

/// A sign-in that was cancelled or failed, with the way on.
struct ConnectAppsNoticeCard: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.accessibilityVoiceOverEnabled) private var readsAloud
    @Bindable var model: SettingsBotConnectorsModel
    let notice: SettingsConnectorSignInNotice

    var body: some View {
        let language = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        VStack(alignment: .leading, spacing: 4) {
            HStack(alignment: .top, spacing: 8) {
                VStack(alignment: .leading, spacing: 4) {
                    Text((notice.kind == .cancelled ? ConnectAppsText.cancelledTitle : .failedTitle).string(language))
                        .goatScaledFont(size: 16, weight: .semibold)
                        .foregroundStyle(palette.foreground.color)
                    Text(notice.message ?? (notice.keepsSignIn ? ConnectAppsText.cancelledKept : .cancelledBody).format(language, notice.name))
                        .goatScaledFont(size: 14)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
                .fixedSize(horizontal: false, vertical: true)
                .padding(.top, 12)
                Spacer(minLength: 0)
                Button { model.dismissSignInNotice() } label: {
                    Image(systemName: "xmark").font(.system(size: 13, weight: .semibold)).foregroundStyle(palette.iconMuted.color).goatMinTouchTarget()
                }
                .buttonStyle(.plain)
                .accessibilityLabel(ConnectAppsText.dismissNotice.string(language))
            }
            SettingsWrapFlowLayout(spacing: 8, lineSpacing: 0) {
                button(ConnectAppsText.actionRetry.string(language)) { await model.retrySignIn() }
                if notice.attempt != nil {
                    button(ConnectAppsText.pasteInstead.string(language)) { model.finishWithAddress() }
                }
            }
            .padding(.bottom, 8)
        }
        .padding(.leading, 16)
        .padding(.trailing, 4)
        .goatCardStyle(palette, radius: GoatTokens.Radius.expandedCard)
        .accessibilityElement(children: .contain)
        .task(id: notice) { if !readsAloud { await model.fadeCancelled(notice) } }
    }

    private func button(_ title: String, action: @escaping @MainActor () async -> Void) -> some View {
        Button { Task { await action() } } label: { ConnectAppsPill(title: title) }
            .buttonStyle(.plain)
            .disabled(model.busy)
    }
}

/// The quiet button of these screens.
struct ConnectAppsPill: View {
    @Environment(\.goatPalette) private var palette
    let title: String
    var body: some View {
        Text(title)
            .goatScaledFont(size: 14, weight: .semibold)
            .foregroundStyle(palette.foreground.color)
            .padding(.horizontal, 14)
            .frame(minHeight: 34)
            .background(palette.groupedCard.color, in: Capsule())
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .contentShape(Rectangle())
    }
}

/// The one filled button of a sheet.
struct ConnectAppsPrimaryButton: View {
    @Environment(\.goatPalette) private var palette
    let title: String
    var isEnabled = true
    var isWorking = false
    let action: () -> Void

    var body: some View {
        let style = GoatChromeStyleResolver.primaryButton(palette: palette, isEnabled: isEnabled)
        Button(action: action) {
            HStack(spacing: 8) {
                if isWorking { ProgressView().controlSize(.small).tint(style.foreground.color) }
                Text(title).goatScaledFont(size: 16, weight: .semibold).multilineTextAlignment(.center)
            }
            .foregroundStyle(style.foreground.color)
            .padding(.horizontal, 20)
            .padding(.vertical, 12)
            .frame(maxWidth: .infinity, minHeight: 50)
            .background(style.background.color, in: Capsule())
            .contentShape(Capsule())
        }
        .buttonStyle(.plain)
        .disabled(!isEnabled || isWorking)
    }
}

/// Says why the list is empty and what to do.
struct ConnectAppsMessage: View {
    @Environment(\.goatPalette) private var palette
    let symbol: String
    let title: String
    let message: String
    var button: String?
    var action: () -> Void = {}

    var body: some View {
        VStack(spacing: 8) {
            Image(systemName: symbol).font(.system(size: 26, weight: .medium)).foregroundStyle(palette.iconMuted.color).padding(.bottom, 4).accessibilityHidden(true)
            Text(title).goatScaledFont(size: 17, weight: .semibold).foregroundStyle(palette.foreground.color)
            Text(message).goatScaledFont(size: 14).foregroundStyle(palette.foregroundMuted.color)
            if let button {
                Button(action: action) { ConnectAppsPill(title: button) }.buttonStyle(.plain).padding(.top, 4)
            }
        }
        .multilineTextAlignment(.center)
        .fixedSize(horizontal: false, vertical: true)
        .frame(maxWidth: .infinity)
        .padding(.horizontal, 32)
        .padding(.vertical, 48)
    }
}

/// The list is on screen, and the last read or change failed.
struct ConnectAppsInlineError: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let message: String
    let retry: () -> Void

    var body: some View {
        HStack(alignment: .center, spacing: 8) {
            Text(message).goatScaledFont(size: 14).foregroundStyle(palette.danger.color).fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 0)
            Button(action: retry) {
                ConnectAppsPill(title: ConnectAppsText.actionRetry.string(GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
            }
            .buttonStyle(.plain)
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding + 4)
    }
}

/// The list's own shape while the first answer is on its way.
struct ConnectAppsSkeleton: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale

    var body: some View {
        VStack(spacing: 0) {
            ForEach(0..<6, id: \.self) { index in
                HStack(spacing: 12) {
                    RoundedRectangle(cornerRadius: 10, style: .continuous).frame(width: 40, height: 40)
                    VStack(alignment: .leading, spacing: 8) {
                        Capsule().frame(width: index.isMultiple(of: 2) ? 96 : 128, height: 12)
                        Capsule().frame(width: index.isMultiple(of: 2) ? 176 : 148, height: 10)
                    }
                    Spacer(minLength: 8)
                    Capsule().frame(width: 58, height: 32)
                }
                .foregroundStyle(palette.groupedCard.color)
                .padding(.horizontal, 14)
                .padding(.vertical, 8)
            }
        }
        .padding(.vertical, 6)
        .goatCardStyle(palette, radius: GoatTokens.Radius.expandedCard)
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(ConnectAppsText.loading.string(GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
    }
}

/// Numbered steps, one short sentence each.
struct ConnectAppsSteps: View {
    @Environment(\.goatPalette) private var palette
    let steps: [String]

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            ForEach(Array(steps.enumerated()), id: \.offset) { index, step in
                HStack(alignment: .firstTextBaseline, spacing: 12) {
                    Text("\(index + 1)").goatScaledFont(size: 15, weight: .semibold).monospacedDigit().foregroundStyle(palette.foregroundMuted.color)
                    Text(step).goatScaledFont(size: 15).foregroundStyle(palette.foreground.color).fixedSize(horizontal: false, vertical: true)
                }
                .accessibilityElement(children: .combine)
            }
        }
        .padding(16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .goatCardStyle(palette, radius: GoatTokens.Radius.expandedCard)
    }
}

/// The frame of the smaller sheets: close, icon, title, content, and one pinned button area.
struct ConnectAppsSheetFrame<Content: View, Footer: View>: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let brandID: String
    let title: String
    let onClose: () -> Void
    @ViewBuilder let content: Content
    @ViewBuilder let footer: Footer
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                HStack(alignment: .top) {
                    SettingsConnectorBrandChip(id: brandID, edge: 52)
                    Spacer()
                    Button(action: onClose) {
                        Image(systemName: "xmark").font(.system(size: 15, weight: .semibold)).foregroundStyle(palette.icon.color)
                            .frame(width: 34, height: 34).background(palette.groupedCard.color, in: Circle()).goatMinTouchTarget()
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(GoatL10n.string(.actionClose, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                }
                Text(title)
                    .goatScaledFont(size: 22, weight: .semibold)
                    .foregroundStyle(palette.foreground.color)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityAddTraits(.isHeader)
                content
                // Very large buttons would leave no room to read, so they follow the text.
                if typeSize.isAccessibilitySize { VStack(spacing: 4) { footer }.frame(maxWidth: .infinity) }
            }
            .padding(20)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .scrollDismissesKeyboard(.interactively)
        .background(palette.sheet.color.ignoresSafeArea())
        .safeAreaInset(edge: .bottom, spacing: 0) {
            if !typeSize.isAccessibilitySize {
                VStack(spacing: 4) { footer }
                    .frame(maxWidth: .infinity)
                    .padding(.horizontal, 20)
                    .padding(.vertical, 12)
                    .background(palette.sheet.color.ignoresSafeArea())
            }
        }
        .presentationDragIndicator(.visible)
    }
}

/// Body text of the smaller sheets.
struct ConnectAppsBodyText: View {
    @Environment(\.goatPalette) private var palette
    let text: String
    var body: some View {
        Text(text).goatScaledFont(size: 14).foregroundStyle(palette.foregroundMuted.color).fixedSize(horizontal: false, vertical: true)
    }
}
