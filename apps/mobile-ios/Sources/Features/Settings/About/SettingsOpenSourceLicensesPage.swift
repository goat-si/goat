import SwiftUI

/// Open source licenses. RN SettingsOpenSourceLicensesRouteScreen.tsx:84-204. Search prompt is Search packages.
public struct SettingsOpenSourceLicensesPage: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable private var model: SettingsLicensesViewModel

    public init(model: SettingsLicensesViewModel) { self.model = model }

    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    public var body: some View {
        Group {
            if model.isUnavailable {
                // RN renders unavailable notice vertically centered on screen without a List container.
                VStack {
                    Spacer()
                    Text(GoatL10n.sourceText("License notices are unavailable in this build.", locale: effectiveLocale))
                        .font(.body)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .multilineTextAlignment(.center)
                        .padding(.horizontal, 24)
                    Spacer()
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .background(palette.screen.color)
                .navigationTitle(SettingsRouteName.settingsOpenSourceLicenses.localizedTitle(locale: effectiveLocale))
                #if os(iOS)
                .navigationBarTitleDisplayMode(.inline)
                #endif
            } else {
                List {
                    if model.filteredEntries.isEmpty {
                        Text(GoatL10n.sourceText("No licenses match that search.", locale: effectiveLocale))
                            .font(.body)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .multilineTextAlignment(.center)
                            .frame(maxWidth: .infinity)
                            .padding(.vertical, 32)
                            .listRowBackground(Color.clear)
                    } else {
                        ForEach(model.filteredEntries) { entry in
                            Button { model.open(entry) } label: {
                                HStack(spacing: 12) {
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text(entry.name)
                                            .font(.body)
                                            .foregroundStyle(palette.foreground.color)
                                        Text(rowDetail(entry))
                                            .font(.subheadline)
                                            .foregroundStyle(palette.foregroundMuted.color)
                                    }
                                    Spacer(minLength: 8)
                                    Image(systemName: "chevron.right")
                                        .font(.footnote.weight(.semibold))
                                        .foregroundStyle(palette.iconMuted.color)
                                        .accessibilityHidden(true)
                                }
                                .frame(maxWidth: .infinity, alignment: .leading)
                                .contentShape(Rectangle())
                            }
                            .buttonStyle(.plain)
                            .listRowBackground(palette.card.color)
                            .listRowSeparatorTint(palette.hairlineColor)
                        }
                    }
                }
                .listStyle(.plain)
                .scrollContentBackground(.hidden)
                .background(palette.screen.color)
                .navigationTitle(SettingsRouteName.settingsOpenSourceLicenses.localizedTitle(locale: effectiveLocale))
                #if os(iOS)
                .navigationBarTitleDisplayMode(.inline)
                #endif
                .modifier(LicenseSearch(model: model))
            }
        }
    }

    private func rowDetail(_ entry: OpenSourceLicenseEntry) -> String {
        [entry.version, entry.license].compactMap { value -> String? in
            guard let value, !value.isEmpty else { return nil }
            return value
        }.joined(separator: " \u{00B7} ")
    }
}

private struct LicenseSearch: ViewModifier {
    @Environment(\.locale) private var locale
    @Bindable var model: SettingsLicensesViewModel

    @ViewBuilder
    func body(content: Content) -> some View {
        if model.isUnavailable {
            content
        } else {
            searchable(content)
        }
    }

    private func searchable(_ content: Content) -> some View {
        #if os(iOS)
        content.searchable(text: $model.query, placement: .navigationBarDrawer(displayMode: .always), prompt: GoatL10n.sourceText("Search packages", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
        #else
        content.searchable(text: $model.query, prompt: GoatL10n.sourceText("Search packages", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
        #endif
    }
}
