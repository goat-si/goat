import Foundation

/// Inline run of a markdown block.
struct MarkdownRun: Equatable, Sendable {
  enum Kind: String, Sendable { case text, code, bold, italic, link, image }
  let kind: Kind
  let text: String
  var url: String? = nil
}

enum MarkdownBlock: Equatable, Sendable {
  case paragraph([MarkdownRun])
  case heading(level: Int, runs: [MarkdownRun])
  case code(lang: String, code: String, open: Bool)
  case quote([MarkdownRun])
  case list(ordered: Bool, start: Int, items: [[MarkdownRun]])
  case rule
}

/// The feed's markdown subset (paragraphs, headings, fenced code, quotes, lists, rules; code, bold,
/// italic, links and images inline). Same grammar as the Kotlin parser (`tests/fixtures/markdown.json`).
enum FeedMarkdown {
  static func parse(_ source: String) -> [MarkdownBlock] {
    let text = source.replacingOccurrences(of: "\r\n", with: "\n")
    var blocks: [MarkdownBlock] = []
    var paragraph: [Substring] = []
    var quote: [Substring] = []
    var list: (ordered: Bool, start: Int, items: [String])?
    var fence: (lang: String, lines: [Substring])?

    func flush() {
      if !paragraph.isEmpty { blocks.append(.paragraph(inline(paragraph.joined(separator: "\n")))); paragraph = [] }
      if !quote.isEmpty { blocks.append(.quote(inline(quote.joined(separator: "\n")))); quote = [] }
      if let current = list { blocks.append(.list(ordered: current.ordered, start: current.start, items: current.items.map(inline))); list = nil }
    }

    for line in text.split(separator: "\n", omittingEmptySubsequences: false) {
      if let open = fence {
        if line.hasPrefix("\u{60}\u{60}\u{60}") {
          blocks.append(.code(lang: open.lang, code: open.lines.joined(separator: "\n"), open: false))
          fence = nil
        } else {
          fence?.lines.append(line)
        }
        continue
      }
      if line.hasPrefix("\u{60}\u{60}\u{60}") {
        flush()
        fence = (String(line.dropFirst(3)).trimmingCharacters(in: .whitespaces), [])
        continue
      }
      if line.trimmingCharacters(in: .whitespaces).isEmpty { flush(); continue }
      if let heading = headingOf(line) { flush(); blocks.append(.heading(level: heading.0, runs: inline(heading.1))); continue }
      if isRule(line) { flush(); blocks.append(.rule); continue }
      if line.hasPrefix(">") {
        if !paragraph.isEmpty || list != nil { let held = quote; quote = []; flush(); quote = held }
        var inner = line.dropFirst()
        if inner.hasPrefix(" ") { inner = inner.dropFirst() }
        quote.append(inner)
        continue
      }
      if let item = listItem(line) {
        if let current = list, current.ordered == item.ordered {
          list?.items.append(item.text)
        } else {
          flush()
          list = (item.ordered, item.number, [item.text])
        }
        continue
      }
      if list != nil { list!.items[list!.items.count - 1] += "\n" + line; continue }
      if !quote.isEmpty { flush() }
      paragraph.append(line)
    }
    if let open = fence { blocks.append(.code(lang: open.lang, code: open.lines.joined(separator: "\n"), open: true)) }
    flush()
    return blocks
  }

  private static func headingOf(_ line: Substring) -> (Int, String)? {
    let hashes = line.prefix { $0 == "#" }.count
    guard (1...6).contains(hashes) else { return nil }
    let rest = line.dropFirst(hashes)
    guard rest.hasPrefix(" ") else { return nil }
    return (hashes, rest.trimmingCharacters(in: .whitespaces))
  }

  private static func isRule(_ line: Substring) -> Bool {
    let trimmed = line.trimmingCharacters(in: .whitespaces)
    guard trimmed.count >= 3, let first = trimmed.first, "-*_".contains(first) else { return false }
    return trimmed.allSatisfy { $0 == first }
  }

  private static func listItem(_ line: Substring) -> (ordered: Bool, number: Int, text: String)? {
    let body = line.drop { $0 == " " }
    if let marker = body.first, "-*+".contains(marker) {
      let rest = body.dropFirst()
      guard rest.hasPrefix(" ") else { return nil }
      return (false, 1, rest.trimmingCharacters(in: .whitespaces))
    }
    let digits = body.prefix { $0.isASCII && $0.isNumber }
    guard (1...9).contains(digits.count) else { return nil }
    let rest = body.dropFirst(digits.count)
    guard let marker = rest.first, marker == "." || marker == ")", rest.dropFirst().hasPrefix(" ") else { return nil }
    return (true, Int(digits) ?? 1, rest.dropFirst().trimmingCharacters(in: .whitespaces))
  }

  /// Inline runs; unmatched markers stay literal text.
  static func inline(_ text: String) -> [MarkdownRun] {
    let chars = Array(text)
    var runs: [MarkdownRun] = []
    var plain = ""
    func push(_ run: MarkdownRun) {
      if !plain.isEmpty { runs.append(MarkdownRun(kind: .text, text: plain)); plain = "" }
      runs.append(run)
    }
    func find(_ needle: [Character], from: Int) -> Int? {
      var at = from
      while at + needle.count <= chars.count {
        if Array(chars[at..<(at + needle.count)]) == needle { return at }
        at += 1
      }
      return nil
    }
    func isWord(_ at: Int) -> Bool { at >= 0 && at < chars.count && (chars[at].isLetter || chars[at].isNumber) }
    func bracketed(_ at: Int) -> (label: String, url: String, end: Int)? {
      guard chars[at] == "[", let close = find(["]"], from: at + 1), close + 1 < chars.count, chars[close + 1] == "(",
            let end = find([")"], from: close + 2) else { return nil }
      let label = String(chars[(at + 1)..<close])
      let url = String(chars[(close + 2)..<end])
      if label.contains("\n") || url.contains("\n") || url.contains(" ") { return nil }
      return (label, url, end)
    }

    var at = 0
    while at < chars.count {
      let c = chars[at]
      if c == "\u{60}", let end = find(["\u{60}"], from: at + 1), end > at + 1 {
        push(MarkdownRun(kind: .code, text: String(chars[(at + 1)..<end]))); at = end + 1; continue
      }
      if c == "!", at + 1 < chars.count, chars[at + 1] == "[", let link = bracketed(at + 1) {
        push(MarkdownRun(kind: .image, text: link.label, url: link.url)); at = link.end + 1; continue
      }
      if c == "[", let link = bracketed(at) {
        push(MarkdownRun(kind: .link, text: link.label, url: link.url)); at = link.end + 1; continue
      }
      if c == "*", at + 1 < chars.count, chars[at + 1] == "*", at + 2 < chars.count, chars[at + 2] != " ",
         let end = find(["*", "*"], from: at + 2), end > at + 2, chars[end - 1] != " " {
        push(MarkdownRun(kind: .bold, text: String(chars[(at + 2)..<end]))); at = end + 2; continue
      }
      if c == "*" || c == "_", at + 1 < chars.count, chars[at + 1] != " ", chars[at + 1] != c,
         !(c == "_" && isWord(at - 1)), let end = find([c], from: at + 1), end > at + 1, chars[end - 1] != " ",
         !(c == "_" && isWord(end + 1)) {
        push(MarkdownRun(kind: .italic, text: String(chars[(at + 1)..<end]))); at = end + 1; continue
      }
      plain.append(c)
      at += 1
    }
    if !plain.isEmpty { runs.append(MarkdownRun(kind: .text, text: plain)) }
    return runs
  }
}

/// Re-parses only the text after the last blank line outside a fence, so a streaming append costs
/// the open tail, not the whole message. Offsets are UTF-8 bytes (O(1) on native strings).
struct MarkdownCache: Sendable {
  private var stableText = ""
  private var stableBytes = 0
  private var stableBlocks: [MarkdownBlock] = []
  private(set) var blocks: [MarkdownBlock] = []
  /// Leading blocks of the last \`update\` that are identical to the previous update's output.
  private(set) var unchangedPrefix = 0

  mutating func update(_ source: String) -> [MarkdownBlock] {
    var text = source
    if text.utf8.contains(13) { text = text.replacingOccurrences(of: "\r\n", with: "\n") }
    if stableBytes > 0, !Self.hasPrefix(text, stableText) {
      stableText = ""
      stableBytes = 0
      stableBlocks = []
    }
    unchangedPrefix = min(stableBlocks.count, blocks.count)
    let utf8 = text.utf8
    var tail = Substring(text)[utf8.index(utf8.startIndex, offsetBy: stableBytes)...]
    let boundary = Self.lastStableBoundary(tail)
    if boundary > 0 {
      let cut = tail.utf8.index(tail.utf8.startIndex, offsetBy: boundary)
      let settled = String(tail[..<cut])
      stableBlocks += FeedMarkdown.parse(settled)
      stableText += settled
      stableBytes += boundary
      tail = tail[cut...]
    }
    blocks = stableBlocks + FeedMarkdown.parse(String(tail))
    return blocks
  }

  private static func hasPrefix(_ text: String, _ prefix: String) -> Bool {
    var text = text
    var prefix = prefix
    return text.withUTF8 { whole in
      prefix.withUTF8 { head in
        head.count <= whole.count && (head.count == 0 || memcmp(whole.baseAddress!, head.baseAddress!, head.count) == 0)
      }
    }
  }

  /// UTF-8 length up to and including the last blank line that is outside a code fence.
  static func lastStableBoundary(_ text: Substring) -> Int {
    var inFence = false
    var boundary = 0
    var lineStart = 0
    var previousBlank = false
    var index = 0
    var bytes = Array(text.utf8)
    bytes.withUnsafeMutableBufferPointer { buffer in
      while index < buffer.count {
        if buffer[index] == 10 {
          let line = buffer[lineStart..<index]
          if line.count >= 3, line[lineStart] == 96, line[lineStart + 1] == 96, line[lineStart + 2] == 96 {
            inFence.toggle()
            previousBlank = false
          } else {
            let blank = line.allSatisfy { $0 == 32 || $0 == 9 }
            if blank && !inFence && !previousBlank { boundary = index + 1 }
            previousBlank = blank
          }
          lineStart = index + 1
        }
        index += 1
      }
    }
    return boundary
  }
}
