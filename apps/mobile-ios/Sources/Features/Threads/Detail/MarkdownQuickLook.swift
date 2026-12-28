import Foundation

/// Cheap looks at a paragraph before the slow ones. A reply that streams is looked through again with every piece, and nearly
/// all of its paragraphs are plain words. False is certain. True only means that the real check has to decide.
enum MarkdownQuickLook {
    /// `pair` is two ASCII characters.
    static func mayContain(_ pair: StaticString, in text: String) -> Bool {
        let first = pair.utf8Start[0], second = pair.utf8Start[1]
        var previous: UInt8 = 0
        for byte in text.utf8 {
            if previous == first, byte == second { return true }
            previous = byte
        }
        return false
    }

    /// A paragraph that is one link starts with `[` or `<`, or with the h of http.
    static func mayBeLoneLink(_ text: String) -> Bool {
        guard let first = text.unicodeScalars.first(where: { !CharacterSet.whitespacesAndNewlines.contains($0) }) else { return false }
        return first == "[" || first == "<" || first == "h" || first == "H"
    }
}
