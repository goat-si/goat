import SwiftUI
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// Fenced code block (RN `native/CodeBlockFrame.tsx:12-98`, `native/HighlightedCodeBlock.tsx:100-153`): a hairline frame, a
/// header with the language and icon-only wrap and copy buttons over a hairline, syntax-highlighted selectable code body
/// (`S2-P1-3`), and EN/KO localized actions (`S2-P1-14`).
public struct ThreadCodeBlockView: View {
    /// Matches Android `HighlightedCodeBlock.kt` 16,000-character highlighting cap so large dumps stay 120Hz.
    public nonisolated static let maxHighlightUTF8Bytes = 16_000

    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.goatHaptics) private var haptics
    @Environment(\.threadFeedStaticRendering) private var staticRendering
    public let language: String?
    public let code: String
    public let insideBorderedSurface: Bool
    public let isFinal: Bool
    @State private var isWrapped: Bool = false

    public init(language: String?, code: String, insideBorderedSurface: Bool = false, isFinal: Bool = true) {
        self.language = language
        self.code = code
        self.insideBorderedSurface = insideBorderedSurface
        self.isFinal = isFinal
    }

    private static let names: [String: String] = [
        "cc": "C++", "cpp": "C++", "cxx": "C++", "cs": "C#", "csharp": "C#", "graphql": "GraphQL",
        "objc": "Objective-C", "objectivec": "Objective-C", "php": "PHP", "rb": "Ruby", "scss": "SCSS",
        "sql": "SQL", "toml": "TOML", "xml": "XML",
    ]

    /// RN `FENCE_DISPLAY_NAMES`, otherwise the fence capitalized (`HighlightedCodeBlock.tsx:19-35`, `:120`).
    public static func displayName(for fence: String?) -> String {
        let fence = (fence ?? "").trimmingCharacters(in: .whitespaces).lowercased()
        return names[fence] ?? (fence.prefix(1).uppercased() + fence.dropFirst())
    }

    /// Maps markdown fence tags (including `objectivec`, `csharp`, `chart-json`) into `SourceSyntaxLanguage`.
    public nonisolated static func resolvedSyntaxLanguage(for fence: String?) -> SourceSyntaxLanguage {
        let normalized = (fence ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !normalized.isEmpty else { return .plain }
        switch normalized {
        case "objc", "objectivec", "objective-c", "csharp", "c#":
            return .cFamily
        case "chart-json":
            return .json
        case "yml", "yaml", "toml":
            return .yaml
        default:
            return SourceSyntaxLanguage.detect(languageTag: normalized)
        }
    }

    /// Produces a syntax-highlighted `AttributedString` when finalized, within size bounds, and a known language;
    /// otherwise returns plain unstyled text so streaming/huge code fences never drop frames.
    public nonisolated static func highlightedText(
        code: String,
        language: String?,
        palette: GoatColorPalette,
        isDark: Bool,
        isFinal: Bool = true
    ) -> AttributedString {
        guard !code.isEmpty else { return AttributedString(" ") }
        let syntaxLanguage = resolvedSyntaxLanguage(for: language)
        guard isFinal,
              syntaxLanguage != .plain,
              code.utf8.count <= maxHighlightUTF8Bytes else {
            return AttributedString(code)
        }
        return ThreadCodeHighlightCache.text(code, language: syntaxLanguage, palette: palette, isDark: isDark) {
            SourceCodeSyntaxHighlighter.attributedDocument(code, language: syntaxLanguage, palette: palette, isDark: isDark)
        }
    }

    public static func wrapLinesLabel(isWrapped: Bool, locale: Locale = GoatL10n.activeLocale) -> String {
        let ko = GoatL10n.isKoreanLocale(locale)
        if isWrapped {
            return ko ? "줄 바꿈 끄기" : "Disable line wrap"
        }
        return ko ? "줄 바꿈" : "Wrap lines"
    }

    public static func copyCodeLabel(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.isKoreanLocale(locale) ? "코드 복사" : "Copy code"
    }

    public static func copyActionLabel(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.isKoreanLocale(locale) ? "복사" : "Copy"
    }

    public static func copyAsMarkdownLabel(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.isKoreanLocale(locale) ? "마크다운으로 복사" : "Copy as Markdown"
    }

    public var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        let ink = ThreadRNFeedStyle.footerSecondaryInk(for: palette).color
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 14) {
                Text(Self.displayName(for: language))
                    .font(ThreadRNFeedStyle.codeHeaderFont)
                    .foregroundStyle(ink)
                    .lineLimit(1)
                Spacer(minLength: 8)
                if isFinal, !code.isEmpty {
                    ArtifactSaveButton(style: .icon) { ArtifactSaveContent(code: code, language: language) }
                }
                headerButton(
                    symbol: "text.alignleft",
                    label: Self.wrapLinesLabel(isWrapped: isWrapped, locale: effectiveLocale),
                    active: isWrapped
                ) {
                    isWrapped.toggle()
                }
                headerButton(
                    symbol: "doc.on.doc",
                    label: Self.copyCodeLabel(locale: effectiveLocale),
                    active: false
                ) {
                    copy(code)
                }
            }
            .padding(.horizontal, 12)
            .frame(minHeight: 32)
            .contextMenu {
                Button(Self.copyActionLabel(locale: effectiveLocale), systemImage: "doc.on.doc") { copy(code) }
                Button(Self.copyAsMarkdownLabel(locale: effectiveLocale), systemImage: "doc.text") {
                    copy("\u{60}\u{60}\u{60}\(language ?? "")\n\(code)\n\u{60}\u{60}\u{60}")
                }
            }
            .overlay(alignment: .bottom) {
                Rectangle().fill(palette.foreground.color.opacity(0.2)).frame(height: GoatTokens.Layout.borderWidth)
            }

            Group {
                if isWrapped || staticRendering {
                    codeText.fixedSize(horizontal: false, vertical: true)
                } else {
                    ScrollView(.horizontal, showsIndicators: false) {
                        codeText.fixedSize(horizontal: true, vertical: true)
                    }
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(ThreadRNFeedStyle.mdCodeBg(for: palette).color)
        .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 8, style: .continuous)
                .strokeBorder(insideBorderedSurface ? Color.clear : ThreadRNFeedStyle.subtleBorder(for: palette).color, lineWidth: GoatTokens.Layout.borderWidth)
        )
    }

    private var codeText: some View {
        let isDark = RNWorkspaceSurfaces.isDark(palette)
        let rendered = Self.highlightedText(
            code: code,
            language: language,
            palette: palette,
            isDark: isDark,
            isFinal: isFinal
        )
        return Text(rendered)
            .font(ThreadRNFeedStyle.codeFont)
            .lineSpacing(ThreadRNFeedStyle.codeLineSpacing)
            .foregroundStyle(palette.foreground.color)
            .multilineTextAlignment(.leading)
            .textSelection(.enabled)
            .padding(12)
            .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func headerButton(symbol: String, label: String, active: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Image(systemName: symbol)
                .font(.system(size: 13, weight: .regular))
                .foregroundStyle(active ? palette.foreground.color : ThreadRNFeedStyle.footerSecondaryInk(for: palette).color)
                .frame(width: 22, height: 32)
                .contentShape(Rectangle().inset(by: -10))
        }
        .buttonStyle(.plain)
        .accessibilityLabel(label)
    }

    private func copy(_ value: String) {
        #if canImport(UIKit)
        UIPasteboard.general.string = value
        #elseif canImport(AppKit)
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(value, forType: .string)
        #endif
        haptics?.selectionTick()
    }
}
