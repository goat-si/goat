import SwiftUI

/// Upstream `providerSources` switcher pill at the top of the Stage 2 hero card for multi-source runtimes
/// (e.g., Aside). Mirrors `ComposerAccountMenu` and Web `ProviderSourceSwitcher.tsx` with Recessed Precision
/// tokens, 44pt touch target, concentric 12pt radius, flat radio checkmarks, and in-place disabled rows (`PHIL-01..05`).
struct ComposerProviderSourceMenu: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let providerName: String
    let active: ComposerProviderModelSource
    let sources: [ComposerProviderModelSource]
    let onSelect: (ComposerProviderModelSource) -> Void

    private var copyLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    private func detailText(for source: ComposerProviderModelSource) -> String? {
        if let percent = source.remainingPercent { return "\(percent)%" }
        if let status = source.status, !status.isEmpty { return status }
        return source.available ? nil : ComposerPickerL10n.unavailableTag(copyLocale)
    }

    private func dotColor(for source: ComposerProviderModelSource) -> Color {
        if source.available { return palette.statusOnline.color }
        if let status = source.status, !status.isEmpty { return palette.warning.color }
        return palette.iconMuted.color
    }

    private var accessibilityText: String {
        let base = ComposerPickerL10n.sourceSwitchAccessibility(provider: providerName, source: active.label, copyLocale)
        let extra: String? = if let percent = active.remainingPercent {
            ComposerPickerL10n.percentLeft(percent, copyLocale)
        } else {
            detailText(for: active)
        }
        return [base, extra].compactMap { $0 }.joined(separator: ", ")
    }

    var body: some View {
        Menu {
            Section(ComposerPickerL10n.sourceMenuLabel(provider: providerName, copyLocale)) {
                ForEach(sources) { source in
                    let isSelected = source.id == active.id
                    let detail = detailText(for: source)
                    Button {
                        if !isSelected, source.available { onSelect(source) }
                    } label: {
                        HStack {
                            Text(source.label)
                            if let detail { Text(detail) }
                        }
                        if isSelected {
                            Image(systemName: "checkmark")
                        }
                    }
                    .disabled(!source.available)
                }
            }
        } label: {
            HStack(spacing: 8) {
                Circle()
                    .fill(dotColor(for: active))
                    .frame(width: 7, height: 7)
                    .accessibilityHidden(true)
                if let driver = ComposerProviderSourceResolver.brandDriver(for: active) {
                    ProviderAccountMark(
                        kind: ProviderAccountIdentity.kind(driver: driver, instanceID: active.id, label: active.label),
                        accentColor: nil,
                        size: 14,
                        surface: palette.groupedCard.color
                    )
                }
                Text(active.label)
                    .font(.system(size: 14, weight: .medium))
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
                    .truncationMode(.tail)
                if let detail = detailText(for: active) {
                    Text(detail)
                        .font(.system(size: 12, weight: .regular))
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(1)
                }
                Spacer(minLength: 0)
                Image(systemName: "chevron.down")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(palette.iconMuted.color)
            }
            .padding(.horizontal, 12)
            .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget)
            .background(RoundedRectangle(cornerRadius: 12, style: .continuous).fill(palette.groupedCard.color))
            .contentShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
        }
        .menuOrder(.fixed)
        .buttonStyle(.plain)
        .accessibilityLabel(accessibilityText)
        .padding(.horizontal, 8)
        .padding(.top, 8)
    }
}
