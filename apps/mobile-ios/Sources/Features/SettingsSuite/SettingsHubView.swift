import SwiftUI

/// The Settings list (RN SettingsRouteScreen). A system inset-grouped List with the Recessed Precision palette;
/// title "Settings" with no back button (Stack.tsx:283-296); the scope menu in the trailing toolbar; no search.
public struct SettingsHubView: View {
    @Environment(\.goatPalette) private var palette
    @Bindable private var model: SettingsHubViewModel

    public init(model: SettingsHubViewModel) {
        self.model = model
    }

    public var body: some View {
        List {
            SettingsChecklistSection(model: model)
            ForEach(model.sections) { section in
                Section {
                    ForEach(section.rows) { row in
                        SettingsHubRowButton(row: row) { model.open(row.request) }
                            .listRowBackground(palette.card.color)
                    }
                } header: {
                    if let title = section.title {
                        Text(title)
                            .font(.footnote.weight(.medium))
                            .foregroundStyle(palette.foregroundMuted.color)
                            .textCase(nil)
                    }
                }
            }
        }
        #if os(iOS)
        .listStyle(.insetGrouped)
        .navigationBarTitleDisplayMode(.inline)
        .navigationBarBackButtonHidden(true)
        #endif
        .scrollContentBackground(.hidden)
        .background(palette.screen.color)
        .navigationTitle(SettingsRouteName.settings.title)
        .toolbar {
            ToolbarItem(placement: .primaryAction) {
                SettingsScopeMenu(model: model)
            }
        }
        .onAppear { model.observeHostChanges() }
        .task { await model.load() }
        .onDisappear { model.stopObservingHostChanges() }
    }
}

/// One Settings row: monochrome SF Symbol, title, trailing value, disclosure chevron (RN SettingsRow).
struct SettingsHubRowButton: View {
    @Environment(\.goatPalette) private var palette
    let row: SettingsHubRow
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            HStack(spacing: 12) {
                Image(systemName: row.symbol)
                    .font(.body)
                    .foregroundStyle(palette.icon.color)
                    .frame(width: 24)
                    .accessibilityHidden(true)
                Text(row.title)
                    .font(.body)
                    .foregroundStyle(palette.foreground.color)
                    .layoutPriority(1)
                Spacer(minLength: 8)
                if let value = row.value {
                    Text(value)
                        .font(.body)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(1)
                        .truncationMode(.tail)
                }
                Image(systemName: "chevron.right")
                    .font(.footnote.weight(.semibold))
                    .foregroundStyle(palette.iconMuted.color)
                    .accessibilityHidden(true)
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(.isButton)
    }
}
