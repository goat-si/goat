import SwiftUI

extension ThreadListSort {
    func title(_ locale: Locale) -> String {
        switch self {
        case .lastActivity: GoatL10n.sourceTextInContext("thread-list", "Last activity", locale: locale)
        case .created: GoatL10n.sourceTextInContext("thread-list", "Created", locale: locale)
        }
    }
}

/// The choices of the list, in the filter row and in Priority's menu. The menu marks the chosen one with a check.
struct ThreadListOrganizeChoices: View {
    let locale: Locale
    @Binding var sort: ThreadListSort

    static func sortTitle(_ locale: Locale) -> String { GoatL10n.sourceTextInContext("thread-list", "Sort By", locale: locale) }

    var body: some View {
        Section(Self.sortTitle(locale)) {
            Picker(Self.sortTitle(locale), selection: $sort) {
                ForEach(ThreadListSort.allCases) { Text($0.title(locale)).tag($0) }
            }
            .pickerStyle(.inline)
            .labelsHidden()
        }
    }
}

/// The control at the end of the filter row. The chips scroll beside it, so it is always in reach.
struct ThreadListOrganizeButton: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Binding var sort: ThreadListSort

    var body: some View {
        let locale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        Menu {
            ThreadListOrganizeChoices(locale: locale, sort: $sort)
        } label: {
            Image(systemName: "arrow.up.arrow.down")
                .font(.system(size: 15, weight: .medium))
                .foregroundStyle(palette.foregroundMuted.color)
                .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                .contentShape(Rectangle())
        }
        .menuStyle(.button)
        .buttonStyle(.plain)
        .accessibilityLabel(ThreadListOrganizeChoices.sortTitle(locale))
        .accessibilityValue(sort.title(locale))
    }
}
