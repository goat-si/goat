import SwiftUI

/// The colored text of code blocks. Coloring is the slowest step of laying a reply out, and a block was colored again each time
/// its view was drawn. Any thread may read and fill this.
enum ThreadCodeHighlightCache {
    private struct Key: Hashable, Sendable {
        let code: String
        let language: SourceSyntaxLanguage
        /// The only color of the palette that code uses. The others depend on `isDark` alone.
        let foreground: GoatHexColor
        let isDark: Bool
    }

    /// A block has at most 16,000 bytes of text, see `ThreadCodeBlockView.maxHighlightUTF8Bytes`.
    private static let cache = ThreadMarkdownBoundedCache<Key, AttributedString>(capacity: 96)

    static func text(
        _ code: String, language: SourceSyntaxLanguage, palette: GoatColorPalette, isDark: Bool, color: () -> AttributedString
    ) -> AttributedString {
        let key = Key(code: code, language: language, foreground: palette.foreground, isDark: isDark)
        if let known = cache.get(key) { return known }
        let text = color()
        cache.set(key, value: text)
        return text
    }

    static func stats() -> (hits: Int, misses: Int, count: Int) { cache.stats() }
    static func trimMemory() { cache.trimMemory() }
    static func resetForTesting() { cache.reset() }
}
