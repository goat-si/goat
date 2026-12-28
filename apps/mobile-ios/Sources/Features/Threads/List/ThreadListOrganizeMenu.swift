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
    /// Nil without the rule for the projects.
    var byProject: Binding<Bool>?

    static func sortTitle(_ locale: Locale) -> String { GoatL10n.sourceTextInContext("thread-list", "Sort By", locale: locale) }

    static func groupTitle(_ locale: Locale) -> String { GoatL10n.sourceTextInContext("thread-list", "Group By", locale: locale) }
    static func groupTitle(byProject: Bool, _ locale: Locale) -> String {
        byProject ? GoatL10n.sourceTextInContext("thread-list", "Project", locale: locale)
            : GoatL10n.sourceTextInContext("thread-list", "GOAT default", locale: locale)
    }

    var body: some View {
        if let byProject {
            Section(Self.groupTitle(locale)) {
                Picker(Self.groupTitle(locale), selection: byProject) {
                    ForEach([false, true], id: \.self) { Text(Self.groupTitle(byProject: $0, locale)).tag($0) }
                }
                .pickerStyle(.inline)
                .labelsHidden()
            }
        }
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
    var byProject: Binding<Bool>?

    var body: some View {
        let locale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        Menu {
            ThreadListOrganizeChoices(locale: locale, sort: $sort, byProject: byProject)
        } label: {
            Image(systemName: "arrow.up.arrow.down")
                .font(.system(size: 15, weight: .medium))
                .foregroundStyle(palette.foregroundMuted.color)
                .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                .contentShape(Rectangle())
        }
        .menuStyle(.button)
        .buttonStyle(.plain)
        .accessibilityLabel(byProject == nil ? ThreadListOrganizeChoices.sortTitle(locale)
            : GoatL10n.sourceTextInContext("thread-list", "View and sort", locale: locale))
        .accessibilityValue([byProject.map { ThreadListOrganizeChoices.groupTitle(byProject: $0.wrappedValue, locale) }, sort.title(locale)]
            .compactMap { $0 }.joined(separator: ", "))
    }
}
