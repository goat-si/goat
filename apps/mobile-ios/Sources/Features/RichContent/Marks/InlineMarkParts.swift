import Foundation

extension InlineMarkScanner {
    private static let maximumDepth = 8

    /// The texts between the images of one paragraph, which are drawn one by one (Android InlineMarkParts.kt). A mark that goes on
    /// behind an image is closed before it and opened again after it, so every text has whole marks.
    static func balancing(_ parts: [String]) -> [String] {
        guard parts.count > 1, parts.contains(where: mayContain) else { return parts }
        let bytes = Array(parts.joined(separator: "\0").utf8)
        var scan = InlineMarkScanner(bytes, isSource: true)
        scan.readBlock(0..<bytes.count)
        var end = -1
        let open = scan.openMarks(at: parts.map { part in
            end += part.utf8.count + 1
            return end
        })
        // Every image would repeat every open mark.
        guard open.allSatisfy({ $0.count <= maximumDepth }) else { return parts.map { strip($0, isExcerpt: true) } }
        return parts.indices.map { index in
            let openers = String(repeating: ":mark[", count: index > 0 ? open[index - 1].count : 0)
            return openers + parts[index] + open[index].reversed().map { "]{rank=\($0.rank) tone=\($0.tone.name)}" }.joined()
        }
    }
}
