import Foundation

public enum ThreadDetailLoadState: Sendable, Equatable {
    case idle
    case loading
    case loaded(ThreadDetailSnapshot)
    case failed(String)
}

public struct ThreadScrollAnchorState: Sendable, Equatable {
    public var isPinnedToBottom: Bool
    public var unreadWhileDetachedCount: Int
    public var isUserDragging: Bool

    public init(
        isPinnedToBottom: Bool = true,
        unreadWhileDetachedCount: Int = 0,
        isUserDragging: Bool = false
    ) {
        self.isPinnedToBottom = isPinnedToBottom
        self.unreadWhileDetachedCount = unreadWhileDetachedCount
        self.isUserDragging = isUserDragging
    }
}

public enum MarkdownBlock: Identifiable, Sendable, Equatable {
    case heading(id: Int, level: Int, text: String)
    case paragraph(id: Int, text: String)
    case codeBlock(id: Int, language: String?, code: String)
    case bulletList(id: Int, items: [String])
    case blockquote(id: Int, text: String)

    public var id: Int {
        switch self {
        case .heading(let id, _, _),
             .paragraph(let id, _),
             .codeBlock(let id, _, _),
             .bulletList(let id, _),
             .blockquote(let id, _):
            return id
        }
    }
}

/// Deterministic O(N) block markdown parser supporting headings, fenced code blocks,
/// bullet lists, blockquotes, and paragraphs without catastrophic backtracking.
public enum MarkdownBlockParser {
    public static func parse(_ source: String) -> [MarkdownBlock] {
        let lines = source.components(separatedBy: .newlines)
        var blocks: [MarkdownBlock] = []
        var nextID = 0
        var index = 0

        func makeID() -> Int {
            defer { nextID += 1 }
            return nextID
        }

        while index < lines.count {
            let rawLine = lines[index]
            let trimmed = rawLine.trimmingCharacters(in: .whitespaces)

            if trimmed.isEmpty {
                index += 1
                continue
            }

            // Fenced code block
            if trimmed.hasPrefix("```") {
                let lang = String(trimmed.dropFirst(3)).trimmingCharacters(in: .whitespaces)
                var codeLines: [String] = []
                index += 1
                while index < lines.count {
                    let candidate = lines[index]
                    if candidate.trimmingCharacters(in: .whitespaces).hasPrefix("```") {
                        index += 1
                        break
                    }
                    codeLines.append(candidate)
                    index += 1
                }
                blocks.append(
                    .codeBlock(
                        id: makeID(),
                        language: lang.isEmpty ? nil : lang,
                        code: codeLines.joined(separator: "\n")
                    )
                )
                continue
            }

            // ATX Heading (# .. ###)
            if trimmed.hasPrefix("#") {
                let hashes = trimmed.prefix { $0 == "#" }
                if hashes.count <= 3, trimmed.dropFirst(hashes.count).hasPrefix(" ") {
                    let text = String(trimmed.dropFirst(hashes.count + 1)).trimmingCharacters(in: .whitespaces)
                    blocks.append(.heading(id: makeID(), level: hashes.count, text: text))
                    index += 1
                    continue
                }
            }

            // Blockquote
            if trimmed.hasPrefix(">") {
                var quoteLines: [String] = []
                while index < lines.count {
                    let t = lines[index].trimmingCharacters(in: .whitespaces)
                    guard t.hasPrefix(">") else { break }
                    let stripped = String(t.dropFirst()).trimmingCharacters(in: .whitespaces)
                    quoteLines.append(stripped)
                    index += 1
                }
                blocks.append(.blockquote(id: makeID(), text: quoteLines.joined(separator: "\n")))
                continue
            }

            // Bullet list
            if trimmed.hasPrefix("- ") || trimmed.hasPrefix("* ") {
                var items: [String] = []
                while index < lines.count {
                    let t = lines[index].trimmingCharacters(in: .whitespaces)
                    if t.hasPrefix("- ") || t.hasPrefix("* ") {
                        items.append(String(t.dropFirst(2)).trimmingCharacters(in: .whitespaces))
                        index += 1
                    } else {
                        break
                    }
                }
                blocks.append(.bulletList(id: makeID(), items: items))
                continue
            }

            // Paragraph
            var paragraphLines: [String] = []
            while index < lines.count {
                let candidate = lines[index]
                let t = candidate.trimmingCharacters(in: .whitespaces)
                if t.isEmpty || t.hasPrefix("```") || t.hasPrefix(">") || t.hasPrefix("- ") || t.hasPrefix("* ") {
                    break
                }
                if t.hasPrefix("#") {
                    let hashes = t.prefix { $0 == "#" }
                    if hashes.count <= 3, t.dropFirst(hashes.count).hasPrefix(" ") {
                        break
                    }
                }
                paragraphLines.append(candidate)
                index += 1
            }
            blocks.append(.paragraph(id: makeID(), text: paragraphLines.joined(separator: "\n")))
        }

        return blocks
    }
}
