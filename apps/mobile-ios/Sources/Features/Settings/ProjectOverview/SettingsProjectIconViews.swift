import SwiftUI

/// `ProjectIconColor` as the web and React Native apps draw it (Tailwind 500, apps/mobile/src/lib/projectIcon.ts).
enum SettingsProjectIconPalette {
    private static let hexByName: [String: UInt32] = [
        "gray": 0x6B7280, "red": 0xEF4444, "orange": 0xF97316, "amber": 0xF59E0B, "yellow": 0xEAB308, "lime": 0x84CC16,
        "green": 0x22C55E, "emerald": 0x10B981, "teal": 0x14B8A6, "cyan": 0x06B6D4, "sky": 0x0EA5E9, "blue": 0x3B82F6,
        "indigo": 0x6366F1, "violet": 0x8B5CF6, "purple": 0xA855F7, "fuchsia": 0xD946EF, "pink": 0xEC4899, "rose": 0xF43F5E,
    ]

    static func color(_ name: String) -> Color { GoatHexColor(hex: hexByName[name] ?? 0x6B7280).color }
}

/// The project's icon, or the plain folder when it has none.
struct SettingsProjectIconTile: View {
    @Environment(\.goatPalette) private var palette
    let icon: SettingsProjectIcon?
    let title: String
    var side: CGFloat = 48

    var body: some View {
        ZStack {
            RoundedRectangle(cornerRadius: side / 4, style: .continuous).fill(background)
            mark
        }
        .frame(width: side, height: side)
        .accessibilityHidden(true)
    }

    private var background: Color {
        switch icon {
        case .monogram(_, let color), .symbol(_, let color): SettingsProjectIconPalette.color(color).opacity(0.15)
        case .emoji, .other, nil: palette.recessedTray.color
        }
    }

    @ViewBuilder private var mark: some View {
        switch icon {
        case .monogram(let text, let color): letters(text, color)
        // The symbol set is the desktop's. As in React Native, the phone draws the project's letters in its color.
        case .symbol(_, let color): letters(SettingsProjectIconDraft.monogram(for: title), color)
        case .emoji(let emoji): Text(emoji).font(.system(size: side * 0.5))
        case .other, nil:
            Image(systemName: "folder").font(.title3).foregroundStyle(palette.icon.color)
        }
    }

    private func letters(_ text: String, _ color: String) -> some View {
        Text(text)
            .font(.system(size: side * 0.38, weight: .semibold))
            .foregroundStyle(SettingsProjectIconPalette.color(color))
            .minimumScaleFactor(0.6)
            .lineLimit(1)
    }
}

/// Edits the icon of every checkout on the page (web ProjectIconEditorRow).
struct SettingsProjectIconSheet: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.dismiss) private var dismiss
    let model: SettingsProjectEditingModel
    let members: [SettingsProjectOverviewMember]
    let title: String
    private let current: SettingsProjectIcon?
    @State private var draft: SettingsProjectIconDraft
    @State private var saving = false

    init(model: SettingsProjectEditingModel, members: [SettingsProjectOverviewMember], title: String) {
        self.model = model
        self.members = members
        self.title = title
        current = members.lazy.compactMap { model.record(for: $0)?.icon }.first
        _draft = State(initialValue: SettingsProjectIconDraft(icon: current, title: title))
    }

    private var kinds: [SettingsProjectIconDraft.Kind] {
        if case .symbol = current { return [.monogram, .emoji, .symbol] }
        return [.monogram, .emoji]
    }

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    HStack {
                        Spacer()
                        SettingsProjectIconTile(icon: draft.icon, title: title, side: 72)
                        Spacer()
                    }
                    .listRowBackground(Color.clear)
                }
                Section {
                    Picker(SettingsProjectEditL10n.iconStyle, selection: $draft.kind) {
                        ForEach(kinds, id: \.self) { Text(name($0)).tag($0) }
                    }
                    .pickerStyle(.segmented)
                    switch draft.kind {
                    case .monogram:
                        TextField(SettingsProjectEditL10n.monogram, text: $draft.monogram).autocorrectionDisabled()
                    case .emoji:
                        TextField(SettingsProjectEditL10n.emoji, text: $draft.emoji)
                    case .symbol:
                        LabeledContent(SettingsProjectEditL10n.symbol, value: draft.symbolName)
                    }
                    if let problem = draft.problem {
                        Text(SettingsProjectEditL10n.problem(problem)).font(.footnote).foregroundStyle(palette.danger.color)
                    }
                } footer: {
                    if members.count > 1 { Text(SettingsProjectEditL10n.iconAllCheckouts) }
                }
                if draft.kind != .emoji {
                    Section(SettingsProjectEditL10n.color) { swatches }
                }
                ForEach(members.compactMap { model.errors[$0.id] }.prefix(1), id: \.self) { error in
                    Section { SettingsSectionErrorBanner(text: error) }
                }
                if current != nil {
                    Section {
                        Button(SettingsProjectEditL10n.iconAutomatic) { save(nil) }.disabled(saving)
                    }
                }
            }
            .settingsProjectSheet(SettingsProjectEditL10n.projectIcon, palette: palette, saving: saving, canSave: draft.icon != nil && draft.icon != current) {
                save(draft.icon)
            }
        }
        .onAppear { members.forEach(model.clearError) }
    }

    private var swatches: some View {
        LazyVGrid(columns: [GridItem(.adaptive(minimum: GoatTokens.Layout.minTouchTarget), spacing: 4)], spacing: 4) {
            ForEach(SettingsProjectIconDraft.colors, id: \.self) { name in
                Button { draft.color = name } label: {
                    Circle()
                        .fill(SettingsProjectIconPalette.color(name))
                        .frame(width: 26, height: 26)
                        .padding(4)
                        .overlay { if draft.color == name { Circle().stroke(palette.foreground.color, lineWidth: 2) } }
                        .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(SettingsProjectEditL10n.colorName(name))
                .accessibilityAddTraits(draft.color == name ? .isSelected : [])
            }
        }
    }

    private func name(_ kind: SettingsProjectIconDraft.Kind) -> String {
        switch kind {
        case .monogram: SettingsProjectEditL10n.monogram
        case .emoji: SettingsProjectEditL10n.emoji
        case .symbol: SettingsProjectEditL10n.symbol
        }
    }

    private func save(_ icon: SettingsProjectIcon?) {
        guard !saving else { return }
        saving = true
        Task {
            if await model.saveIcon(icon, members: members) { dismiss() }
            saving = false
        }
    }
}

extension View {
    /// The bars and background every project edit sheet shares.
    func settingsProjectSheet(
        _ title: String, palette: GoatColorPalette, saving: Bool, canSave: Bool,
        saveTitle: String = SettingsProjectEditL10n.save, onSave: @escaping () -> Void
    ) -> some View {
        modifier(SettingsProjectSheetChrome(title: title, saving: saving, canSave: canSave, saveTitle: saveTitle, onSave: onSave))
            .tint(palette.primary.color)
    }
}

private struct SettingsProjectSheetChrome: ViewModifier {
    @Environment(\.goatPalette) private var palette
    @Environment(\.dismiss) private var dismiss
    let title: String
    let saving: Bool
    let canSave: Bool
    let saveTitle: String
    let onSave: () -> Void

    func body(content: Content) -> some View {
        content
            .scrollContentBackground(.hidden)
            .background(palette.sheet.color.ignoresSafeArea())
            .navigationTitle(title)
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(SettingsProjectEditL10n.cancel) { dismiss() }.disabled(saving)
                }
                ToolbarItem(placement: .confirmationAction) {
                    if saving { ProgressView() } else { Button(saveTitle, action: onSave).disabled(!canSave) }
                }
            }
            .interactiveDismissDisabled(saving)
    }
}
