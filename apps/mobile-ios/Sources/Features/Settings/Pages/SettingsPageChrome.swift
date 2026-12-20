import SwiftUI

struct SettingsInsetList<Content: View>: View {
    @Environment(\.goatPalette) private var palette
    let title: String
    private let content: Content

    init(title: String, @ViewBuilder content: () -> Content) {
        self.title = title
        self.content = content()
    }

    var body: some View {
        List { content }
            #if os(iOS)
            .listStyle(.insetGrouped)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .scrollContentBackground(.hidden)
            .background(palette.screen.color)
            .navigationTitle(title)
    }
}

struct SettingsMarkedChoiceRow: View {
    @Environment(\.goatPalette) private var palette
    let choice: SettingsMarkedChoice
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            HStack(alignment: .firstTextBaseline, spacing: 12) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(choice.label)
                        .font(.body)
                        .foregroundStyle(palette.foreground.color)
                    if !choice.detail.isEmpty {
                        Text(choice.detail)
                            .font(.subheadline)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                Spacer(minLength: 8)
                if choice.isSelected {
                    Image(systemName: "checkmark")
                        .font(.body.weight(.semibold))
                        .foregroundStyle(palette.icon.color)
                        .accessibilityHidden(true)
                }
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(choice.isSelected ? [.isButton, .isSelected] : .isButton)
        .listRowBackground(palette.card.color)
    }
}

struct SettingsSymbolToggle: View {
    @Environment(\.goatPalette) private var palette
    let symbol: String?
    let label: String
    var subtitle: String? = nil
    @Binding var isOn: Bool

    var body: some View {
        Toggle(isOn: $isOn) {
            HStack(alignment: .firstTextBaseline, spacing: 12) {
                if let symbol {
                    Image(systemName: symbol)
                        .font(.body)
                        .foregroundStyle(palette.icon.color)
                        .frame(width: 24)
                        .accessibilityHidden(true)
                }
                VStack(alignment: .leading, spacing: 2) {
                    Text(label)
                        .font(.body)
                        .foregroundStyle(palette.foreground.color)
                    if let subtitle {
                        Text(subtitle)
                            .font(.subheadline)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
            }
        }
        // RN ThemedSwitch: the active track is the neutral primary ink (mobileTheme.ts:447).
        .tint(palette.primary.color)
        .listRowBackground(palette.card.color)
    }
}

struct SettingsChoicePage: View {
    @Environment(\.goatPalette) private var palette
    let title: String
    var sectionTitle: String? = nil
    var footer: String? = nil
    let choices: [SettingsMarkedChoice]
    let select: (String) -> Void

    var body: some View {
        SettingsInsetList(title: title) {
            Section {
                ForEach(choices) { choice in
                    SettingsMarkedChoiceRow(choice: choice) { select(choice.id) }
                }
            } header: {
                if let sectionTitle {
                    Text(sectionTitle)
                        .goatFont(.caption, emphasized: true)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .textCase(nil)
                }
            } footer: {
                if let footer {
                    Text(footer)
                        .goatFont(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
            }
        }
    }
}

