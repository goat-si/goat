import SwiftUI

/// Open source licenses. RN SettingsOpenSourceLicensesRouteScreen.tsx:84-204. Search prompt is Search packages.
public struct SettingsOpenSourceLicensesPage: View {
    @Environment(\.goatPalette) private var palette
    @Bindable private var model: SettingsLicensesViewModel

    public init(model: SettingsLicensesViewModel) { self.model = model }

    public var body: some View {
        List {
            if model.isUnavailable {
                notice(model.unavailableText)
            } else if model.filteredEntries.isEmpty {
                notice(model.noMatchText)
            } else {
                ForEach(model.filteredEntries) { entry in
                    Button { model.open(entry) } label: {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(entry.name).font(.body).foregroundStyle(palette.foreground.color)
                            Text(rowDetail(entry)).font(.subheadline).foregroundStyle(palette.foregroundMuted.color)
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .buttonStyle(.plain)
                    .listRowBackground(palette.groupedCard.color)
                }
            }
        }
        .settingsDeviceChrome(title: SettingsRouteName.settingsOpenSourceLicenses.title)
        .modifier(LicenseSearch(model: model))
    }

    private func notice(_ text: String) -> some View {
        Text(text)
            .font(.body)
            .foregroundStyle(palette.foregroundMuted.color)
            .multilineTextAlignment(.center)
            .frame(maxWidth: .infinity)
            .padding(.vertical, 24)
            .listRowBackground(Color.clear)
    }

    private func rowDetail(_ entry: OpenSourceLicenseEntry) -> String {
        [entry.version, entry.license].compactMap { value -> String? in
            guard let value, !value.isEmpty else { return nil }
            return value
        }.joined(separator: " \u{00B7} ")
    }
}

private struct LicenseSearch: ViewModifier {
    @Bindable var model: SettingsLicensesViewModel

    @ViewBuilder
    func body(content: Content) -> some View {
        // RN shows no search when the build has no license manifest (SettingsOpenSourceLicensesRouteScreen.tsx:113-122).
        if model.isUnavailable {
            content
        } else {
            searchable(content)
        }
    }

    private func searchable(_ content: Content) -> some View {
        #if os(iOS)
        content.searchable(text: $model.query, placement: .navigationBarDrawer(displayMode: .always), prompt: model.searchPrompt)
        #else
        content.searchable(text: $model.query, prompt: model.searchPrompt)
        #endif
    }
}
