import SwiftUI

// RN: MobileConnectorBrandChip.tsx:13-77, 112-300.
enum SettingsConnectorBrand: String, CaseIterable, Sendable {
    case gmail, calendar, drive, docs, sheets, slides, github, notion, linear, figma, sentry, supabase, cloudflare, apple, slack, discord, telegram, generic
    static func resolve(id: String, preset: String?) -> Self {
        for raw in [preset, id].compactMap({ $0?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() }).filter({ !$0.isEmpty }) {
            if raw == "gmail" || raw.hasPrefix("gmail-") || raw.hasPrefix("google-mail") { return .gmail }
            if raw == "google-calendar" || raw.contains("calendar") { return .calendar }
            if raw == "google-drive" || raw.contains("drive") { return .drive }
            if raw == "google-docs" || raw.contains("gdocs") || raw.hasSuffix("-docs") { return .docs }
            if raw == "google-sheets" || raw.contains("sheets") { return .sheets }
            if raw == "google-slides" || raw.contains("slides") { return .slides }
            for brand in [Self.github, .notion, .linear, .figma, .sentry, .supabase, .cloudflare, .slack, .discord, .telegram] {
                if raw == brand.rawValue || raw.hasPrefix(brand.rawValue + "-") { return brand }
            }
            if raw == "apple-apps" || raw.hasPrefix("apple-") || raw.contains("macos-apps") || raw == "macos" { return .apple }
        }
        return .generic
    }

    var channel: GoatChannelKind? {
        switch self {
        case .discord: .discord
        default: nil
        }
    }

    var path: String {
        switch self {
        case .gmail: "M5 5h14a2.5 2.5 0 0 1 2.5 2.5v9A2.5 2.5 0 0 1 19 19H5a2.5 2.5 0 0 1-2.5-2.5v-9A2.5 2.5 0 0 1 5 5ZM3.5 7.2 12 13.4l8.5-6.2M6.5 18.5v-8.4M17.5 18.5v-8.4"
        case .calendar: "M6 4.5h12a2.5 2.5 0 0 1 2.5 2.5v11A2.5 2.5 0 0 1 18 20.5H6A2.5 2.5 0 0 1 3.5 18V7A2.5 2.5 0 0 1 6 4.5ZM3.5 9.5h17M8 3v3M16 3v3M8.5 13.5h2.4a1.1 1.1 0 0 1 0 2.2H9.6m1.3 0a1.15 1.15 0 0 1 0 2.3H8.5M14.8 14.3l1.2-.8V18"
        case .drive: "M8.8 4h6.4l6 10.4-3.2 5.6H6l-3.2-5.6L8.8 4ZM8.8 4 15.2 15.1M15.2 4 8.8 15.1M3.2 14.4h17.6"
        case .docs: "M6.5 3h7.8L19 7.7V19.5A1.5 1.5 0 0 1 17.5 21h-11A1.5 1.5 0 0 1 5 19.5v-15A1.5 1.5 0 0 1 6.5 3ZM14 3v5h5M8.5 11.5h7M8.5 14.5h7M8.5 17.5h4.5"
        case .sheets: "M6.5 3h7.8L19 7.7V19.5A1.5 1.5 0 0 1 17.5 21h-11A1.5 1.5 0 0 1 5 19.5v-15A1.5 1.5 0 0 1 6.5 3ZM14 3v5h5M8 11.5h8v6.5H8v-6.5ZM8 14.75h8M12 11.5V18"
        case .slides: "M6.5 3h7.8L19 7.7V19.5A1.5 1.5 0 0 1 17.5 21h-11A1.5 1.5 0 0 1 5 19.5v-15A1.5 1.5 0 0 1 6.5 3ZM14 3v5h5M9 11.5h6a1 1 0 0 1 1 1v3.5a1 1 0 0 1-1 1H9a1 1 0 0 1-1-1v-3.5a1 1 0 0 1 1-1Z"
        case .notion: "M5 5.2 15.2 4.2 19 6.6V18.8L8.4 19.8 5 16.8V5.2ZM9 16V9.2l5.6 6.4V9"
        case .linear: "M20.5 12a8.5 8.5 0 1 1-17 0 8.5 8.5 0 0 1 17 0ZM5.6 13.4 10.6 18.4M4.8 9.6 14.4 19.2M7.6 6.6 17.4 16.4"
        case .figma: "M9.5 3.5h5a2.75 2.75 0 0 1 0 5.5h-5a2.75 2.75 0 0 1 0-5.5ZM9.5 9h2.75v5.5H9.5a2.75 2.75 0 0 1 0-5.5ZM9.5 14.5h2.75v2.75a2.75 2.75 0 1 1-2.75-2.75ZM17.75 11.75a2.75 2.75 0 1 1-5.5 0 2.75 2.75 0 0 1 5.5 0Z"
        case .sentry: "M12 4 20 18.2h-3.4a7.6 7.6 0 0 0-7.4-6.4M4 18.2h4.2a4.3 4.3 0 0 1 3.8 0h2.8M12 4 7.2 12.6"
        case .supabase: "M13 3.2 5.2 13.4h6.5L11 20.8l7.8-10.2h-6.5L13 3.2Z"
        case .cloudflare: "M6.8 17.5h11a3.2 3.2 0 0 0 .4-6.38 4.8 4.8 0 0 0-9.12-1.45A3.6 3.6 0 0 0 6.8 17.5ZM4 14.5h2M3.5 11.5l1.8.6"
        case .apple: "M5.6 4h3.3a1.6 1.6 0 0 1 1.6 1.6v3.3a1.6 1.6 0 0 1-1.6 1.6H5.6A1.6 1.6 0 0 1 4 8.9V5.6A1.6 1.6 0 0 1 5.6 4ZM15.1 4h3.3A1.6 1.6 0 0 1 20 5.6v3.3a1.6 1.6 0 0 1-1.6 1.6h-3.3a1.6 1.6 0 0 1-1.6-1.6V5.6A1.6 1.6 0 0 1 15.1 4ZM5.6 13.5h3.3a1.6 1.6 0 0 1 1.6 1.6v3.3A1.6 1.6 0 0 1 8.9 20H5.6A1.6 1.6 0 0 1 4 18.4v-3.3a1.6 1.6 0 0 1 1.6-1.6ZM16.75 13.75v6M13.75 16.75h6"
        case .github: "M12 2.25a9.75 9.75 0 0 0-3.08 19c.49.09.67-.21.67-.47v-1.7c-2.72.59-3.3-1.15-3.3-1.15-.44-1.13-1.09-1.43-1.09-1.43-.89-.61.07-.6.07-.6.98.07 1.5 1.01 1.5 1.01.87 1.5 2.29 1.07 2.85.82.09-.63.34-1.07.62-1.31-2.17-.25-4.46-1.09-4.46-4.84 0-1.07.38-1.94 1.01-2.63-.1-.25-.44-1.24.1-2.59 0 0 .82-.26 2.68 1a9.33 9.33 0 0 1 4.88 0c1.86-1.26 2.68-1 2.68-1 .54 1.35.2 2.34.1 2.59.63.69 1.01 1.56 1.01 2.63 0 3.76-2.29 4.59-4.47 4.83.35.3.66.9.66 1.81v2.68c0 .26.18.57.68.47A9.75 9.75 0 0 0 12 2.25Z"
        // RN MobileConnectorBrandChip monochrome stroked Slack & Telegram silhouettes
        case .slack: "M6.5 14a1.75 1.75 0 1 1-1.75-1.75H6.5V14Zm.9 0a1.75 1.75 0 0 1 3.5 0v4.5a1.75 1.75 0 1 1-3.5 0V14ZM10 6.5a1.75 1.75 0 1 1 1.75-1.75V6.5H10Zm0 .9a1.75 1.75 0 0 1 0 3.5H5.5a1.75 1.75 0 1 1 0-3.5H10ZM17.5 10a1.75 1.75 0 1 1 1.75 1.75H17.5V10Zm-.9 0a1.75 1.75 0 0 1-3.5 0V5.5a1.75 1.75 0 1 1 3.5 0V10ZM14 17.5a1.75 1.75 0 1 1-1.75 1.75V17.5H14Zm0-.9a1.75 1.75 0 0 1 0-3.5h4.5a1.75 1.75 0 1 1 0 3.5H14Z"
        case .telegram: "M20.5 4.5 3.5 11.2l6.1 2.1 2.4 6.2 2.8-3.8 4.4 3.1 1.3-14.3ZM9.6 13.3l7.2-5.4"
        case .discord, .generic: "M12 22v-5M9 8V3M15 8V3M18 8v5a6 6 0 0 1-12 0V8h12Z"
        }
    }
}

private struct SettingsConnectorBrandShape: Shape {
    let brand: SettingsConnectorBrand
    func path(in rect: CGRect) -> Path { GoatSVGPathParser.parse(brand.path).makePath(viewBox: CGRect(x: 0, y: 0, width: 24, height: 24), in: rect) }
}

/// RN MobileConnectorBrandChip: rounded-square bordered tile (`32×32 rounded-lg` or `24×24 rounded-md` on `bg-screen`).
struct SettingsConnectorBrandChip: View {
    @Environment(\.goatPalette) private var palette
    let id: String
    var preset: String? = nil
    var small = false
    /// A larger tile for the Connect Apps list and its sheets.
    var edge: CGFloat?
    private var brand: SettingsConnectorBrand { .resolve(id: id, preset: preset) }

    var body: some View {
        let boxSize: CGFloat = edge ?? (small ? 24 : 32)
        let glyphSize: CGFloat = edge.map { $0 * 0.52 } ?? (small ? 13 : 16)
        let radius: CGFloat = edge.map { $0 * 0.25 } ?? (small ? 6 : 8)
        Group {
            if let channel = brand.channel {
                GoatChannelGlyph(channel: channel, size: glyphSize, renderingMode: .monochrome)
            } else if brand == .github {
                SettingsConnectorBrandShape(brand: brand)
                    .fill(style: FillStyle(eoFill: true))
                    .frame(width: glyphSize, height: glyphSize)
            } else {
                SettingsConnectorBrandShape(brand: brand)
                    .stroke(style: StrokeStyle(lineWidth: glyphSize * 1.65 / 24, lineCap: .round, lineJoin: .round))
                    .frame(width: glyphSize, height: glyphSize)
            }
        }
        .foregroundStyle(palette.foreground.color)
        .frame(width: boxSize, height: boxSize)
        .background(palette.screen.color)
        .clipShape(RoundedRectangle(cornerRadius: radius, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: radius, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
        .accessibilityHidden(true)
    }
}
