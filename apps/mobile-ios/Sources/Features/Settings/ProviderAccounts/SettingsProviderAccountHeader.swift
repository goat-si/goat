import SwiftUI

/// The account's brand, colour, name and masked sign-in, on top of its row (ProviderInstanceCard.tsx).
struct SettingsProviderAccountHeader: View {
    @Environment(\.goatPalette) private var palette
    let provider: SettingsProviderAccount

    var name: String {
        SettingsProviderAccountsSelection.displayName(
            driver: provider.driver, instanceID: provider.instanceID, displayName: provider.displayName,
            accountName: provider.accountName, modelRoute: provider.modelRoute
        )
    }
    /// "Codex · b•••@gmail.com"; the provider's name is left out when the account already carries it.
    var detail: String {
        let driver = ProviderAccountIdentity.driverName(provider.driver)
        let signIn = provider.authStatus.lowercased() == "authenticated" ? ProviderAccountIdentity.masked(provider.email) : nil
        let isShown = signIn.map(name.contains) ?? true
        return [driver == name ? nil : driver, isShown ? nil : signIn].compactMap { $0 }.joined(separator: " · ")
    }

    var body: some View {
        HStack(spacing: 12) {
            ProviderAccountMark(
                kind: ProviderAccountIdentity.kind(driver: provider.driver, instanceID: provider.instanceID, label: provider.displayName),
                accentColor: provider.accentColor, size: 22, surface: palette.groupedCard.color
            )
            VStack(alignment: .leading, spacing: 2) {
                Text(name).font(.headline).foregroundStyle(palette.foreground.color)
                if !detail.isEmpty { Text(detail).font(.subheadline).foregroundStyle(palette.foregroundMuted.color) }
            }
            Spacer(minLength: 0)
        }
        .accessibilityElement(children: .combine)
    }
}

/// The preset colours, "none", and any other colour through the system picker.
struct SettingsProviderAccentPicker: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.self) private var environment
    @Binding var selection: String?

    private var copyLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }
    private var custom: Binding<Color> {
        Binding(
            get: { (ProviderAccentPalette.parse(selection) ?? ProviderAccentPalette.swatches[0]).color },
            set: { color in
                let resolved = color.resolve(in: environment)
                func channel(_ value: Float) -> UInt8 { UInt8((min(1, max(0, value)) * 255).rounded()) }
                selection = GoatHexColor(red: channel(resolved.red), green: channel(resolved.green), blue: channel(resolved.blue)).hexString
            }
        )
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(ProviderAccountL10n.text("Account color", "계정 색상", locale: copyLocale))
                .font(.footnote).foregroundStyle(palette.foregroundMuted.color)
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 0) {
                    ForEach(ProviderAccentPalette.swatches, id: \.self) { swatch($0) }
                    ColorPicker(ProviderAccountL10n.text("Custom color", "직접 선택", locale: copyLocale), selection: custom, supportsOpacity: false)
                        .labelsHidden()
                        .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget)
                    if selection != nil {
                        Button { selection = nil } label: {
                            Image(systemName: "xmark").font(.footnote.weight(.semibold)).foregroundStyle(palette.iconMuted.color)
                                .goatMinTouchTarget()
                        }
                        .accessibilityLabel(ProviderAccountL10n.text("Use the default color", "기본 색상 사용", locale: copyLocale))
                    }
                }
            }
            .scrollBounceBehavior(.basedOnSize, axes: .horizontal)
        }
        .buttonStyle(.plain)
    }

    private func swatch(_ color: GoatHexColor) -> some View {
        let selected = selection == color.hexString
        return Button { selection = color.hexString } label: {
            Circle().fill(color.color).frame(width: 22, height: 22)
                .padding(3)
                .overlay(Circle().strokeBorder(selected ? palette.foreground.color : Color.clear, lineWidth: 1.5))
                .goatMinTouchTarget()
        }
        .accessibilityLabel(ProviderAccentPalette.name(color.hexString, locale: copyLocale))
        .accessibilityAddTraits(selected ? .isSelected : [])
    }
}

/// Changes the colour alone. It is kept on this phone, so it also works where accounts are managed on the computer.
struct SettingsProviderAccentRow: View {
    @Environment(\.locale) private var locale
    let environmentID: String
    let provider: SettingsProviderAccount
    let client: any GoatCoreClientProtocol
    let onChange: @MainActor () async -> Void
    @State private var expanded = false
    @State private var errorMessage: String?
    /// The colour being chosen, shown before it is saved.
    @State private var draft: Draft?
    @State private var saving: Task<Void, Never>?

    private struct Draft { let accent: String? }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if expanded {
                SettingsProviderAccentPicker(selection: Binding(get: { draft.map(\.accent) ?? provider.accentColor }, set: { save($0) }))
            } else {
                Button(ProviderAccountL10n.text("Change color", "색상 변경", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)),
                       systemImage: "paintpalette") { expanded = true }
                    .buttonStyle(.settingsRowAction)
            }
            if let errorMessage { SettingsProviderErrorLine(text: errorMessage) }
        }
    }

    /// The system picker sends every colour of a drag. Only the one it rests on is saved, so an older one can never land last.
    private func save(_ accent: String?) {
        draft = Draft(accent: accent)
        saving?.cancel()
        saving = Task {
            guard (try? await Task.sleep(for: .milliseconds(250))) != nil else { return }
            do {
                errorMessage = nil
                try await client.setProviderAccountAccent(environmentID: environmentID, instanceID: provider.instanceID, accentColor: accent)
                await onChange()
            } catch {
                errorMessage = SettingsProviderErrorText.message(error, fallback: ProviderAccountL10n.text("Could not change the color.", "색상을 변경하지 못했습니다."))
            }
            if !Task.isCancelled { draft = nil }
        }
    }
}
