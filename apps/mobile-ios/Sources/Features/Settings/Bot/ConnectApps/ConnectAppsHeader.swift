import SwiftUI

/// Close, title, and the button that shows the apps already on the computer.
struct ConnectAppsHeader: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.dynamicTypeSize) private var typeSize
    let connectedCount: Int
    let hasInstalledApps: Bool
    let showsDot: Bool
    @Binding var showsInstalled: Bool
    let onClose: () -> Void

    var body: some View {
        let language = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        VStack(spacing: 4) {
            HStack(spacing: 8) {
                Button(action: onClose) {
                    Image(systemName: "xmark")
                        .font(.system(size: 15, weight: .semibold))
                        .foregroundStyle(palette.icon.color)
                        .frame(width: 34, height: 34)
                        .background(palette.groupedCard.color, in: Circle())
                        .goatMinTouchTarget()
                }
                .buttonStyle(.plain)
                .accessibilityLabel(GoatL10n.string(.actionClose, locale: language))
                Text(ConnectAppsText.title.string(language))
                    .goatScaledFont(size: 17, weight: .semibold)
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
                    .minimumScaleFactor(0.8)
                    .accessibilityAddTraits(.isHeader)
                Spacer(minLength: 8)
                if hasInstalledApps, !typeSize.isAccessibilitySize { countButton(language) }
            }
            if hasInstalledApps, typeSize.isAccessibilitySize {
                countButton(language).frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        .padding(.leading, 11)
        .padding(.trailing, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.top, 14)
        .padding(.bottom, 6)
    }

    private func countButton(_ language: Locale) -> some View {
        Button { showsInstalled.toggle() } label: {
            HStack(spacing: 6) {
                if showsDot { ConnectAppsDot() }
                Text(ConnectAppsText.connectedCount.format(language, connectedCount))
                    .goatScaledFont(size: 14, weight: .medium)
                    .monospacedDigit()
                    .lineLimit(1)
            }
            .foregroundStyle(showsInstalled ? palette.primaryForeground.color : palette.foreground.color)
            .padding(.horizontal, 14)
            .frame(minHeight: 34)
            .background(showsInstalled ? palette.primary.color : palette.groupedCard.color, in: Capsule())
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .fixedSize(horizontal: true, vertical: false)
        .accessibilityAddTraits(showsInstalled ? [.isSelected] : [])
        .accessibilityHint(showsDot ? ConnectAppsText.needsSignInHint.string(language) : ConnectAppsText.connectedTitle.string(language))
    }
}

/// The one mark for "an app needs you to sign in again".
struct ConnectAppsDot: View {
    @Environment(\.goatPalette) private var palette
    var body: some View {
        Circle().fill(palette.attention.color).frame(width: 8, height: 8).accessibilityHidden(true)
    }
}

/// Names the computer the apps belong to, with a choice when several are paired.
struct ConnectAppsComputerRow: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable var model: SettingsBotConnectorsModel

    var body: some View {
        let language = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        if let computer = model.selectedComputer {
            Group {
                if model.computers.count > 1 {
                    Menu {
                        Picker(ConnectAppsText.chooseComputer.string(language), selection: Binding(
                            get: { model.selectedComputerID ?? "" }, set: { id in Task { await model.selectComputer(id) } }
                        )) {
                            ForEach(model.computers) { item in
                                Text(item.connected ? item.label : ConnectAppsText.computerOffline.format(language, item.label)).tag(item.id)
                            }
                        }
                    } label: { label(computer, language, opens: true) }
                    .buttonStyle(.plain)
                    .accessibilityHint(ConnectAppsText.chooseComputer.string(language))
                } else {
                    label(computer, language, opens: false)
                }
            }
            .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding + 4)
            .padding(.bottom, -12)
        }
    }

    private func label(_ computer: SettingsConnectorComputer, _ language: Locale, opens: Bool) -> some View {
        let name = computer.connected ? computer.label : ConnectAppsText.computerOffline.format(language, computer.label)
        return HStack(spacing: 6) {
            Image(systemName: "desktopcomputer").font(.system(size: 13, weight: .medium)).foregroundStyle(palette.iconMuted.color).accessibilityHidden(true)
            Text(ConnectAppsText.computerRow.format(language, name))
                .goatScaledFont(size: 14)
                .foregroundStyle(palette.foregroundMuted.color)
                .goatSingleLineLabel()
                .truncationMode(.middle)
            if opens {
                Image(systemName: "chevron.up.chevron.down").font(.system(size: 11, weight: .semibold)).foregroundStyle(palette.iconMuted.color).accessibilityHidden(true)
            }
        }
        .frame(minHeight: opens ? GoatTokens.Layout.minTouchTarget : 32, alignment: .leading)
        .contentShape(Rectangle())
    }
}

/// One row of topics. A 34 pt capsule sits in a 44 pt target.
struct ConnectAppsTopicChips: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let topics: [ConnectAppsTopic]
    @Binding var selection: ConnectAppsTopic?

    var body: some View {
        let language = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        ScrollView(.horizontal) {
            HStack(spacing: 8) {
                chip(ConnectAppsText.topicAll.string(language), isSelected: selection == nil) { selection = nil }
                ForEach(topics, id: \.self) { topic in
                    chip(ConnectAppsWords.topic(topic).string(language), isSelected: selection == topic) { selection = topic }
                }
            }
            .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        }
        .scrollIndicators(.hidden)
        .padding(.bottom, -8)
    }

    private func chip(_ title: String, isSelected: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Text(title)
                .goatScaledFont(size: 14, weight: .medium)
                .lineLimit(1)
                .foregroundStyle(isSelected ? palette.primaryForeground.color : palette.foreground.color)
                .padding(.horizontal, 14)
                .frame(minHeight: 34)
                .background(isSelected ? palette.primary.color : palette.groupedCard.color, in: Capsule())
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(isSelected ? [.isSelected] : [])
    }
}

/// The floating search field. It is a bottom inset, so the last row always scrolls clear of it and it rides on the keyboard.
struct ConnectAppsSearchBar: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Binding var text: String
    @FocusState private var isFocused: Bool

    var body: some View {
        let language = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        let placeholder = ConnectAppsText.searchPlaceholder.string(language)
        HStack(spacing: 8) {
            Image(systemName: "magnifyingglass").font(.system(size: 17, weight: .medium)).foregroundStyle(palette.iconMuted.color).accessibilityHidden(true)
            // The field owns the text while a syllable is composed. Nothing here rewrites it.
            TextField(placeholder, text: $text, prompt: Text(placeholder).foregroundStyle(palette.iconMuted.color))
                .goatScaledFont(size: 16)
                .foregroundStyle(palette.foreground.color)
                .textFieldStyle(.plain)
                .focused($isFocused)
                .submitLabel(.search)
                .onSubmit { isFocused = false }
                #if os(iOS)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                #endif
            if !text.isEmpty {
                Button {
                    text = ""
                    isFocused = true
                } label: {
                    Image(systemName: "xmark.circle.fill").font(.system(size: 17)).foregroundStyle(palette.iconMuted.color).goatMinTouchTarget()
                }
                .buttonStyle(.plain)
                .accessibilityLabel(ConnectAppsText.clearSearch.string(language))
            }
        }
        .padding(.leading, 16)
        .padding(.trailing, text.isEmpty ? 16 : 4)
        .frame(minHeight: 48)
        .background(palette.card.color, in: Capsule())
        .overlay(Capsule().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
        .shadow(color: .black.opacity(palette.isDark ? 0.4 : 0.12), radius: 12, y: 4)
        .contentShape(Capsule())
        .onTapGesture { isFocused = true }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.vertical, 8)
    }
}
