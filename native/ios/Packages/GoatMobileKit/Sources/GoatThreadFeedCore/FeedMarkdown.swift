import Foundation

/// Inline run of a markdown block.
struct MarkdownRun: Equatable, Sendable {
  enum Kind: String, Sendable { case text, code, link, image, math }
  let kind: Kind
  let text: String
  var url: String? = nil
  var bold = false
  var italic = false
  var strike = false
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
/// italic, strike, links and images inline). Same grammar as the Kotlin parser (`tests/fixtures/markdown.json`).
enum FeedMarkdown {
  /// The cache and block parser must agree about blank lines inside fences.
  fileprivate struct Fence {
    let marker: Character
    let width: Int
    let lang: String

    init?(_ line: Substring) {
      let indent = line.prefix { $0 == " " }.count
      guard indent <= 3 else { return nil }
      let body = line.dropFirst(indent)
      guard let first = body.first, first == "`" || first == "~" else { return nil }
      let length = body.prefix { $0 == first }.count
      guard length >= 3 else { return nil }
      let info = body.dropFirst(length)
      guard first != "`" || !info.contains("`") else { return nil }
      marker = first
      width = length
      lang = info.trimmingCharacters(in: .whitespaces)
    }

    func closes(_ open: Fence) -> Bool {
      marker == open.marker && width >= open.width && lang.isEmpty
    }
  }

  static func parse(_ source: String) -> [MarkdownBlock] {
    let text = source.utf8.contains(13) ? source.replacingOccurrences(of: "\r\n", with: "\n") : source
    return parseNormalized(Substring(text))
  }

  /// Parses text whose `\r\n` sequences have already been normalized to `\n` (avoids double-normalizing `\r\r\n`).
  static func parseNormalized(_ text: Substring) -> [MarkdownBlock] {
    var blocks: [MarkdownBlock] = []
    var paragraph: [Substring] = []
    var quote: [Substring] = []
    var list: (ordered: Bool, start: Int, items: [String])?
    var fence: Fence?
    var fenceLines: [Substring] = []
    var indented: [Substring] = []

    func flush() {
      if !indented.isEmpty {
        blocks.append(.code(lang: "", code: indented.joined(separator: "\n"), open: false))
        indented = []
      }
      if !paragraph.isEmpty { blocks.append(.paragraph(inline(paragraph.joined(separator: "\n")))); paragraph = [] }
      if !quote.isEmpty { blocks.append(.quote(inline(quote.joined(separator: "\n")))); quote = [] }
      if let current = list { blocks.append(.list(ordered: current.ordered, start: current.start, items: current.items.map(inline))); list = nil }
    }

    for line in text.split(separator: "\n", omittingEmptySubsequences: false) {
      let marker = Fence(line)
      if let open = fence {
        if marker?.closes(open) == true {
          blocks.append(.code(lang: open.lang, code: fenceLines.joined(separator: "\n"), open: false))
          fence = nil
          fenceLines = []
        } else {
          fenceLines.append(line)
        }
        continue
      }
      if list == nil && paragraph.isEmpty && quote.isEmpty && (line.hasPrefix("    ") || line.hasPrefix("\t")) {
        indented.append(line.dropFirst(line.first == "\t" ? 1 : 4))
        continue
      }
      if !indented.isEmpty { flush() }
      if let marker {
        flush()
        fence = marker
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
    if let open = fence { blocks.append(.code(lang: open.lang, code: fenceLines.joined(separator: "\n"), open: true)) }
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

  // Keep the CJK ranges in sync with goat2-client-markdown's inline flanking rules.
  private static func cjk(_ c: Unicode.Scalar) -> Bool {
    switch c.value {
    case 0x1100...0x11ff, 0x2e80...0x2fdf, 0x3000...0x318f, 0x31a0...0x9fff,
         0xa960...0xa97f, 0xac00...0xd7ff, 0xf900...0xfaff, 0xfe30...0xfe4f,
         0xff00...0xffef, 0x20000...0x3ffff: return true
    default: return false
    }
  }

  private static let punctuation = CharacterSet.punctuationCharacters.union(.symbols)
  private static let sigilRegex = try? NSRegularExpression(
    pattern: #"^(?:loop|cxc-loop|goat:[\w-]+|[A-Z_][A-Z0-9_]+)(?:\s+[a-zA-Z]+)*$"#
  )

  private static func isDoubleEmphasisStart(_ chars: [Unicode.Scalar], at start: Int, limit: Int) -> Bool {
    guard start + 1 < limit else { return false }
    let first = chars[start]
    return (first == "*" || first == "_" || first == "~") && chars[start + 1] == first
  }

  private static func isWwwDot(_ chars: [Unicode.Scalar], at start: Int) -> Bool {
    guard start + 3 < chars.count else { return false }
    let c1 = chars[start + 1]
    let c2 = chars[start + 2]
    return (c1 == "w" || c1 == "W") && (c2 == "w" || c2 == "W") && chars[start + 3] == "."
  }

  private static func runEnd(_ chars: [Unicode.Scalar], _ at: Int) -> Int {
    var end = at + 1
    while end < chars.count && chars[end] == chars[at] { end += 1 }
    return end
  }

  // Index opaque spans before matching emphasis. Even a long series of failed openers
  // only visits each character a bounded number of times.
  private static func inlineEnds(_ chars: [Unicode.Scalar]) -> [Int: Int] {
    var ends: [Int: Int] = [:]
    var previous: [Int: Int] = [:]
    var hasTick = false
    var hasAngle = false
    for c in chars {
      if c == "`" { hasTick = true }
      else if c == "<" { hasAngle = true }
    }
    // Code has priority over math. A backslash inside a span is literal,
    // so index all runs before skipping escapes in the prose pass.
    if hasTick {
      var tick = 0
      while tick < chars.count {
        guard chars[tick] == "`" else { tick += 1; continue }
        let end = runEnd(chars, tick)
        if let last = previous.updateValue(tick, forKey: end - tick) { ends[last] = tick }
        tick = end
      }
      previous.removeAll(keepingCapacity: true)
    }
    var labels: [Int] = []
    var parens: [Int] = []
    var math: [Unicode.Scalar: [Int]] = [:]
    var i = 0
    while i < chars.count {
      switch chars[i] {
      case "`":
        let end = runEnd(chars, i)
        i = (ends[i] ?? i) + (end - i)
        continue
      case "$":
        let end = runEnd(chars, i)
        if let last = previous.updateValue(i, forKey: end - i) { ends[last] = i }
        i = end
        continue
      case "\\":
        if i + 1 < chars.count {
          switch chars[i + 1] {
          case "(": math[")", default: []].append(i)
          case "[": math["]", default: []].append(i)
          case ")", "]": if let open = math[chars[i + 1]]?.popLast() { ends[open] = i + 1 }
          default: break
          }
        }
        i += 2
        continue
      case "[": labels.append(i)
      case "]": if let open = labels.popLast() { ends[open] = i }
      case "(": parens.append(i)
      case ")": if let open = parens.popLast() { ends[open] = i }
      case "\n": labels.removeAll(); parens.removeAll()
      case " ", "\t": parens.removeAll()
      default: break
      }
      i += 1
    }

    // Tags, quoted attributes, angle autolinks and matching raw HTML elements.
    if hasAngle {
      var tags: [String: [Int]] = [:]
      i = 0
      while i + 1 < chars.count {
        guard chars[i] == "<", chars[i + 1].properties.isAlphabetic || "/!?".unicodeScalars.contains(chars[i + 1]) else {
          i += 1
          continue
        }
        let start = i
        i += 1
        let closing = chars[i] == "/"
        if closing { i += 1 }
        let name = i
        while i < chars.count && (CharacterSet.alphanumerics.contains(chars[i]) || chars[i] == "-") { i += 1 }
        let tag = String(String.UnicodeScalarView(chars[name..<i])).lowercased()
        var quote: Unicode.Scalar?
        while i < chars.count {
          let c = chars[i]
          if let active = quote { if c == active { quote = nil } }
          else if c == "\"" || c == "'" { quote = c }
          else if c == ">" { break }
          i += 1
        }
        if i == chars.count { break }
        ends[start] = i
        if !tag.isEmpty {
          if closing, let open = tags[tag]?.popLast() { ends[open] = i }
          else if !closing && chars[i - 1] != "/" { tags[tag, default: []].append(start) }
        }
        i += 1
      }
    }
    return ends
  }

  private struct Token {
    let start: Int
    let end: Int
    var run: MarkdownRun? = nil
    var marker = ""
    var delta = 0
  }

  static func inline(_ text: String) -> [MarkdownRun] {
    if text.isEmpty { return [] }
    var hasMarker = false
    for byte in text.utf8 {
      if byte == 0x2A || byte == 0x5F || byte == 0x7E || byte == 0x60 || byte == 0x5B || byte == 0x24 || byte == 0x5C {
        hasMarker = true
        break
      }
    }
    guard hasMarker else {
      return [MarkdownRun(kind: .text, text: text)]
    }
    let chars = Array(text.unicodeScalars)
    let ends = inlineEnds(chars)
    var tokens: [Token] = []
    var pending: [Int] = []
    var openers: [String: [Int]] = [:]

    func slice(_ start: Int, _ end: Int) -> String {
      String(String.UnicodeScalarView(chars[start..<end]))
    }

    func formula(_ start: Int, _ end: Int, _ width: Int) -> Bool {
      guard (1...4096).contains(end - start - 2 * width) else { return false }
      let body = slice(start + width, end - width)
      guard !body.allSatisfy(\.isWhitespace), !body.contains("`"),
            !body.hasPrefix("**"), !body.hasPrefix("__"), !body.hasPrefix("~~") else { return false }
      if width == 1 {
        if chars[start + 1].properties.isWhitespace || chars[end - 2].properties.isWhitespace || body.contains("\n") { return false }
        if end < chars.count, chars[end].isASCII, CharacterSet.alphanumerics.contains(chars[end]) || chars[end] == "_" { return false }
        if let sigilRegex, sigilRegex.firstMatch(in: body, range: NSRange(location: 0, length: (body as NSString).length)) != nil { return false }
      }
      tokens.append(Token(start: start, end: end, run: MarkdownRun(kind: .math, text: slice(start, end))))
      return true
    }

    func delimiter(_ start: Int, _ end: Int) {
      let ch = chars[start]
      if end - start > 3 || (ch == "~" && end - start != 2) { return }
      let before = start > 0 ? chars[start - 1] : " "
      let after = end < chars.count ? chars[end] : " "
      let bw = before.properties.isWhitespace, aw = after.properties.isWhitespace
      let bp = punctuation.contains(before), ap = punctuation.contains(after)
      let left = !aw && (!ap || bw || bp || cjk(before))
      let right = !bw && (!bp || aw || ap || cjk(after))
      let canOpen = left && (ch != "_" || !right || bp || (cjk(before) && ap))
      let canClose = right && (ch != "_" || !left || ap || (cjk(after) && bp))
      let mark = slice(start, end)
      if canClose, let open = openers[mark]?.last {
        // Discard crossing openers. Every pending token is pushed and popped at most once.
        while let top = pending.last, top >= open {
          pending.removeLast()
          openers[tokens[top].marker]?.removeLast()
        }
        tokens[open].delta = 1
        tokens.append(Token(start: start, end: end, marker: mark, delta: -1))
      } else if canOpen {
        openers[mark, default: []].append(tokens.count)
        pending.append(tokens.count)
        tokens.append(Token(start: start, end: end, marker: mark))
      }
    }

    var at = 0
    while at < chars.count {
      let c = chars[at]
      if c == "\\", at + 1 < chars.count {
        if let close = ends[at] {
          _ = formula(at, close + 1, 2)
          at = close + 1
          continue
        }
        at = "*_~`".unicodeScalars.contains(chars[at + 1]) ? runEnd(chars, at + 1) : at + 2
        continue
      }
      if c == "<", let close = ends[at] { at = close + 1; continue }
      if c == "`" || c == "$" {
        let end = runEnd(chars, at)
        guard let close = ends[at] else { at = end; continue }
        let next = close + end - at
        if c == "`" {
          tokens.append(Token(start: at, end: next, run: MarkdownRun(kind: .code, text: slice(end, close))))
        } else if !(end - at <= 2 && formula(at, next, end - at)), chars[close - 1].properties.isWhitespace ||
                  (!chars[end..<close].contains("`") && !isDoubleEmphasisStart(chars, at: end, limit: close)) {
          at = end
          continue
        }
        at = next
        continue
      }
      if c == "[" || (c == "!" && at + 1 < chars.count && chars[at + 1] == "[") {
        let bracket = c == "!" ? at + 1 : at
        if let label = ends[bracket], label + 1 < chars.count, chars[label + 1] == "(", let close = ends[label + 1] {
          let run = MarkdownRun(kind: c == "!" ? .image : .link, text: slice(bracket + 1, label), url: slice(label + 2, close))
          tokens.append(Token(start: at, end: close + 1, run: run))
          at = close + 1
          continue
        }
      }
      if (c == ":" && chars[at...].starts(with: "://".unicodeScalars)) ||
          ((c == "w" || c == "W") && isWwwDot(chars, at: at)) {
        while at < chars.count && !chars[at].properties.isWhitespace && chars[at] != "<" && chars[at] != ">" { at += 1 }
        continue
      }
      if c == "*" || c == "_" || c == "~" {
        let end = runEnd(chars, at)
        delimiter(at, end)
        at = end
      } else { at += 1 }
    }

    var runs: [MarkdownRun] = []
    var bold = 0, italic = 0, strike = 0, plain = 0
    func emit(_ run: MarkdownRun) {
      var styled = run
      styled.bold = bold > 0
      styled.italic = italic > 0
      styled.strike = strike > 0
      runs.append(styled)
    }
    for token in tokens {
      if token.run == nil && token.delta == 0 { continue }
      if plain < token.start { emit(MarkdownRun(kind: .text, text: slice(plain, token.start))) }
      if let run = token.run { emit(run) }
      else if token.marker == "~~" { strike += token.delta }
      else {
        if token.marker.count >= 2 { bold += token.delta }
        if token.marker.count != 2 { italic += token.delta }
      }
      plain = token.end
    }
    if plain < chars.count { emit(MarkdownRun(kind: .text, text: slice(plain, chars.count))) }
    return runs
  }
}

/// Re-parses only the text after the last blank line outside a fence, so a streaming append costs
/// the open tail, not the whole message. Supports O(chunk_len) streaming appends without retaining
/// `FeedModel`'s full `String` buffer (preserving unique COW ownership) and without copying
/// `stableBlocks` on every delta.
struct MarkdownCache: Sendable {
  private var stableText = ""
  private var stableBytes = 0
  private(set) var stableBlocks: [MarkdownBlock] = []
  private(set) var tailBlocks: [MarkdownBlock] = []
  private var tailText = ""
  private var lastByteWasCR = false
  private var initialized = false
  /// Leading blocks of the last update/append that are identical to the previous output.
  private(set) var unchangedPrefix = 0
  /// Monotonic generation incremented whenever parsed blocks change.
  private(set) var version: UInt64 = 0

  var blocks: [MarkdownBlock] { stableBlocks + tailBlocks }
  var totalCount: Int { stableBlocks.count + tailBlocks.count }
  var isInitialized: Bool { initialized }

  /// Full replacement (cold parse or `replaceText`). Does NOT retain the caller's full source buffer.
  mutating func replace(_ source: String) {
    stableText = ""
    stableBytes = 0
    stableBlocks.removeAll(keepingCapacity: true)
    let normalized = source.utf8.contains(13) ? source.replacingOccurrences(of: "\r\n", with: "\n") : source
    lastByteWasCR = normalized.utf8.last == 0x0D
    let fullSub = Substring(normalized)
    let boundary = Self.lastStableBoundary(fullSub)
    if boundary > 0 {
      let cut = fullSub.utf8.index(fullSub.utf8.startIndex, offsetBy: boundary)
      stableBlocks = FeedMarkdown.parseNormalized(fullSub[..<cut])
      tailText = String(fullSub[cut...])
    } else {
      tailText = normalized
    }
    tailBlocks = FeedMarkdown.parseNormalized(Substring(tailText))
    unchangedPrefix = 0
    initialized = true
    version &+= 1
  }

  /// True O(chunk + tail) streaming append driven by `FeedTextLaneDelta.append`.
  /// Handles `\r` + `\n` across chunk boundaries identically to full-string `\r\n -> \n` without
  /// double-normalizing `\r\r\n`, and never scans or copies `stableBlocks`.
  mutating func append(_ chunk: String) {
    guard initialized else {
      replace(chunk)
      return
    }
    if chunk.isEmpty {
      unchangedPrefix = stableBlocks.count + tailBlocks.count
      return
    }
    let previousStableCount = stableBlocks.count
    let rawStartsWithLF = chunk.utf8.first == 0x0A
    let chunkNormalized = chunk.utf8.contains(13) ? chunk.replacingOccurrences(of: "\r\n", with: "\n") : chunk
    if lastByteWasCR && rawStartsWithLF {
      // Previous chunk ended with '\r' and this raw chunk starts with '\n': collapse only that single cross-chunk '\r\n'.
      if tailText.utf8.last == 0x0D {
        tailText.removeLast()
      }
    }
    tailText.append(chunkNormalized)
    lastByteWasCR = chunk.utf8.last == 0x0D

    let tailSub = Substring(tailText)
    let boundary = Self.lastStableBoundary(tailSub)
    if boundary > 0 {
      let cut = tailSub.utf8.index(tailSub.utf8.startIndex, offsetBy: boundary)
      let settled = tailSub[..<cut]
      let settledBlocks = FeedMarkdown.parseNormalized(settled)
      stableBlocks.append(contentsOf: settledBlocks)
      tailText = String(tailSub[cut...])
    }
    tailBlocks = FeedMarkdown.parseNormalized(Substring(tailText))
    unchangedPrefix = previousStableCount
    version &+= 1
  }

  /// Standalone full-string incremental update (used by `FeedCoreTests` and legacy callers).
  mutating func update(_ source: String) -> [MarkdownBlock] {
    let text = source.utf8.contains(13) ? source.replacingOccurrences(of: "\r\n", with: "\n") : source
    if !initialized || (stableBytes > 0 && !Self.hasPrefix(text, stableText)) {
      stableText = ""
      stableBytes = 0
      stableBlocks.removeAll(keepingCapacity: true)
      tailBlocks.removeAll(keepingCapacity: true)
    }
    let previousCount = stableBlocks.count + tailBlocks.count
    unchangedPrefix = min(stableBlocks.count, previousCount)
    let utf8 = text.utf8
    var tail = Substring(text)[utf8.index(utf8.startIndex, offsetBy: stableBytes)...]
    let boundary = Self.lastStableBoundary(tail)
    if boundary > 0 {
      let cut = tail.utf8.index(tail.utf8.startIndex, offsetBy: boundary)
      let settled = String(tail[..<cut])
      stableBlocks += FeedMarkdown.parseNormalized(Substring(settled))
      stableText += settled
      stableBytes += boundary
      tail = tail[cut...]
    }
    tailText = String(tail)
    lastByteWasCR = tailText.utf8.last == 0x0D
    tailBlocks = FeedMarkdown.parseNormalized(tail)
    initialized = true
    version &+= 1
    return stableBlocks + tailBlocks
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
    var fence: FeedMarkdown.Fence?
    var boundary = 0
    var start = text.startIndex
    for end in text.indices where text[end] == "\n" {
      let line = text[start..<end]
      start = text.index(after: end)
      if let marker = FeedMarkdown.Fence(line) {
        if let open = fence {
          if marker.closes(open) { fence = nil }
        } else {
          fence = marker
        }
      } else if fence == nil && line.allSatisfy({ $0 == " " || $0 == "\t" }) {
        boundary = text.utf8.distance(from: text.startIndex, to: start)
      }
    }
    return boundary
  }
}
