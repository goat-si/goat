import SwiftUI
#if canImport(UIKit) && os(iOS)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// The palette's text, rows and selection while it is open.
@Observable
@MainActor
final class WorkspaceCommandPaletteModel {
    private let items: [WorkspaceCommandPaletteItem]
    private(set) var results: [WorkspaceCommandPaletteItem]
    private(set) var selectedIndex = 0
    var query = "" {
        didSet {
            guard query != oldValue else { return }
            results = WorkspaceCommandPalette.results(items, query: query)
            selectedIndex = 0
        }
    }

    init(items: [WorkspaceCommandPaletteItem]) {
        self.items = items
        results = WorkspaceCommandPalette.results(items, query: "")
    }

    var selected: WorkspaceCommandPaletteItem? { results.indices.contains(selectedIndex) ? results[selectedIndex] : nil }

    func moveSelection(by step: Int) {
        selectedIndex = WorkspaceCommandPalette.nextIndex(selectedIndex, by: step, count: results.count)
    }

    /// Command 1 to 9 pick the first nine rows.
    func item(numbered number: Int) -> WorkspaceCommandPaletteItem? {
        results.indices.contains(number - 1) ? results[number - 1] : nil
    }
}

/// The iPad's command palette, opened with Command K (RN `CommandPalette.tsx`).
struct WorkspaceCommandPaletteView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @ScaledMetric(relativeTo: .body) private var iconWidth: CGFloat = 28
    @FocusState private var searchFocused: Bool
    @Bindable var model: WorkspaceCommandPaletteModel
    let onRun: (WorkspaceCommandPaletteItem) -> Void
    let onClose: () -> Void

    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    private func text(_ key: String, _ english: String) -> String {
        WorkspaceCommandPalette.text(key, english, locale: effectiveLocale)
    }

    var body: some View {
        GeometryReader { proxy in
            ZStack(alignment: .top) {
                Color.black.opacity(palette.isDark ? 0.5 : 0.25)
                    .ignoresSafeArea()
                    .contentShape(Rectangle())
                    .onTapGesture(perform: onClose)
                    .accessibilityElement()
                    .accessibilityLabel(text("close", "Close command palette"))
                    .accessibilityAddTraits(.isButton)
                    .accessibilityAction(.default, onClose)
                panel
                    .frame(maxWidth: 600, maxHeight: min(480, max(200, proxy.size.height - 48)), alignment: .top)
                    .fixedSize(horizontal: false, vertical: model.results.isEmpty)
                    .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
                    .padding(.top, 24)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        }
        .accessibilityElement(children: .contain)
        .accessibilityAddTraits(.isModal)
        .accessibilityAction(.escape, onClose)
        .onAppear { searchFocused = true }
    }

    private var panel: some View {
        VStack(spacing: 0) {
            searchField
            Rectangle()
                .fill(palette.hairlineColor)
                .frame(height: GoatTokens.Layout.hairlineWidth)
            if model.results.isEmpty {
                Text(text("no_results", "No results"))
                    .font(.body)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .frame(maxWidth: .infinity)
                    .padding(.vertical, 32)
            } else {
                list
            }
        }
        .background(palette.card.color, in: RoundedRectangle(cornerRadius: GoatTokens.Radius.expandedCard, style: .continuous))
        .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.expandedCard, style: .continuous))
        .overlay {
            RoundedRectangle(cornerRadius: GoatTokens.Radius.expandedCard, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
        }
        .shadow(color: Color.black.opacity(palette.isDark ? 0.45 : 0.16), radius: 24, x: 0, y: 12)
    }

    private var searchField: some View {
        HStack(spacing: 12) {
            Image(systemName: "magnifyingglass")
                .font(.body)
                .foregroundStyle(palette.iconMuted.color)
                .accessibilityHidden(true)
            TextField(text("search_placeholder", "Search commands, projects, and threads…"), text: $model.query)
                .font(.body)
                .foregroundStyle(palette.foreground.color)
                .textFieldStyle(.plain)
                .focused($searchFocused)
                .submitLabel(.go)
                .onSubmit(runSelected)
                .onKeyPress(.downArrow, phases: [.down, .repeat]) { _ in press { model.moveSelection(by: 1) } }
                .onKeyPress(.upArrow, phases: [.down, .repeat]) { _ in press { model.moveSelection(by: -1) } }
                .onKeyPress(.escape, phases: .down) { _ in press(onClose) }
                #if os(iOS)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                #endif
                .accessibilityLabel(text("search_label", "Search commands, projects, and threads"))
                .accessibilityIdentifier("command-palette-search")
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .frame(minHeight: 52)
    }

    private var list: some View {
        ScrollViewReader { scroll in
            ScrollView {
                LazyVStack(spacing: 0) {
                    ForEach(Array(model.results.enumerated()), id: \.element.id) { index, item in
                        row(item, index: index)
                    }
                }
                .padding(8)
            }
            .onChange(of: model.selectedIndex) { _, _ in
                if let id = model.selected?.id { scroll.scrollTo(id) }
            }
        }
    }

    private func row(_ item: WorkspaceCommandPaletteItem, index: Int) -> some View {
        let selected = index == model.selectedIndex
        return Button { onRun(item) } label: {
            HStack(spacing: 12) {
                Image(systemName: item.symbol)
                    .font(.body)
                    .foregroundStyle(palette.icon.color)
                    .frame(width: iconWidth)
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 2) {
                    Text(item.title)
                        .font(.body)
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(1)
                    if let detail = item.detail, !detail.isEmpty {
                        Text(detail)
                            .font(.footnote)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(1)
                    }
                }
                Spacer(minLength: 8)
                if index < 9 {
                    Text("⌘\(index + 1)")
                        .font(.footnote.monospacedDigit())
                        .foregroundStyle(palette.foregroundMuted.color)
                        .accessibilityHidden(true)
                }
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 6)
            .frame(minHeight: 48)
            .background(selected ? palette.rowSelected.color : Color.clear, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .id(item.id)
        .accessibilityAddTraits(selected ? .isSelected : [])
    }

    private func runSelected() {
        if let item = model.selected { onRun(item) } else { searchFocused = true }
    }

    /// Keys that an input method is still using to compose text stay with it.
    private func press(_ action: () -> Void) -> KeyPress.Result {
        guard !GoatTextComposition.isActive else { return .ignored }
        action()
        return .handled
    }
}

enum WorkspaceClipboard {
    @MainActor
    static func copy(_ text: String) {
        #if canImport(UIKit) && os(iOS)
        UIPasteboard.general.string = text
        #elseif canImport(AppKit)
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(text, forType: .string)
        #endif
    }
}
