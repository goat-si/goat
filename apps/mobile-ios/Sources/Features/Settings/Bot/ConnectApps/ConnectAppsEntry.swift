import SwiftUI

/// The way in to Connect Apps from Settings > Connectors. The Bots tab has it in its header.
struct ConnectAppsEntryRow: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let showsDot: Bool
    let onOpen: () -> Void

    var body: some View {
        let language = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        Button(action: onOpen) {
            HStack(spacing: 12) {
                ConnectAppsPlugGlyph(size: 20)
                    .foregroundStyle(palette.icon.color)
                    .frame(width: 40, height: 40)
                    .background(palette.groupedCard.color, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 2) {
                    Text(ConnectAppsText.title.string(language)).goatScaledFont(size: 16, weight: .semibold).foregroundStyle(palette.foreground.color)
                    Text((showsDot ? ConnectAppsText.needsSignInHint : .entrySubtitle).string(language))
                        .goatScaledFont(size: 13).foregroundStyle(palette.foregroundMuted.color)
                }
                .multilineTextAlignment(.leading)
                .fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: 8)
                if showsDot { ConnectAppsDot() }
                Image(systemName: "chevron.right").font(.system(size: 13, weight: .semibold)).foregroundStyle(palette.iconMuted.color).accessibilityHidden(true)
            }
            .padding(14)
            .frame(maxWidth: .infinity, alignment: .leading)
            .goatCardStyle(palette)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(.isButton)
    }
}

/// The plug of the connector set, drawn at any size.
struct ConnectAppsPlugGlyph: View {
    let size: CGFloat
    var body: some View {
        GoatSVGPathShape(parsedPath: GoatSVGPathParser.parse(SettingsConnectorBrand.generic.path), viewBox: CGRect(x: 0, y: 0, width: 24, height: 24))
            .stroke(style: StrokeStyle(lineWidth: size * 1.9 / 24, lineCap: .round, lineJoin: .round))
            .frame(width: size, height: size)
    }
}

private struct ConnectAppsPresentation: ViewModifier {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Binding var isPresented: Bool
    let model: SettingsBotConnectorsModel
    let openSettings: (SettingsRouteName) -> Void
    let onClosed: () -> Void
    @State private var next: SettingsRouteName?

    func body(content: Content) -> some View {
        content.sheet(isPresented: $isPresented, onDismiss: {
            let page = next
            next = nil
            onClosed()
            // The sheet is gone, so the page opens where the person can see it.
            if let page { openSettings(page) }
        }) {
            ConnectAppsSheet(model: model, openSettings: { next = $0 })
                .environment(\.goatPalette, palette)
                .environment(\.locale, GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
        }
    }
}

extension View {
    func connectAppsSheet(
        isPresented: Binding<Bool>, model: SettingsBotConnectorsModel, onClosed: @escaping () -> Void = {},
        openSettings: @escaping (SettingsRouteName) -> Void
    ) -> some View {
        modifier(ConnectAppsPresentation(isPresented: isPresented, model: model, openSettings: openSettings, onClosed: onClosed))
    }
}
