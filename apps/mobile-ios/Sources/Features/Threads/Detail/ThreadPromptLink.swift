import Foundation

/// RN's prompt link for a user message (`UserMessageCopyButton.tsx:30-45`, `packages/shared/src/promptLinks.ts:5, :169-186, :213-216`):
/// context references read as their labels, the text must stay within 8,000 UTF-16 units, and the link opens a new thread
/// with that prompt (`goat2://new?prompt=…`).
enum ThreadPromptLink {
    static let maxPromptLength = 8_000
    static let scheme = "goat2"

    /// The link to copy, or nil when the prompt is too long (RN then offers no menu).
    static func link(forMessage text: String) -> String? {
        let prompt = promptText(text)
        guard prompt.utf16.count <= maxPromptLength else { return nil }
        return "\(scheme)://new?prompt=\(formEncoded(prompt))"
    }

    /// RN `replaceComposerContextReferences(text, reference => reference.label)`
    /// (`packages/shared/src/composerContextReferences.ts:163-245`): every `[label](goat-context://v1/<kind>/<id>)` or
    /// `t3-context` reference outside a closed code fence becomes its cleaned label.
    static func promptText(_ text: String) -> String {
        guard text.contains("](goat-context://v1/") || text.contains("](t3-context://v1/") else { return text }
        let pattern = #"(!?)\[([^\[\]\n]{0,512})\]\(((?:t3-context|goat-context)://v1/[^\s)]{1,200})\)"#
        guard let regex = try? NSRegularExpression(pattern: pattern) else { return text }
        let source = text as NSString
        let fences = closedFenceRanges(text)
        var fenceIndex = 0
        var result = ""
        var cursor = 0
        for match in regex.matches(in: text, range: NSRange(location: 0, length: source.length)) {
            let range = match.range
            // Both lists are ordered. Advance past each closed fence only once.
            while fenceIndex < fences.count, NSMaxRange(fences[fenceIndex]) <= range.location { fenceIndex += 1 }
            if fenceIndex < fences.count, NSMaxRange(range) > fences[fenceIndex].location { continue }
            let href = source.substring(with: match.range(at: 3))
            guard let kind = contextKind(href) else { continue }
            result += source.substring(with: NSRange(location: cursor, length: range.location - cursor))
            result += cleanLabel(source.substring(with: match.range(at: 2)), kind: kind)
            cursor = range.location + range.length
        }
        result += source.substring(from: cursor)
        return result
    }

    /// RN `parseComposerContextHref` (:81-92): `<prefix><kind>/<id>` with a valid kind and id.
    private static func contextKind(_ href: String) -> String? {
        guard let prefix = ["t3-context://v1/", "goat-context://v1/"].first(where: href.hasPrefix) else { return nil }
        let parts = href.dropFirst(prefix.count).split(separator: "/", omittingEmptySubsequences: false)
        guard parts.count == 2,
              parts[0].range(of: #"^[a-z][a-z0-9-]{0,39}$"#, options: .regularExpression) != nil,
              parts[1].range(of: #"^[a-zA-Z0-9_-]{1,128}$"#, options: .regularExpression) != nil else { return nil }
        return String(parts[0])
    }

    /// RN `sanitizeComposerContextLabel` (:94-105): brackets, backslashes and line breaks become spaces, runs of space
    /// collapse, at most 200 UTF-16 units without splitting a surrogate pair, and an empty label reads as the kind.
    private static func cleanLabel(_ label: String, kind: String) -> String {
        let spaced = label.replacingOccurrences(of: #"[\[\]\\\r\n]"#, with: " ", options: .regularExpression)
        let normalized = spaced.replacingOccurrences(of: #"\s+"#, with: " ", options: .regularExpression)
            .trimmingCharacters(in: .whitespaces)
        var units = Array(normalized.utf16.prefix(200))
        if units.count == 200, let last = units.last, UTF16.isLeadSurrogate(last) { units.removeLast() }
        let cleaned = String(decoding: units, as: UTF16.self)
        return cleaned.isEmpty ? kind : cleaned
    }

    /// Closed fenced code blocks, as UTF-16 ranges. RN parses markdown; this reads fence lines, which agrees for
    /// top-level and quoted fences. List nesting is not parsed here.
    private static func closedFenceRanges(_ text: String) -> [NSRange] {
        guard text.contains("```") || text.contains("~~~") else { return [] }
        var ranges: [NSRange] = []
        var offset = 0
        var open: (char: Character, length: Int, start: Int, depth: Int)?
        // Swift treats CRLF as one Character. Keep offsets in the original UTF-16 text.
        for raw in text.components(separatedBy: "\n") {
            let line = raw.hasSuffix("\r") ? String(raw.dropLast()) : raw
            let quoted = FenceOpenerScan.quotedLine(line)
            if let current = open, current.depth > quoted.depth { open = nil }
            if let fence = FenceOpenerScan.parse(quoted.content, indent: .threeSpaces) {
                if let current = open {
                    if current.depth == quoted.depth, fence.closes(marker: current.char, length: current.length) {
                        ranges.append(NSRange(location: current.start, length: offset + line.utf16.count - current.start))
                        open = nil
                    }
                } else if !fence.hasInvalidBacktickInfo {
                    open = (fence.marker, fence.length, offset, quoted.depth)
                }
            }
            offset += raw.utf16.count + 1
        }
        return ranges
    }

    /// `URLSearchParams` encoding (application/x-www-form-urlencoded): letters, digits and `*-._` stay, a space becomes
    /// `+`, every other UTF-8 byte is percent-encoded.
    static func formEncoded(_ value: String) -> String {
        var out = ""
        for byte in value.utf8 {
            switch byte {
            case UInt8(ascii: "a")...UInt8(ascii: "z"), UInt8(ascii: "A")...UInt8(ascii: "Z"), UInt8(ascii: "0")...UInt8(ascii: "9"),
                 UInt8(ascii: "*"), UInt8(ascii: "-"), UInt8(ascii: "."), UInt8(ascii: "_"):
                out.append(Character(UnicodeScalar(byte)))
            case UInt8(ascii: " "):
                out.append("+")
            default:
                out += String(format: "%%%02X", byte)
            }
        }
        return out
    }
}
