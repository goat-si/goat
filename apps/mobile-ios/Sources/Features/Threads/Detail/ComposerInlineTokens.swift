import Foundation
import SwiftUI
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// Inline composer & user-message token kind (`packages/shared/src/composerInlineTokens.ts`).
public enum ComposerInlineTokenKind: String, Sendable, Equatable, Hashable {
    case skill
    case mention
    case command
}

/// One non-overlapping inline token (`$skill`, `@mention`, or leading `/command`) with UTF-16 offsets.
public struct ComposerInlineToken: Sendable, Equatable, Hashable {
    public let kind: ComposerInlineTokenKind
    public let value: String
    public let source: String
    public let start: Int
    public let end: Int

    public init(kind: ComposerInlineTokenKind, value: String, source: String, start: Int, end: Int) {
        self.kind = kind
        self.value = value
        self.source = source
        self.start = start
        self.end = end
    }

    public var nsRange: NSRange {
        NSRange(location: start, length: max(0, end - start))
    }
}

/// WCAG 2.2 AA (>= 4.5:1) Light & Dark inline token highlight palette matching RN `composerChipPresentation.ts`.
public struct ComposerInlineTokenStyle: Sendable, Equatable {
    public let foreground: GoatHexColor
    public let background: GoatHexColor
    public let backgroundAlpha: Double

    public static func resolve(for kind: ComposerInlineTokenKind, isDark: Bool) -> Self {
        switch kind {
        case .skill:
            return isDark
                ? Self(foreground: GoatHexColor(hex: 0xE4A8EE), background: GoatHexColor(hex: 0xDC9AE6), backgroundAlpha: 0.18)
                : Self(foreground: GoatHexColor(hex: 0x7E328C), background: GoatHexColor(hex: 0xB261BE), backgroundAlpha: 0.13)
        case .mention:
            return isDark
                ? Self(foreground: GoatHexColor(hex: 0x6AD3E6), background: GoatHexColor(hex: 0x56CBE0), backgroundAlpha: 0.17)
                : Self(foreground: GoatHexColor(hex: 0x00667A), background: GoatHexColor(hex: 0x0096AF), backgroundAlpha: 0.12)
        case .command:
            return isDark
                ? Self(foreground: GoatHexColor(hex: 0x9AB9FF), background: GoatHexColor(hex: 0x8EB0FF), backgroundAlpha: 0.17)
                : Self(foreground: GoatHexColor(hex: 0x2D4DA8), background: GoatHexColor(hex: 0x3B62D6), backgroundAlpha: 0.11)
        }
    }
}

/// Swift port of `packages/shared/src/composerInlineTokens.ts` (`collectComposerInlineTokens`,
/// `SKILL_MENTION_PATTERN`, `MENTION_TOKEN_REGEX`, `FILE_LINK_TOKEN_REGEX`) plus leading `/command`
/// recognition and Korean/CJK IME-safe highlighting helpers.
public enum ComposerInlineTokens {
    private static let leadingCommandRegex = try! NSRegularExpression(
        pattern: #"^([ \t]*)/([A-Za-z][A-Za-z0-9:_-]*)(?=\s|$)"#
    )
    private static let skillRegex = try! NSRegularExpression(
        pattern: #"(^|\s)\p{Sc}(?![0-9][0-9_]*(?:[kKmMbBtT]|[eE][0-9]+)?(?:\s|$))(?=[a-zA-Z0-9:_-]*[a-zA-Z])([a-zA-Z0-9][a-zA-Z0-9:_-]*)(?=\s|$)"#
    )
    private static let mentionRegex = try! NSRegularExpression(
        pattern: #"(^|\s)@(?:"((?:\\.|[^"\\])*)"|([^\s@"]+))(?=\s|$)"#
    )
    private static let fileLinkRegex = try! NSRegularExpression(
        pattern: #"(^|\s)\[((?:\\.|&#9[13];|&(?!#9[13];)|[^\[\]\\&]){0,512})\]\(([^)\s]+)\)(?=\s|$)"#
    )
    private static let uriSchemeRegex = try! NSRegularExpression(pattern: #"^[A-Za-z][A-Za-z0-9+.-]*:"#)
    private static let windowsDriveRegex = try! NSRegularExpression(pattern: #"^[A-Za-z]:[\\/]"#)
    private static let scopedPackageRegex = try! NSRegularExpression(
        pattern: #"^[a-z0-9][a-z0-9._-]*/[a-z0-9][a-z0-9._-]*(?:/[^\s@"]+)*$"#
    )
    private static let decoratorCallRegex = try! NSRegularExpression(
        pattern: #"^[\p{ID_Start}_$][\p{ID_Continue}.$\u200c\u200d]*\("#
    )

    public static func collect(in text: String) -> [ComposerInlineToken] {
        guard !text.isEmpty else { return [] }
        let nsText = text as NSString
        let fullRange = NSRange(location: 0, length: nsText.length)
        var matches: [ComposerInlineToken] = []

        if let cmdMatch = leadingCommandRegex.firstMatch(in: text, range: fullRange) {
            let prefixRange = cmdMatch.range(at: 1)
            let nameRange = cmdMatch.range(at: 2)
            let start = prefixRange.location + prefixRange.length
            let end = cmdMatch.range.location + cmdMatch.range.length
            let value = nsText.substring(with: nameRange)
            let source = nsText.substring(with: NSRange(location: start, length: end - start))
            matches.append(ComposerInlineToken(kind: .command, value: value, source: source, start: start, end: end))
        }

        let fileLinkMatches = collectFileLinkMentions(in: text, nsText: nsText, fullRange: fullRange)
        matches.append(contentsOf: fileLinkMatches)

        for match in mentionRegex.matches(in: text, range: fullRange) {
            let prefixRange = match.range(at: 1)
            let quotedRange = match.range(at: 2)
            let bareRange = match.range(at: 3)
            let isQuoted = quotedRange.location != NSNotFound
            let rawValue: String
            if isQuoted {
                rawValue = unescapeQuotedMention(nsText.substring(with: quotedRange))
            } else if bareRange.location != NSNotFound {
                rawValue = nsText.substring(with: bareRange)
            } else {
                continue
            }
            guard !rawValue.isEmpty else { continue }
            if !isQuoted {
                let valueNS = rawValue as NSString
                let valueRange = NSRange(location: 0, length: valueNS.length)
                if scopedPackageRegex.firstMatch(in: rawValue, range: valueRange) != nil
                    || decoratorCallRegex.firstMatch(in: rawValue, range: valueRange) != nil
                {
                    continue
                }
            }
            let start = match.range.location + prefixRange.length
            let end = match.range.location + match.range.length
            let source = nsText.substring(with: NSRange(location: start, length: end - start))
            matches.append(ComposerInlineToken(kind: .mention, value: rawValue, source: source, start: start, end: end))
        }

        for match in skillRegex.matches(in: text, range: fullRange) {
            let prefixRange = match.range(at: 1)
            let valueRange = match.range(at: 2)
            guard valueRange.location != NSNotFound else { continue }
            let value = nsText.substring(with: valueRange)
            guard !value.isEmpty else { continue }
            let start = match.range.location + prefixRange.length
            let end = match.range.location + match.range.length
            let source = nsText.substring(with: NSRange(location: start, length: end - start))
            matches.append(ComposerInlineToken(kind: .skill, value: value, source: source, start: start, end: end))
        }

        guard !matches.isEmpty else { return [] }
        let excludedMath = mathRanges(in: text, maskingFileLinks: fileLinkMatches)
        let filtered = matches
            .filter { token in
                !excludedMath.contains { range in
                    token.start < range.location + range.length && token.end > range.location
                }
            }
            .sorted { lhs, rhs in
                lhs.start != rhs.start ? lhs.start < rhs.start : lhs.end > rhs.end
            }

        var resolved: [ComposerInlineToken] = []
        resolved.reserveCapacity(filtered.count)
        var cursor = 0
        for token in filtered {
            guard token.start >= cursor else { continue }
            resolved.append(token)
            cursor = token.end
        }
        return resolved
    }

    /// Pure IME + diff guard deciding whether `ComposerTextEditor` may safely update `textStorage` attributes.
    public static func shouldApplyLiveHighlight(
        hasMarkedText: Bool,
        currentText: String,
        lastHighlightedText: String?,
        currentIsDark: Bool,
        lastHighlightedIsDark: Bool?
    ) -> Bool {
        guard !hasMarkedText else { return false }
        return currentText != lastHighlightedText || currentIsDark != lastHighlightedIsDark
    }

    private static func collectFileLinkMentions(
        in text: String,
        nsText: NSString,
        fullRange: NSRange
    ) -> [ComposerInlineToken] {
        var results: [ComposerInlineToken] = []
        for match in fileLinkRegex.matches(in: text, range: fullRange) {
            let prefixRange = match.range(at: 1)
            let rawLabel = nsText.substring(with: match.range(at: 2))
            let encodedPath = nsText.substring(with: match.range(at: 3))
            guard !encodedPath.hasPrefix("//") else { continue }
            let label = unescapeFileLinkLabel(rawLabel)
            let decoded = encodedPath.removingPercentEncoding ?? encodedPath
            let decodedRange = NSRange(location: 0, length: (decoded as NSString).length)
            let hasExternalScheme = uriSchemeRegex.firstMatch(in: decoded, range: decodedRange) != nil
                && windowsDriveRegex.firstMatch(in: decoded, range: decodedRange) == nil
            guard !decoded.isEmpty, !hasExternalScheme else { continue }
            let basename = fileBasename(decoded)
            guard label == basename else { continue }
            let start = match.range.location + prefixRange.length
            let end = match.range.location + match.range.length
            let source = nsText.substring(with: NSRange(location: start, length: end - start))
            results.append(ComposerInlineToken(kind: .mention, value: decoded, source: source, start: start, end: end))
        }
        return results
    }

    /// Single-pass unescape matching JS `.replace(/\\(["\\])/g, "$1")` so `\\\"` resolves to `\"`, not `"`.
    private static func unescapeQuotedMention(_ raw: String) -> String {
        var out = ""
        out.reserveCapacity(raw.count)
        var idx = raw.startIndex
        while idx < raw.endIndex {
            if raw[idx] == "\\" {
                let next = raw.index(after: idx)
                if next < raw.endIndex && (raw[next] == "\"" || raw[next] == "\\") {
                    out.append(raw[next])
                    idx = raw.index(after: next)
                    continue
                }
            }
            out.append(raw[idx])
            idx = raw.index(after: idx)
        }
        return out
    }

    /// True when static/headless user prose contains inline tokens and no markdown formatting syntax
    /// (allowing `[file](path)` file-link mention tokens while falling back to `ThreadInlineProseView` for links/code/emphasis).
    public static func canUsePlainStaticHighlight(for text: String) -> Bool {
        guard !text.contains("`"),
              !text.contains("*"),
              !text.contains("_"),
              !text.contains("~"),
              !text.contains("://")
        else {
            return false
        }
        let tokens = collect(in: text)
        guard !tokens.isEmpty else { return false }
        if text.contains("[") {
            let fileLinkCount = tokens.filter { $0.kind == .mention && $0.source.hasPrefix("[") }.count
            let bracketCount = text.filter { $0 == "[" }.count
            if fileLinkCount != bracketCount { return false }
        }
        return true
    }

    private static func unescapeFileLinkLabel(_ raw: String) -> String {
        var out = ""
        out.reserveCapacity(raw.count)
        var idx = raw.startIndex
        while idx < raw.endIndex {
            if raw[idx] == "\\" {
                let next = raw.index(after: idx)
                if next < raw.endIndex {
                    out.append(raw[next])
                    idx = raw.index(after: next)
                    continue
                }
            } else if raw[idx...].hasPrefix("&#91;") {
                out.append("[")
                idx = raw.index(idx, offsetBy: 5)
                continue
            } else if raw[idx...].hasPrefix("&#93;") {
                out.append("]")
                idx = raw.index(idx, offsetBy: 5)
                continue
            }
            out.append(raw[idx])
            idx = raw.index(after: idx)
        }
        return out
    }

    private static func fileBasename(_ path: String) -> String {
        if let slash = path.lastIndex(where: { $0 == "/" || $0 == "\\" }) {
            return String(path[path.index(after: slash)...])
        }
        return path
    }

    /// Detects closed TeX math ranges (`$$...$$`, `$...$`, `\[...\]`, `\(...\)`) while respecting
    /// `markdownMath.ts` rules so two `$skill` tokens on the same line (e.g. `$cxc-loop and $dev-design`)
    /// are NEVER mistaken for inline math.
    private static func mathRanges(
        in text: String,
        maskingFileLinks fileLinks: [ComposerInlineToken]
    ) -> [NSRange] {
        var units = Array(text.utf16)
        for link in fileLinks {
            let low = max(0, min(link.start, units.count))
            let high = max(low, min(link.end, units.count))
            for idx in low..<high { units[idx] = 0x78 } // 'x'
        }
        let n = units.count
        var ranges: [NSRange] = []
        var i = 0
        while i < n {
            if units[i] == 0x5C { // '\'
                if i + 1 < n && (units[i + 1] == 0x5B || units[i + 1] == 0x28) { // \[ or \(
                    let closeChar: UInt16 = units[i + 1] == 0x5B ? 0x5D : 0x29
                    var j = i + 2
                    while j + 1 < n {
                        if units[j] == 0x5C && units[j + 1] == closeChar {
                            ranges.append(NSRange(location: i, length: j + 2 - i))
                            i = j + 2
                            break
                        }
                        j += 1
                    }
                    if j + 1 >= n { i += 2 }
                    continue
                }
                i += 2
                continue
            }
            if units[i] == 0x24 { // '$'
                if i + 1 < n && units[i + 1] == 0x24 { // '$$'
                    var j = i + 2
                    var closed = false
                    while j + 1 < n {
                        if units[j] == 0x5C { j += 2; continue }
                        if units[j] == 0x24 && units[j + 1] == 0x24 {
                            if j > i + 2 {
                                ranges.append(NSRange(location: i, length: j + 2 - i))
                            }
                            i = j + 2
                            closed = true
                            break
                        }
                        j += 1
                    }
                    if !closed { i += 2 }
                    continue
                }
                // Single '$' inline math: opening '$' must not be followed by space/newline,
                // closing '$' on the same line must not be preceded by space and not followed by ASCII letter/digit.
                if i + 1 < n && !isSpaceOrNewline(units[i + 1]) {
                    var j = i + 1
                    var closed = false
                    while j < n && units[j] != 0x0A && units[j] != 0x0D {
                        if units[j] == 0x5C { j += 2; continue }
                        if units[j] == 0x24 {
                            let precededBySpace = units[j - 1] == 0x20 || units[j - 1] == 0x09
                            let followedByAlphaNum = (j + 1 < n) && isASCIIAlphaNum(units[j + 1])
                            if !precededBySpace && !followedByAlphaNum && j > i + 1 {
                                ranges.append(NSRange(location: i, length: j + 1 - i))
                                i = j + 1
                                closed = true
                                break
                            }
                        }
                        j += 1
                    }
                    if !closed { i += 1 }
                    continue
                }
            }
            i += 1
        }
        return ranges
    }

    private static func isSpaceOrNewline(_ u: UInt16) -> Bool {
        u == 0x20 || u == 0x09 || u == 0x0A || u == 0x0D
    }

    private static func isASCIIAlphaNum(_ u: UInt16) -> Bool {
        (u >= 0x30 && u <= 0x39) || (u >= 0x41 && u <= 0x5A) || (u >= 0x61 && u <= 0x7A)
    }

    // MARK: - Attributed String & Platform Highlighting

    private struct HighlightedProseCacheKey: Hashable {
        let proseCacheKey: ThreadMarkdownProseCacheKey
        let isDark: Bool
    }

    @MainActor
    private final class HighlightedProseCache {
        static let shared = HighlightedProseCache(capacity: 256)
        private let capacity: Int
        private var entries: [HighlightedProseCacheKey: NSAttributedString] = [:]
        private var order: [HighlightedProseCacheKey] = []
        private var observerTokens: [CacheNotificationToken] = []

        init(capacity: Int) {
            self.capacity = max(1, capacity)
            #if canImport(UIKit)
            let memToken = NotificationCenter.default.addObserver(
                forName: UIApplication.didReceiveMemoryWarningNotification,
                object: nil,
                queue: .main
            ) { [weak self] _ in
                MainActor.assumeIsolated { self?.clear() }
            }
            observerTokens.append(CacheNotificationToken(memToken))
            #endif
            let trimToken = NotificationCenter.default.addObserver(
                forName: .goatVolatileCachesShouldTrim,
                object: nil,
                queue: .main
            ) { [weak self] _ in
                MainActor.assumeIsolated { self?.clear() }
            }
            observerTokens.append(CacheNotificationToken(trimToken))
        }

        func get(_ key: HighlightedProseCacheKey) -> NSAttributedString? {
            guard let hit = entries[key] else { return nil }
            if let idx = order.firstIndex(of: key), idx != order.count - 1 {
                order.remove(at: idx)
                order.append(key)
            }
            return hit
        }

        func set(_ key: HighlightedProseCacheKey, value: NSAttributedString) {
            if entries[key] != nil {
                entries[key] = value
                if let idx = order.firstIndex(of: key), idx != order.count - 1 {
                    order.remove(at: idx)
                    order.append(key)
                }
                return
            }
            if order.count >= capacity, let evicted = order.first {
                order.removeFirst()
                entries.removeValue(forKey: evicted)
            }
            entries[key] = value
            order.append(key)
        }

        func clear() {
            entries.removeAll()
            order.removeAll()
        }
    }

    /// Bounded `@MainActor` LRU-cached variant of `applyingHighlights(to:isDark:)` for SwiftUI prose rendering.
    @MainActor
    static func applyingHighlightsCached(
        to source: NSAttributedString,
        cacheKey: ThreadMarkdownProseCacheKey,
        isDark: Bool
    ) -> NSAttributedString {
        guard source.length > 0 else { return source }
        let key = HighlightedProseCacheKey(proseCacheKey: cacheKey, isDark: isDark)
        if let cached = HighlightedProseCache.shared.get(key) {
            return cached
        }
        let built = applyingHighlights(to: source, isDark: isDark)
        HighlightedProseCache.shared.set(key, value: built)
        return built
    }

    @MainActor
    static func clearHighlightedProseCacheForTesting() {
        HighlightedProseCache.shared.clear()
    }

    /// Applies inline `$skill` / `@mention` / `/command` styling onto an existing prose `NSAttributedString`
    /// (sent user message bubbles), skipping ranges that already carry `.link` or `.backgroundColor` (inline code).
    public static func applyingHighlights(to source: NSAttributedString, isDark: Bool) -> NSAttributedString {
        guard source.length > 0 else { return source }
        let tokens = collect(in: source.string)
        guard !tokens.isEmpty else { return source }
        let mutable = NSMutableAttributedString(attributedString: source)
        for token in tokens {
            let range = token.nsRange
            guard range.location >= 0, range.location + range.length <= mutable.length else { continue }
            var skip = false
            mutable.enumerateAttributes(in: range, options: []) { attrs, _, stop in
                if attrs[.link] != nil || attrs[.backgroundColor] != nil || attrs[.attachment] != nil {
                    skip = true
                    stop.pointee = true
                }
            }
            if skip { continue }
            let style = ComposerInlineTokenStyle.resolve(for: token.kind, isDark: isDark)
            let existingFont = mutable.attribute(.font, at: range.location, effectiveRange: nil) as? ThreadMarkdownPlatformFont
            let fontSize = existingFont?.pointSize ?? ThreadRNFeedStyle.bodyFontSize
            let tokenFont = ThreadMarkdownPlatformFont.systemFont(ofSize: fontSize, weight: .medium)
            #if canImport(UIKit)
            let fgColor = UIColor(style.foreground.color)
            let bgColor = UIColor(style.background.color).withAlphaComponent(style.backgroundAlpha)
            #elseif canImport(AppKit)
            let fgColor = NSColor(style.foreground.color)
            let bgColor = NSColor(style.background.color).withAlphaComponent(style.backgroundAlpha)
            #endif
            mutable.addAttributes(
                [
                    .font: tokenFont,
                    .foregroundColor: fgColor,
                    .backgroundColor: bgColor,
                ],
                range: range
            )
        }
        return NSAttributedString(attributedString: mutable)
    }

    /// SwiftUI `AttributedString` highlight helper used by static/headless user message rendering.
    public static func highlightedSwiftUIString(
        _ text: String,
        baseFont: Font,
        baseColor: Color,
        isDark: Bool
    ) -> AttributedString {
        var attributed = AttributedString(text)
        attributed.font = baseFont
        attributed.foregroundColor = baseColor
        let tokens = collect(in: text)
        guard !tokens.isEmpty else { return attributed }
        let utf16 = text.utf16
        for token in tokens {
            guard token.start >= 0, token.end <= utf16.count else { continue }
            let startUTF16 = utf16.index(utf16.startIndex, offsetBy: token.start)
            let endUTF16 = utf16.index(utf16.startIndex, offsetBy: token.end)
            guard let startStr = String.Index(startUTF16, within: text),
                  let endStr = String.Index(endUTF16, within: text),
                  let attrStart = AttributedString.Index(startStr, within: attributed),
                  let attrEnd = AttributedString.Index(endStr, within: attributed)
            else {
                continue
            }
            let style = ComposerInlineTokenStyle.resolve(for: token.kind, isDark: isDark)
            attributed[attrStart..<attrEnd].foregroundColor = style.foreground.color
            attributed[attrStart..<attrEnd].backgroundColor = style.background.color.opacity(style.backgroundAlpha)
            attributed[attrStart..<attrEnd].font = baseFont.weight(.medium)
        }
        return attributed
    }

    /// A picked reference is one token from `@` to its last word. Without this only its first word is tinted.
    static func withMentions(_ mentions: [NSRange], in tokens: [ComposerInlineToken], of text: String) -> [ComposerInlineToken] {
        guard !mentions.isEmpty else { return tokens }
        let source = text as NSString
        let picked = mentions.filter { $0.location >= 0 && NSMaxRange($0) <= source.length }.map { range in
            let written = source.substring(with: range)
            return ComposerInlineToken(
                kind: .mention, value: String(written.dropFirst()), source: written, start: range.location, end: NSMaxRange(range)
            )
        }
        let others = tokens.filter { token in !picked.contains { token.start < $0.end && $0.start < token.end } }
        return (others + picked).sorted { $0.start < $1.start }
    }

    #if os(iOS)
    /// Derives Dark vs Light mode from the composer's resolved ink color so Light/Dark palettes stay exact
    /// across all `ComposerTextEditor` call sites without changing external signatures.
    static func isDarkInterface(for textColor: UIColor, traitCollection: UITraitCollection) -> Bool {
        let resolved = textColor.resolvedColor(with: traitCollection)
        var r: CGFloat = 0, g: CGFloat = 0, b: CGFloat = 0, a: CGFloat = 0
        if resolved.getRed(&r, green: &g, blue: &b, alpha: &a) {
            let luminance = 0.2126 * r + 0.7152 * g + 0.0722 * b
            return luminance > 0.5
        }
        return traitCollection.userInterfaceStyle == .dark
    }

    /// In-place `NSTextStorage` attribute highlight pass for `ComposerKeyTextView`.
    /// Strictly no-ops while `markedTextRange != nil` so Korean Hangul IME composition is never interrupted.
    @MainActor
    @discardableResult
    static func applyLiveComposerHighlights(
        to textView: UITextView,
        baseFont: UIFont,
        baseTextColor: UIColor,
        isDark: Bool,
        mentions: [NSRange] = []
    ) -> Bool {
        guard textView.markedTextRange == nil else { return false }
        let currentText = textView.text ?? ""
        let storage = textView.textStorage
        let length = storage.length
        let savedSelection = textView.selectedRange
        let baseAttributes: [NSAttributedString.Key: Any] = [
            .font: baseFont,
            .foregroundColor: baseTextColor,
        ]
        let fullRange = NSRange(location: 0, length: length)
        let tokens = length > 0 ? withMentions(mentions, in: collect(in: currentText), of: currentText) : []
        // Writing attributes draws the whole draft again, so plain text is left alone. Only tokens have a background.
        var hasColoredText = false
        storage.enumerateAttribute(.backgroundColor, in: fullRange) { color, _, stop in
            guard color != nil else { return }
            hasColoredText = true
            stop.pointee = true
        }
        guard !tokens.isEmpty || hasColoredText else {
            if textView.typingAttributes[.backgroundColor] != nil { textView.typingAttributes = baseAttributes }
            return true
        }
        if length > 0 {
            let tokenFont = UIFont.systemFont(ofSize: baseFont.pointSize, weight: .medium)
            storage.beginEditing()
            storage.addAttributes(baseAttributes, range: fullRange)
            storage.removeAttribute(.backgroundColor, range: fullRange)
            for token in tokens {
                let range = token.nsRange
                guard range.location >= 0, range.location + range.length <= length else { continue }
                let style = ComposerInlineTokenStyle.resolve(for: token.kind, isDark: isDark)
                storage.addAttributes(
                    [
                        .font: tokenFont,
                        .foregroundColor: UIColor(style.foreground.color),
                        .backgroundColor: UIColor(style.background.color).withAlphaComponent(style.backgroundAlpha),
                    ],
                    range: range
                )
            }
            storage.endEditing()
        }
        let clampedLoc = min(max(savedSelection.location, 0), length)
        let clampedLen = min(max(savedSelection.length, 0), max(0, length - clampedLoc))
        let restoredSelection = NSRange(location: clampedLoc, length: clampedLen)
        if textView.selectedRange != restoredSelection {
            textView.selectedRange = restoredSelection
        }
        textView.typingAttributes = baseAttributes
        return true
    }
    #endif
}

private struct ThreadFeedHighlightInlineTokensKey: EnvironmentKey {
    static let defaultValue: Bool = false
}

extension EnvironmentValues {
    /// True inside sent user message bubbles so `$skill` / `@mention` / `/command` tokens render highlighted.
    var threadFeedHighlightInlineTokens: Bool {
        get { self[ThreadFeedHighlightInlineTokensKey.self] }
        set { self[ThreadFeedHighlightInlineTokensKey.self] = newValue }
    }
}
