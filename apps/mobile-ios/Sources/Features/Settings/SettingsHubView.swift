import SwiftUI

/// The Settings list (RN SettingsRouteScreen). A system inset-grouped List with the Recessed Precision palette;
/// title "Settings" with no back button (Stack.tsx:283-296); scope and search share the trailing toolbar.
public struct SettingsHubView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.workspaceTabActive) private var isTabActive
    @Environment(\.scenePhase) private var scenePhase
    @Bindable private var model: SettingsHubViewModel
    @State private var searchQuery = ""
    @State private var isSearchPresented = false
    @FocusState private var searchFocused: Bool

    static func shouldObserveHostChanges(isTabActive: Bool, scenePhase: ScenePhase) -> Bool {
        isTabActive && scenePhase != .background
    }

    public init(model: SettingsHubViewModel) {
        self.model = model
    }

    public var body: some View {
        let observesHostChanges = Self.shouldObserveHostChanges(isTabActive: isTabActive, scenePhase: scenePhase)
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        let sections = SettingsHubModel.filtered(model.sections(locale: effectiveLocale), query: searchQuery)
        List {
            DemoModeSettingsSection()
            if searchQuery.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                // The demo's sample computers would count as paired and connected.
                if DemoModeController.shared.phase != .active { SettingsChecklistSection(model: model) }
            } else if sections.isEmpty {
                ContentUnavailableView.search(text: searchQuery)
            }
            ForEach(sections) { section in
                Section {
                    ForEach(section.rows) { row in
                        SettingsHubRowButton(row: row) { model.open(row.request) }
                            .listRowBackground(SettingsRowSurface())
                    }
                } header: {
                    if let title = section.title {
                        Text(title)
                            .goatFont(.caption, emphasized: true)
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
        .navigationTitle(SettingsRouteName.settings.localizedTitle(locale: effectiveLocale))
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
                .accessibilityLabel(isSearchPresented ? closeSearchLabel(locale: effectiveLocale) : searchSettingsLabel(locale: effectiveLocale))
            }
        }
        .safeAreaInset(edge: .top, spacing: 0) {
            if isSearchPresented {
                TextField(searchSettingsLabel(locale: effectiveLocale), text: $searchQuery)
                    .focused($searchFocused)
                    .onAppear { searchFocused = true }
                    .autocorrectionDisabled()
                    .textFieldStyle(.roundedBorder)
                    .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
                    .padding(.vertical, 8)
                    .transition(.move(edge: .top).combined(with: .opacity))
            }
        }
        .onChange(of: observesHostChanges, initial: true) { _, active in
            if active {
                model.observeHostChanges()
            } else {
                model.stopObservingHostChanges()
            }
        }
        .task(id: observesHostChanges) {
            guard observesHostChanges else { return }
            await model.load()
        }
        .onDisappear { model.stopObservingHostChanges() }
    }

    private func searchSettingsLabel(locale: Locale) -> String {
        GoatL10n.isKoreanLocale(locale) ? "설정 검색" : "Search settings"
    }

    private func closeSearchLabel(locale: Locale) -> String {
        GoatL10n.isKoreanLocale(locale) ? "검색 닫기" : "Close search"
    }

    private var title: some View {
        SettingsHubLeadingTitle()
    }
}

/// The surface of a Settings row. It reads the palette itself: a colour handed to `listRowBackground` stays the old one in rows
/// that have nothing else to redraw when Light and Dark change.
struct SettingsRowSurface: View {
    @Environment(\.goatPalette) private var palette

    var body: some View { palette.card.color }
}

struct SettingsHubLeadingTitle: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    var text: String? = nil

    var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        Text(text ?? SettingsRouteName.settings.localizedTitle(locale: effectiveLocale))
            .goatFont(.headerTitle, emphasized: true)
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
