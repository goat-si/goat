import SwiftUI

/// The days a morning briefing runs, as the computer counts them: 0 is Sunday (proactive.rs).
enum SettingsBotBriefingDays {
    /// Monday first, as the web card shows them (WEEKDAYS, ProactiveBotCard.tsx:30).
    static let order = [1, 2, 3, 4, 5, 6, 0]

    static func toggling(_ day: Int, in days: [Int]) -> [Int] {
        days.contains(day) ? days.filter { $0 != day } : (days + [day]).sorted()
    }

    static func summary(_ days: [Int], locale: Locale) -> String {
        let chosen = order.filter(days.contains)
        switch chosen {
        case order: return GoatL10n.sourceText("Every day", locale: locale)
        case [1, 2, 3, 4, 5]: return GoatL10n.sourceText("Weekdays (Mon to Fri)", locale: locale)
        case []: return GoatL10n.sourceText("No days", locale: locale)
        default: return chosen.map { name($0, locale: locale) }.joined(separator: ", ")
        }
    }

    static func name(_ day: Int, locale: Locale) -> String { symbols(locale, \.shortStandaloneWeekdaySymbols, day) }
    static func fullName(_ day: Int, locale: Locale) -> String { symbols(locale, \.standaloneWeekdaySymbols, day) }

    private static func symbols(_ locale: Locale, _ list: KeyPath<Calendar, [String]>, _ day: Int) -> String {
        var calendar = Calendar(identifier: .gregorian)
        calendar.locale = locale
        return calendar[keyPath: list][day]
    }
}

/// Each day is its own switch, so a custom choice shows as it is and one tap changes one day.
struct SettingsBotBriefingDaysRow: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var environmentLocale
    let days: [Int]
    let toggle: (Int) -> Void

    private var locale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: environmentLocale) }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text(GoatL10n.sourceText("Briefing days", locale: locale))
                Spacer(minLength: 8)
                Text(SettingsBotBriefingDays.summary(days, locale: locale))
                    .font(.footnote)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .multilineTextAlignment(.trailing)
            }
            SettingsWrapFlowLayout(spacing: 8, lineSpacing: 8) {
                ForEach(SettingsBotBriefingDays.order, id: \.self) { day in
                    let isChosen = days.contains(day)
                    Button { toggle(day) } label: {
                        SettingsOutlinedPillLabel(
                            title: SettingsBotBriefingDays.name(day, locale: locale), selected: isChosen, compact: true
                        )
                    }
                    .accessibilityLabel(SettingsBotBriefingDays.fullName(day, locale: locale))
                    .accessibilityAddTraits(isChosen ? .isSelected : [])
                }
            }
        }
        // One row holds seven buttons: each answers for itself.
        .buttonStyle(.settingsRowAction)
    }
}
