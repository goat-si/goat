import SwiftUI

/// "Setup checklist" (RN MobileSetupChecklistSection.tsx:242-383): a header with progress and Show/Hide, then the
/// steps as one grouped card while expanded. ViewThatFits stacks the header when large text leaves no room
/// (RN measures the same case, checklistModel.ts:30-43).
struct SettingsChecklistSection: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable var model: SettingsHubViewModel

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    var body: some View {
        let checklist = model.checklist
        Section {
            if !model.isChecklistCollapsed {
                if let recoveryMessage = model.checklistRecoveryMessage {
                    VStack(alignment: .leading, spacing: 8) {
                        Text(recoveryMessage)
                            .font(.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .fixedSize(horizontal: false, vertical: true)
                        Button {
                            model.resetChecklistRecovery()
                        } label: {
                            Text(GoatL10n.sourceText("Reset progress", locale: effectiveLocale))
                                .font(.caption.weight(.medium))
                                .foregroundStyle(palette.foreground.color)
                                .padding(.horizontal, 12)
                                .padding(.vertical, 8)
                                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                                .background(palette.card.color)
                                .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                                .overlay(
                                    RoundedRectangle(cornerRadius: 12, style: .continuous)
                                        .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                                )
                        }
                        .buttonStyle(.settingsRowAction)
                    }
                    .padding(.vertical, 4)
                    .listRowBackground(SettingsRowSurface())
                }
                ForEach(checklist.items) { item in
                    Group {
                        // A step whose destination is not registered stays readable but is not a button.
                        if model.canOpen(item.request) {
                            Button { model.open(item.request) } label: { SettingsChecklistStepRow(item: item, opens: true) }
                                .buttonStyle(.plain)
                        } else {
                            SettingsChecklistStepRow(item: item, opens: false)
                        }
                    }
                        .listRowBackground(SettingsRowSurface())
                        .accessibilityLabel("\(item.localizedTitle(locale: effectiveLocale)), \(item.localizedStatusLabel(locale: effectiveLocale))")
                        .accessibilityHint(item.localizedDescription(locale: effectiveLocale))
                }
                if let errored = model.erroredMachine, let errorText = errored.connectionError, !errorText.isEmpty {
                    VStack(alignment: .leading, spacing: 8) {
                        HStack(alignment: .top, spacing: 8) {
                            Image(systemName: "exclamationmark.triangle")
                                .font(.footnote.weight(.medium))
                                .foregroundStyle(palette.danger.color)
                            VStack(alignment: .leading, spacing: 2) {
                                Text(errored.label)
                                    .font(.caption.weight(.semibold))
                                    .foregroundStyle(palette.foreground.color)
                                Text(errorText)
                                    .font(.caption)
                                    .foregroundStyle(palette.foregroundMuted.color)
                                    .fixedSize(horizontal: false, vertical: true)
                            }
                        }
                        if model.canReconnectErroredMachine {
                            Button {
                                Task { await model.reconnectErroredMachine() }
                            } label: {
                                Text(MobileFeatureL10n.string(.actionTryAgain, locale: effectiveLocale))
                                    .font(.caption.weight(.medium))
                                    .foregroundStyle(palette.foreground.color)
                                    .padding(.horizontal, 12)
                                    .padding(.vertical, 8)
                                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                                    .background(palette.card.color)
                                    .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                                    .overlay(
                                        RoundedRectangle(cornerRadius: 12, style: .continuous)
                                            .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                                    )
                            }
                            .buttonStyle(.settingsRowAction)
                        }
                    }
                    .padding(.vertical, 4)
                    .listRowBackground(SettingsRowSurface())
                }
            }
        } header: {
            ViewThatFits(in: .horizontal) {
                HStack(alignment: .center, spacing: 8) {
                    titleBlock(checklist)
                    Spacer(minLength: 8)
                    toggleButton
                }
                VStack(alignment: .leading, spacing: 8) {
                    titleBlock(checklist)
                    toggleButton
                }
            }
            .textCase(nil)
        }
    }

    private func titleBlock(_ checklist: SettingsChecklist) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(MobileFeatureL10n.string(.settingsSetupChecklist, locale: effectiveLocale))
                .font(.footnote.weight(.medium))
                .foregroundStyle(palette.foregroundMuted.color)
            Text(checklist.localizedProgressText(locale: effectiveLocale))
                .font(.caption)
                .monospacedDigit()
                .foregroundStyle(palette.foregroundMuted.color)
        }
        .fixedSize(horizontal: true, vertical: false)
    }

    private var toggleButton: some View {
        let label = model.isChecklistCollapsed
            ? MobileFeatureL10n.string(.settingsChecklistShow, locale: effectiveLocale)
            : MobileFeatureL10n.string(.settingsChecklistHide, locale: effectiveLocale)
        let stateValue = model.isChecklistCollapsed
            ? MobileFeatureL10n.string(.settingsChecklistCollapsed, locale: effectiveLocale)
            : MobileFeatureL10n.string(.settingsChecklistExpanded, locale: effectiveLocale)
        return Button {
            model.toggleChecklist()
        } label: {
            Text(label)
                .font(.caption.weight(.medium))
                .foregroundStyle(palette.foreground.color)
                .padding(.horizontal, 12)
                .padding(.vertical, 8)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .background(palette.card.color)
                .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                .overlay(
                    RoundedRectangle(cornerRadius: 12, style: .continuous)
                        .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                )
        }
        .buttonStyle(.plain)
        .accessibilityLabel(label)
        .accessibilityValue(stateValue)
    }
}

/// One step: its words, and its status beside them. In the list column of a portrait iPad a long status such as
/// "Übersprungen" left so little room that words broke in the middle, so it takes the line below there.
struct SettingsChecklistStepRow: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    /// Room for the longest word of a title, "Benachrichtigungen".
    @ScaledMetric(relativeTo: .subheadline) private var wordsWidth: CGFloat = 150
    let item: SettingsChecklistItem
    let opens: Bool

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    var body: some View {
        ViewThatFits(in: .horizontal) {
            row {
                HStack(spacing: 12) {
                    words
                    Spacer(minLength: 8)
                    status.fixedSize(horizontal: true, vertical: false)
                }
            }
            row {
                VStack(alignment: .leading, spacing: 4) {
                    words
                    status
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        .padding(.vertical, 2)
        .contentShape(Rectangle())
    }

    private func row(@ViewBuilder _ content: () -> some View) -> some View {
        HStack(spacing: 12) {
            Image(systemName: item.symbol)
                .font(.body)
                .foregroundStyle(symbolColor(item.status))
                .frame(width: 22)
            content()
            if opens {
                Image(systemName: "chevron.right")
                    .font(.footnote.weight(.semibold))
                    .foregroundStyle(palette.iconMuted.color)
            }
        }
    }

    private var words: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(item.localizedTitle(locale: effectiveLocale))
                .font(.subheadline.weight(.medium))
                .foregroundStyle(palette.foreground.color)
            Text(item.localizedDescription(locale: effectiveLocale))
                .font(.caption)
                .foregroundStyle(palette.foregroundMuted.color)
        }
        .fixedSize(horizontal: false, vertical: true)
        .frame(idealWidth: wordsWidth, alignment: .leading)
    }

    private var status: some View {
        Text(item.localizedStatusLabel(locale: effectiveLocale))
            .font(item.status == .attention ? .caption.weight(.medium) : .caption)
            .foregroundStyle(item.status == .attention ? palette.danger.color : palette.foregroundMuted.color)
            .lineLimit(1)
    }

    private func symbolColor(_ status: SettingsChecklistStatus) -> Color {
        switch status {
        case .attention: palette.danger.color
        case .done: palette.foreground.color
        case .skipped, .pending: palette.iconMuted.color
        }
    }
}
