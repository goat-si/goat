import SwiftUI

/// The Settings list (RN SettingsRouteScreen). A system inset-grouped List with the Recessed Precision palette;
/// title "Settings" with no back button (Stack.tsx:283-296); scope and search share the trailing toolbar.
public struct SettingsHubView: View {
    @Environment(\.goatPalette) private var palette
    @Bindable private var model: SettingsHubViewModel
    @State private var searchQuery = ""
    @State private var isSearchPresented = false
    @FocusState private var searchFocused: Bool

    public init(model: SettingsHubViewModel) {
        self.model = model
    }

    public var body: some View {
        let sections = SettingsHubModel.filtered(model.sections, query: searchQuery)
        List {
            if searchQuery.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                SettingsChecklistSection(model: model)
            } else if sections.isEmpty {
                ContentUnavailableView.search(text: searchQuery)
            }
            ForEach(sections) { section in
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
        .toolbarBackground(palette.screen.color, for: .navigationBar)
        .toolbarBackground(.visible, for: .navigationBar)
        #endif
        .scrollContentBackground(.hidden)
        .background(palette.screen.color)
        #if os(iOS)
        .navigationTitle("")
        #else
        .navigationTitle(SettingsRouteName.settings.title)
        #endif
        .toolbar {
            #if os(iOS)
            if #available(iOS 26.0, *) {
                ToolbarItem(placement: .topBarLeading) { title }
                    .sharedBackgroundVisibility(.hidden)
            } else {
                ToolbarItem(placement: .topBarLeading) { title }
            }
            #endif
            ToolbarItemGroup(placement: .primaryAction) {
                SettingsScopeMenu(model: model)
                Button {
                    isSearchPresented.toggle()
                    if !isSearchPresented { searchQuery = "" }
                } label: {
                    Image(systemName: isSearchPresented ? "xmark" : "magnifyingglass")
                }
                .tint(palette.icon.color)
                .accessibilityLabel(isSearchPresented ? "Close search" : "Search settings")
            }
        }
        .safeAreaInset(edge: .top, spacing: 0) {
            if isSearchPresented {
                TextField("Search settings", text: $searchQuery)
                    .focused($searchFocused)
                    .onAppear { searchFocused = true }
                    .autocorrectionDisabled()
                    .textFieldStyle(.roundedBorder)
                    .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
                    .padding(.vertical, 8)
                    .transition(.move(edge: .top).combined(with: .opacity))
            }
        }
        .onAppear { model.observeHostChanges() }
        .task { await model.load() }
        .onDisappear { model.stopObservingHostChanges() }
    }

    private var title: some View {
        SettingsHubLeadingTitle()
    }
}

struct SettingsHubLeadingTitle: View {
    @Environment(\.goatPalette) private var palette
    var text: String = SettingsRouteName.settings.title

    var body: some View {
        Text(text)
            .font(.headline.bold())
            .foregroundStyle(palette.foreground.color)
            .lineLimit(1)
            .fixedSize(horizontal: true, vertical: false)
            .accessibilityAddTraits(.isHeader)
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
