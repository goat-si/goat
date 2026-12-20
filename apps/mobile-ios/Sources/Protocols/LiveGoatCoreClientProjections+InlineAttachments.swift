import Foundation

extension LiveGoatCoreClientProjections {
    // RN collects context references in message text and intersects them with this message's records.
    static func inlineAttachmentIDs(text: String, context: Any?) -> Set<String> {
        guard let context = context as? [String: Any], let records = context["records"] as? [[String: Any]] else { return [] }
        let pattern = #"!?\[[^\[\]\n]{0,512}\]\((?:goat-context|t3-context)://v1/[a-z][a-z0-9-]{0,39}/([a-zA-Z0-9_-]{1,128})\)"#
        guard let regex = try? NSRegularExpression(pattern: pattern) else { return [] }
        let source = text as NSString
        var fences: [NSRange] = []
        var opening: (Character, Int, Int)?
        var offset = 0
        for line in text.split(separator: "\n", omittingEmptySubsequences: false) {
            let trimmed = line.drop { $0 == " " || $0 == "\t" || $0 == ">" }
            if let first = trimmed.first, first == "`" || first == "~" {
                let count = trimmed.prefix { $0 == first }.count
                if let start = opening {
                    if first == start.0, count >= start.1, trimmed.dropFirst(count).allSatisfy({ $0 == " " || $0 == "\t" }) {
                        fences.append(NSRange(location: start.2, length: offset + line.utf16.count - start.2))
                        opening = nil
                    }
                } else if count >= 3 { opening = (first, count, offset) }
            }
            offset += line.utf16.count + 1
        }
        let references = Set(regex.matches(in: text, range: NSRange(location: 0, length: source.length)).compactMap { match -> String? in
            guard !fences.contains(where: { NSIntersectionRange($0, match.range).length > 0 }) else { return nil }
            return source.substring(with: match.range(at: 1))
        })
        return Set(records.compactMap { record -> String? in
            guard let id = record["contextId"] as? String, references.contains(id) else { return nil }
            return record["attachmentId"] as? String
        })
    }
}
