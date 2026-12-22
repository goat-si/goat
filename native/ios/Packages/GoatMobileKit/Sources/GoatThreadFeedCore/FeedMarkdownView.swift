#if canImport(UIKit)
import UIKit

/// Colors one markdown surface draws with (assistant prose, user bubble, reasoning).
struct MarkdownPalette {
  var body: UIColor
  var strong: UIColor
  var link: UIColor
  var codeText: UIColor
  var codeBackground: UIColor
  var quoteBackground: UIColor
  var quoteBorder: UIColor
  var rule: UIColor

  static func assistant(_ theme: FeedTheme) -> MarkdownPalette { theme.styles.assistantPalette }
  static func user(_ theme: FeedTheme) -> MarkdownPalette { theme.styles.userPalette }
  static func muted(_ theme: FeedTheme) -> MarkdownPalette { theme.styles.mutedPalette }
}

/// Identifies which palette a cached markdown render used so user/assistant/reasoning entries never alias.
enum MarkdownPaletteKind: UInt8 {
  case assistant = 0
  case user = 1
  case muted = 2
}

/// Bounded LRU cache of pre-styled markdown blocks and measured heights across cell reuse.
/// Evicted on row removal/update, theme change, Dynamic Type change, resetWindow, off-screen stream, and memory pressure.
final class FeedMarkdownRenderCache {
  enum StyledBlock {
    case text(attributed: NSAttributedString, links: [(url: String, image: Bool)], quoted: Bool, formulas: [FeedMathAttachment])
    case formula(FeedMathAttachment)
    case code(lang: String, code: String)
    case rule
  }

  struct Entry {
    let textVersion: UInt64
    let themeVersion: UInt64
    let paletteKind: MarkdownPaletteKind
    let styledBlocks: [StyledBlock]
    var measuredWidth: CGFloat
    var heights: [CGFloat]
    var naturalMaxWidth: CGFloat
    var naturalWidth: CGFloat
  }

  private let capacity: Int
  private var entries: [ExactRowID: Entry] = [:]
  private var order: [ExactRowID] = []

  init(capacity: Int = 128) {
    self.capacity = max(1, capacity)
  }

  func get(rowId: ExactRowID, textVersion: UInt64, themeVersion: UInt64, paletteKind: MarkdownPaletteKind) -> Entry? {
    guard let entry = entries[rowId],
          entry.textVersion == textVersion,
          entry.themeVersion == themeVersion,
          entry.paletteKind == paletteKind else {
      return nil
    }
    return entry
  }

  func put(rowId: ExactRowID, entry: Entry) {
    if entries[rowId] == nil {
      order.append(rowId)
      if order.count > capacity {
        let evicted = order.removeFirst()
        entries.removeValue(forKey: evicted)
      }
    }
    entries[rowId] = entry
  }

  func updateMeasurements(rowId: ExactRowID, textVersion: UInt64, themeVersion: UInt64, paletteKind: MarkdownPaletteKind,
                          width: CGFloat, heights: [CGFloat], naturalMaxWidth: CGFloat? = nil, naturalWidth: CGFloat? = nil) {
    guard var entry = entries[rowId],
          entry.textVersion == textVersion,
          entry.themeVersion == themeVersion,
          entry.paletteKind == paletteKind else { return }
    entry.measuredWidth = width
    entry.heights = heights
    if let naturalMaxWidth, let naturalWidth {
      entry.naturalMaxWidth = naturalMaxWidth
      entry.naturalWidth = naturalWidth
    }
    entries[rowId] = entry
  }

  func remove(_ rowId: ExactRowID) {
    if entries.removeValue(forKey: rowId) != nil {
      order.removeAll { $0 == rowId }
    }
  }

  func removeAll() {
    entries.removeAll(keepingCapacity: true)
    order.removeAll(keepingCapacity: true)
  }
}

/// Where a tapped link goes: the shared markdown link rules (`crates/goat2-client-markdown/src/links.rs`, the TS
/// `classifyFeedLink`). http(s) and mailto are web links, GOAT thread links open the thread, citation and context links
/// go to the app, file paths keep their `:line` position, and every other scheme (`javascript:`, `data:`, ...) is blocked.
enum FeedLinkTarget: Equatable {
  case web(String)
  case file(String)
  case media(String)
  case thread(String)
  case goat(String)
  case blocked

  static func classify(_ raw: String, image: Bool) -> FeedLinkTarget {
    // Browsers drop tab and newline anywhere and C0 controls / spaces at both ends.
    let scalars = raw.unicodeScalars.filter { $0 != "\t" && $0 != "\n" && $0 != "\r" }
    var trimmed = Substring.UnicodeScalarView(scalars)
    while let first = trimmed.first, first.value <= 0x20 { trimmed.removeFirst() }
    while let last = trimmed.last, last.value <= 0x20 { trimmed.removeLast() }
    let cleaned = String(trimmed)
    if cleaned.isEmpty { return .blocked }
    let parts = scheme(of: cleaned)
    let lower = parts?.scheme.lowercased()
    if image { return lower == "http" || lower == "https" ? .media(cleaned) : .blocked }
    if let parts, let lower {
      if ["javascript", "vbscript", "data"].contains(lower) { return .blocked }
      // `main.rs:42` is a file position; `tel:123` is a scheme (a file name has an extension).
      if parts.scheme.contains("."), !parts.rest.hasPrefix("//"), isPositionOnly(parts.rest) { return .file(cleaned) }
      switch lower {
      case "http", "https", "mailto":
        return .web(cleaned)
      case "goat-thread", "t3-thread":
        let id = parts.rest.hasPrefix("//v1/") ? String(parts.rest.dropFirst(5)) : ""
        let decoded = id.removingPercentEncoding ?? id
        let bad = id.isEmpty
          || id.unicodeScalars.contains { "/?#\\".unicodeScalars.contains($0) || CharacterSet.whitespacesAndNewlines.contains($0) || $0.value < 0x20 || $0.value == 0x7f }
          || decoded == "." || decoded == ".." || decoded.contains("/") || decoded.contains("\\")
        return bad ? .blocked : .thread(id)
      case "goat-citation", "t3-citation", "goat-context", "t3-context":
        return parts.rest.hasPrefix("//v1/") ? .goat(cleaned) : .blocked
      case "file":
        let path = parts.rest.hasPrefix("//") ? String(parts.rest.dropFirst(2)) : parts.rest
        return path.isEmpty ? .blocked : .file(path)
      default:
        return .blocked
      }
    }
    // An in-document anchor has nowhere to go in a feed; a protocol-relative link leaves for an unknown origin.
    if cleaned.hasPrefix("#") || cleaned.hasPrefix("//") { return .blocked }
    return .file(cleaned)
  }

  private static func isDigits(_ value: Substring) -> Bool { !value.isEmpty && value.allSatisfy { $0.isASCII && $0.isNumber } }

  private static func isPositionOnly(_ rest: String) -> Bool {
    if let colon = rest.firstIndex(of: ":") { return isDigits(rest[..<colon]) && isDigits(rest[rest.index(after: colon)...]) }
    if let dash = rest.firstIndex(of: "-") { return isDigits(rest[..<dash]) && isDigits(rest[rest.index(after: dash)...]) }
    return isDigits(Substring(rest))
  }

  private static func scheme(of href: String) -> (scheme: String, rest: String)? {
    guard let colon = href.firstIndex(of: ":"), colon != href.startIndex else { return nil }
    let chars = Array(href.unicodeScalars.prefix(3))
    let windowsAbsolute = (chars.count == 3 && chars[0].isASCII && CharacterSet.letters.contains(chars[0]) && chars[1] == ":"
      && (chars[2] == "\\" || chars[2] == "/")) || href.hasPrefix("\\\\")
    if windowsAbsolute { return nil }
    let scheme = String(href[..<colon])
    guard let first = scheme.unicodeScalars.first, first.isASCII, CharacterSet.letters.contains(first),
          scheme.unicodeScalars.allSatisfy({ $0.isASCII && (CharacterSet.alphanumerics.contains($0) || "+.-".unicodeScalars.contains($0)) })
    else { return nil }
    return (scheme, String(href[href.index(after: colon)...]))
  }
}

/// One text block. A label (cheap to restyle on every streamed token, unlike a text view) that finds
/// tapped links with TextKit only when tapped. Text selection inside prose is not offered here.
final class FeedTextView: UILabel {
  var links: [(url: String, image: Bool)] = []
  var onLink: ((FeedLinkTarget) -> Void)?
  var textContainerInset: UIEdgeInsets = .zero
  var formulas: [FeedMathAttachment] = []
  var formulaRow: ExactRowID?
  var formulaVersion: UInt64 = 0
  private var quoted = false
  private var lastTap: CGPoint = .zero

  init() {
    super.init(frame: .zero)
    numberOfLines = 0
    isUserInteractionEnabled = true
    addGestureRecognizer(FeedTap { [weak self] in self?.handleTap() })
  }

  @available(*, unavailable)
  required init?(coder: NSCoder) { fatalError("init(coder:) is unused") }

  /// Quote styling (background, hairline, padding); untouched when the style does not change.
  func setQuoteStyle(_ palette: MarkdownPalette?) {
    let wantsQuote = palette != nil
    if !wantsQuote && !quoted { return }
    quoted = wantsQuote
    backgroundColor = palette?.quoteBackground ?? .clear
    layer.cornerRadius = wantsQuote ? 8 : 0
    layer.borderWidth = wantsQuote ? 1 : 0
    layer.borderColor = palette?.quoteBorder.cgColor
    clipsToBounds = wantsQuote
    textContainerInset = wantsQuote ? UIEdgeInsets(top: 8, left: 10, bottom: 8, right: 10) : .zero
  }

  override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent?) {
    if let touch = touches.first { lastTap = touch.location(in: self) }
    super.touchesEnded(touches, with: event)
  }

  override func didMoveToWindow() {
    super.didMoveToWindow()
    if window != nil && !formulas.isEmpty { setNeedsDisplay() }
  }

  override func drawText(in rect: CGRect) {
    let inner = rect.inset(by: textContainerInset)
    if formulas.isEmpty { super.drawText(in: inner) } else { drawFormulaText(in: inner) }
  }

  override func sizeThatFits(_ size: CGSize) -> CGSize {
    let horizontal = textContainerInset.left + textContainerInset.right
    let inner = super.sizeThatFits(CGSize(width: size.width - horizontal, height: .greatestFiniteMagnitude))
    return CGSize(width: inner.width + horizontal, height: inner.height + textContainerInset.top + textContainerInset.bottom)
  }

  /// The link run under `point` (label coordinates), if any.
  func link(at point: CGPoint) -> FeedLinkTarget? {
    guard let attributed = attributedText, !links.isEmpty else { return nil }
    let storage = NSTextStorage(attributedString: attributed)
    let layout = NSLayoutManager()
    let container = NSTextContainer(size: bounds.inset(by: textContainerInset).size)
    container.lineFragmentPadding = 0
    layout.addTextContainer(container)
    storage.addLayoutManager(layout)
    let local = CGPoint(x: point.x - textContainerInset.left, y: point.y - textContainerInset.top)
    var fraction: CGFloat = 0
    let glyph = layout.glyphIndex(for: local, in: container, fractionOfDistanceThroughGlyph: &fraction)
    guard layout.boundingRect(forGlyphRange: NSRange(location: glyph, length: 1), in: container).contains(local) else { return nil }
    let index = layout.characterIndexForGlyph(at: glyph)
    guard let url = storage.attribute(.link, at: index, effectiveRange: nil) as? URL, url.scheme == "goat-feed-link",
          let at = Int(url.host ?? ""), links.indices.contains(at) else { return nil }
    return FeedLinkTarget.classify(links[at].url, image: links[at].image)
  }

  private func handleTap() {
    if let target = link(at: lastTap) { onLink?(target) }
  }
}

enum FeedAttributed {
  static func runs(_ runs: [MarkdownRun], font: UIFont, line: CGFloat, palette: MarkdownPalette, theme: FeedTheme,
                   links: inout [(url: String, image: Bool)],
                   paragraphStyle: NSParagraphStyle? = nil,
                   headingLevel: Int? = nil,
                   formulas: inout [FeedMathAttachment]) -> NSAttributedString {
    let styles = theme.styles
    let paragraph: NSParagraphStyle
    if let paragraphStyle {
      paragraph = paragraphStyle
    } else if let headingLevel {
      let idx = max(0, min(5, headingLevel - 1))
      paragraph = styles.headingProseParagraphs[idx]
    } else if abs(line - theme.body.line) < 0.01 {
      paragraph = styles.bodyProseParagraph
    } else {
      let mutable = theme.paragraph(line)
      mutable.lineBreakStrategy.insert(.hangulWordPriority)
      paragraph = mutable
    }

    let base: [NSAttributedString.Key: Any] = [.font: font, .foregroundColor: palette.body, .paragraphStyle: paragraph]
    if runs.count == 1 {
      let run = runs[0]
      if run.kind == .text && !run.bold && !run.italic && !run.strike {
        return NSAttributedString(string: run.text, attributes: base)
      }
    }

    let isBodySize = headingLevel == nil && abs(font.pointSize - theme.body.size) < 0.01
    let headingIdx = headingLevel.map { max(0, min(5, $0 - 1)) }
    let result = NSMutableAttributedString()
    for run in runs {
      var attributes = base
      var text = run.text
      var mono = false
      switch run.kind {
      case .math:
        if theme.mathRenderingEnabled {
          let attachment = FeedMathAttachment(run, font: font, ink: palette.body)
          formulas.append(attachment)
          attributes[.attachment] = attachment
          text = "\u{FFFC}"
        }
      case .text:
        if run.bold { attributes[.foregroundColor] = palette.strong }
      case .code:
        mono = true
        attributes[.foregroundColor] = palette.codeText
        attributes[.backgroundColor] = palette.codeBackground
      case .link, .image:
        links.append((run.url ?? "", run.kind == .image))
        attributes[.link] = URL(string: "goat-feed-link://\(links.count - 1)")
        attributes[.foregroundColor] = palette.link
        if run.kind == .image { text = "▧ " + (run.text.isEmpty ? (run.url ?? "") : run.text) }
        if run.kind == .link, text.count > 2, text.hasPrefix("\u{60}"), text.hasSuffix("\u{60}") {
          text = String(text.dropFirst().dropLast())
          mono = true
        }
      }

      var face = font
      if isBodySize {
        if mono {
          if run.italic {
            face = run.bold ? styles.inlineCodeBodyBoldItalicFont : styles.inlineCodeBodyItalicFont
          } else {
            face = run.bold ? styles.inlineCodeBodyBoldFont : styles.inlineCodeBodyFont
          }
        } else if run.italic {
          face = run.bold ? styles.bodyBoldItalicFont : styles.bodyItalicFont
        } else if run.bold {
          face = styles.bodyBoldFont
        }
      } else if let headingIdx {
        if mono {
          if run.italic {
            face = run.bold ? styles.headingCodeBoldItalicFonts[headingIdx] : styles.headingCodeItalicFonts[headingIdx]
          } else {
            face = run.bold ? styles.headingCodeBoldFonts[headingIdx] : styles.headingCodeFonts[headingIdx]
          }
        } else if run.italic {
          face = styles.headingItalicFonts[headingIdx]
        }
      } else {
        if mono {
          face = UIFont.monospacedSystemFont(ofSize: max(12, font.pointSize - 1.5), weight: run.bold ? .semibold : .regular)
        } else if run.bold {
          face = UIFont.systemFont(ofSize: font.pointSize, weight: .semibold)
        }
        if run.italic {
          let traits = face.fontDescriptor.symbolicTraits.union(.traitItalic)
          if let descriptor = face.fontDescriptor.withSymbolicTraits(traits) {
            face = UIFont(descriptor: descriptor, size: face.pointSize)
          } else {
            attributes[.obliqueness] = 0.2
          }
        }
      }
      if run.italic && !face.fontDescriptor.symbolicTraits.contains(.traitItalic) {
        attributes[.obliqueness] = 0.2
      }
      attributes[.font] = face
      if run.strike { attributes[.strikethroughStyle] = NSUnderlineStyle.single.rawValue }
      result.append(NSAttributedString(string: text, attributes: attributes))
    }
    return result
  }
}

/// A fenced code block: language, copy button and a horizontally scrolling body.
/// Uses manual frame layout (zero nested `UIStackView` / Auto Layout solver passes) while exposing
/// `intrinsicContentSize` so Auto Layout containers like `FeedApprovalCell` size it accurately.
final class FeedCodeBlockView: UIView {
  let languageLabel = UILabel()
  let copyButton = UIButton(type: .system)
  let scroll = UIScrollView()
  let body = UILabel()
  var onCopy: ((String) -> Void)?

  private var code = ""
  private var codeUtf8Count = 0
  private var lastLang = ""
  private var lastThemeVersion: UInt64 = .max
  private var lastPaletteCodeBg: UIColor?
  private var lastPaletteCodeText: UIColor?
  private var bodyHeight: CGFloat = 0
  private var maxLineWidth: CGFloat = 0
  private var currentLineText = ""
  private var bodyAttributed = NSMutableAttributedString()
  private var codeAttributes: [NSAttributedString.Key: Any] = [:]

  override init(frame: CGRect) {
    super.init(frame: frame)
    layer.cornerRadius = 10
    layer.borderWidth = 1
    copyButton.setImage(UIImage(systemName: "doc.on.doc"), for: .normal)
    copyButton.addAction(UIAction { [weak self] _ in self.map { $0.onCopy?($0.code) } }, for: .touchUpInside)
    body.numberOfLines = 0
    body.lineBreakMode = .byClipping
    scroll.showsHorizontalScrollIndicator = false
    scroll.alwaysBounceHorizontal = false
    scroll.addSubview(body)
    addSubview(languageLabel)
    addSubview(copyButton)
    addSubview(scroll)
  }

  @available(*, unavailable)
  required init?(coder: NSCoder) { fatalError("init(coder:) is unused") }

  private var totalHeight: CGFloat { 8 + 28 + 6 + bodyHeight + 10 }

  override var intrinsicContentSize: CGSize {
    CGSize(width: UIView.noIntrinsicMetric, height: totalHeight)
  }

  /// Manual height for the markdown view: header, the code lines and the padding.
  override func sizeThatFits(_ size: CGSize) -> CGSize {
    CGSize(width: size.width, height: totalHeight)
  }

  override func layoutSubviews() {
    super.layoutSubviews()
    let innerW = max(0, bounds.width - 24)
    let copyW: CGFloat = copyButton.isHidden ? 0 : 32
    copyButton.frame = CGRect(x: bounds.width - 12 - 32, y: 8, width: 32, height: 28)
    languageLabel.frame = CGRect(x: 12, y: 8, width: max(0, innerW - (copyW > 0 ? copyW + 6 : 0)), height: 28)
    scroll.frame = CGRect(x: 12, y: 8 + 28 + 6, width: innerW, height: bodyHeight)
    let contentW = max(innerW, ceil(maxLineWidth))
    let contentSize = CGSize(width: contentW, height: bodyHeight)
    if scroll.contentSize != contentSize {
      scroll.contentSize = contentSize
    }
    let bodyFrame = CGRect(x: 0, y: 0, width: contentW, height: bodyHeight)
    if body.frame != bodyFrame {
      body.frame = bodyFrame
    }
  }

  private static func lineCount(of text: String) -> Int {
    var count = 1
    for byte in text.utf8 where byte == 0x0A { count += 1 }
    return count
  }

  private func measureLineWidth(_ line: String) -> CGFloat {
    guard !line.isEmpty else { return 0 }
    return (line as NSString).size(withAttributes: codeAttributes).width
  }

  private func isPrefixAppend(newCode: String) -> String? {
    let oldLen = codeUtf8Count
    let newLen = newCode.utf8.count
    guard oldLen > 0, newLen > oldLen else { return nil }
    let matches = newCode.utf8.withContiguousStorageIfAvailable { newBuf -> Bool? in
      code.utf8.withContiguousStorageIfAvailable { oldBuf -> Bool in
        guard let nb = newBuf.baseAddress, let ob = oldBuf.baseAddress else { return false }
        return memcmp(nb, ob, oldLen) == 0
      }
    }
    let ok: Bool
    if let fast = matches ?? nil {
      ok = fast
    } else {
      ok = newCode.utf8.starts(with: code.utf8)
    }
    guard ok else { return nil }
    let cut = newCode.utf8.index(newCode.utf8.startIndex, offsetBy: oldLen)
    return String(newCode[cut...])
  }

  func render(lang: String, code: String, theme: FeedTheme, palette: MarkdownPalette) {
    let styleChanged = lastThemeVersion != theme.version
      || lastPaletteCodeBg !== palette.codeBackground
      || lastPaletteCodeText !== palette.codeText
    if styleChanged {
      lastThemeVersion = theme.version
      lastPaletteCodeBg = palette.codeBackground
      lastPaletteCodeText = palette.codeText
      backgroundColor = palette.codeBackground
      layer.borderColor = theme.color("borderSubtle").cgColor
      languageLabel.font = theme.font(12, .medium)
      languageLabel.textColor = theme.color("foregroundMuted")
      copyButton.tintColor = theme.color("iconSubtle")
      codeAttributes = [
        .font: theme.styles.monoFont,
        .foregroundColor: palette.codeText,
        .paragraphStyle: theme.styles.codeParagraph,
      ]
    }
    if styleChanged || lastLang != lang {
      lastLang = lang
      languageLabel.text = lang
    }

    let oldBodyHeight = bodyHeight

    // Incremental suffix append fast path during streaming: measures only newly appended line(s) with exact CoreText widths.
    if !styleChanged, let suffix = isPrefixAppend(newCode: code) {
      self.code = code
      self.codeUtf8Count = code.utf8.count
      var addedLines = 0
      let utf8 = suffix.utf8
      var segStart = utf8.startIndex
      var idx = segStart
      while idx < utf8.endIndex {
        if utf8[idx] == 0x0A {
          if segStart < idx {
            currentLineText.append(contentsOf: suffix[segStart..<idx])
          }
          maxLineWidth = max(maxLineWidth, measureLineWidth(currentLineText))
          currentLineText.removeAll(keepingCapacity: true)
          addedLines += 1
          segStart = utf8.index(after: idx)
          idx = segStart
        } else {
          idx = utf8.index(after: idx)
        }
      }
      if segStart < utf8.endIndex {
        currentLineText.append(contentsOf: suffix[segStart..<utf8.endIndex])
        maxLineWidth = max(maxLineWidth, measureLineWidth(currentLineText))
      }
      if addedLines > 0 {
        bodyHeight += CGFloat(addedLines) * theme.code.line
      }
      bodyAttributed.append(NSAttributedString(string: suffix, attributes: codeAttributes))
      body.attributedText = bodyAttributed
      if abs(bodyHeight - oldBodyHeight) > 0.5 {
        invalidateIntrinsicContentSize()
      }
      setNeedsLayout()
      return
    }

    self.code = code
    self.codeUtf8Count = code.utf8.count
    let lines = Self.lineCount(of: code)
    bodyHeight = CGFloat(max(1, lines)) * theme.code.line

    // Measure widest line accurately on UTF-8 LF boundaries (handles ASCII, CJK, emoji, and CRLF without clipping).
    maxLineWidth = 0
    currentLineText.removeAll(keepingCapacity: true)
    if !code.isEmpty {
      let utf8 = code.utf8
      var segStart = utf8.startIndex
      var idx = segStart
      while idx < utf8.endIndex {
        if utf8[idx] == 0x0A {
          let line = String(code[segStart..<idx])
          maxLineWidth = max(maxLineWidth, measureLineWidth(line))
          segStart = utf8.index(after: idx)
          idx = segStart
        } else {
          idx = utf8.index(after: idx)
        }
      }
      let lastLine = String(code[segStart..<utf8.endIndex])
      currentLineText = lastLine
      maxLineWidth = max(maxLineWidth, measureLineWidth(lastLine))
    }

    bodyAttributed = NSMutableAttributedString(string: code.isEmpty ? " " : code, attributes: codeAttributes)
    body.attributedText = bodyAttributed
    if abs(bodyHeight - oldBodyHeight) > 0.5 {
      invalidateIntrinsicContentSize()
    }
    setNeedsLayout()
  }
}

/// Renders markdown blocks with manual layout. A streaming append restyles and measures only the
/// blocks that changed; every other block keeps its view and cached height (no Auto Layout pass over
/// the whole message).
final class FeedMarkdownView: UIView {
  var boundRow: ExactRowID?
  private var stableBlocks: [MarkdownBlock] = []
  private var tailBlocks: [MarkdownBlock] = []
  var rendered: [MarkdownBlock] { stableBlocks + tailBlocks }

  private var blockViews: [UIView] = []
  private var heights: [CGFloat] = []
  private var dirty = Set<Int>()
  private var measuredWidth: CGFloat = -1
  private var renderGeneration: UInt64 = 0
  private var cachedNaturalMaxWidth: CGFloat = -1
  private var cachedNaturalGeneration: UInt64 = .max
  private var cachedNaturalWidth: CGFloat = 0

  /// Optional active cache binding so measured heights are written back on first measure for reuse.
  private var cacheBinding: (cache: FeedMarkdownRenderCache, rowId: ExactRowID, textVersion: UInt64,
                             themeVersion: UInt64, paletteKind: MarkdownPaletteKind)?

  let spacing: CGFloat = 8
  var onLink: ((FeedLinkTarget) -> Void)?
  var onCopyCode: ((String) -> Void)?
  /// Block views restyled by the last render (the harness checks streaming cost with it).
  private(set) var lastTouched = 0
  /// Block views measured by the last height pass.
  private(set) var lastMeasured = 0

  /// Full-array render entry point (kept for standalone callers and tests).
  func render(_ blocks: [MarkdownBlock], theme: FeedTheme, palette: MarkdownPalette, unchangedPrefix: Int = 0,
              force: Bool = false) {
    renderSplit(stable: [], tail: blocks, theme: theme, palette: palette, unchangedPrefix: unchangedPrefix, force: force)
  }

  /// Zero-copy split render: reads `stable` + `tail` directly without concatenating `stable + tail` on every delta.
  func renderSplit(stable: [MarkdownBlock], tail: [MarkdownBlock], theme: FeedTheme, palette: MarkdownPalette,
                   unchangedPrefix: Int = 0, force: Bool = false) {
    cacheBinding = nil
    lastTouched = 0
    let totalCount = stable.count + tail.count
    let prevTotal = stableBlocks.count + tailBlocks.count
    let skip = force ? 0 : min(unchangedPrefix, prevTotal, blockViews.count, totalCount)

    func blockAt(_ index: Int) -> MarkdownBlock {
      index < stable.count ? stable[index] : tail[index - stable.count]
    }
    func prevBlockAt(_ index: Int) -> MarkdownBlock {
      index < stableBlocks.count ? stableBlocks[index] : tailBlocks[index - stableBlocks.count]
    }

    var mutated = false
    for index in skip..<totalCount {
      let block = blockAt(index)
      if !force, index < prevTotal, index < blockViews.count, prevBlockAt(index) == block { continue }
      lastTouched += 1
      mutated = true
      let view = blockView(at: index, for: block, theme: theme)
      style(view, block: block, theme: theme, palette: palette)
      dirty.insert(index)
    }
    while blockViews.count > totalCount {
      blockViews.removeLast().removeFromSuperview()
      heights.removeLast()
      mutated = true
    }
    dirty = dirty.filter { $0 < blockViews.count }
    stableBlocks = stable
    tailBlocks = tail
    if mutated || force {
      renderGeneration &+= 1
      setNeedsLayout()
    }
  }

  /// Renders using a per-feed bounded LRU cache on cell reuse (`configure`), reusing pre-built
  /// `NSAttributedString`s and measured heights at the same width.
  func renderCached(
    rowId: ExactRowID,
    textVersion: UInt64,
    stable: [MarkdownBlock],
    tail: [MarkdownBlock],
    theme: FeedTheme,
    palette: MarkdownPalette,
    paletteKind: MarkdownPaletteKind,
    cache: FeedMarkdownRenderCache
  ) {
    lastTouched = 0
    if let entry = cache.get(rowId: rowId, textVersion: textVersion, themeVersion: theme.version, paletteKind: paletteKind) {
      let totalCount = entry.styledBlocks.count
      for (index, styled) in entry.styledBlocks.enumerated() {
        let view: UIView
        switch styled {
        case .formula(let formula):
          view = blockViewForKind(at: index, wantsCode: false, wantsRule: false, wantsFormula: true)
          (view as? FeedFormulaView)?.bind(formula, row: rowId)
        case .text(let attributed, let links, let quoted, let formulas):
          view = blockViewForKind(at: index, wantsCode: false, wantsRule: false)
          if let tv = view as? FeedTextView {
            tv.setQuoteStyle(quoted ? palette : nil)
            tv.bindFormulaText(attributed, attachments: formulas, row: rowId)
            tv.links = links
          }
        case .code(let lang, let code):
          view = blockViewForKind(at: index, wantsCode: true, wantsRule: false)
          if let cv = view as? FeedCodeBlockView {
            cv.render(lang: lang, code: code, theme: theme, palette: palette)
          }
        case .rule:
          view = blockViewForKind(at: index, wantsCode: false, wantsRule: true)
          view.backgroundColor = palette.rule
        }
        lastTouched += 1
      }
      while blockViews.count > totalCount {
        blockViews.removeLast().removeFromSuperview()
        heights.removeLast()
      }
      stableBlocks = stable
      tailBlocks = tail
      if entry.measuredWidth > 0 && entry.heights.count == totalCount {
        measuredWidth = entry.measuredWidth
        heights = entry.heights
        dirty.removeAll(keepingCapacity: true)
      } else {
        measuredWidth = -1
        dirty = Set(0..<totalCount)
      }
      renderGeneration &+= 1
      if entry.naturalMaxWidth > 0 {
        cachedNaturalMaxWidth = entry.naturalMaxWidth
        cachedNaturalWidth = entry.naturalWidth
        cachedNaturalGeneration = renderGeneration
      }
      cacheBinding = (cache, rowId, textVersion, theme.version, paletteKind)
      setNeedsLayout()
      return
    }

    // Cache miss: style blocks once and store styled output in the LRU cache.
    let totalCount = stable.count + tail.count
    var styledBlocks: [FeedMarkdownRenderCache.StyledBlock] = []
    styledBlocks.reserveCapacity(totalCount)
    for index in 0..<totalCount {
      let block = index < stable.count ? stable[index] : tail[index - stable.count]
      lastTouched += 1
      let view = blockView(at: index, for: block, theme: theme)
      let styled = styleAndCapture(view, block: block, theme: theme, palette: palette)
      styledBlocks.append(styled)
      dirty.insert(index)
    }
    while blockViews.count > totalCount {
      blockViews.removeLast().removeFromSuperview()
      heights.removeLast()
    }
    dirty = dirty.filter { $0 < blockViews.count }
    stableBlocks = stable
    tailBlocks = tail
    renderGeneration &+= 1
    cache.put(
      rowId: rowId,
      entry: FeedMarkdownRenderCache.Entry(
        textVersion: textVersion,
        themeVersion: theme.version,
        paletteKind: paletteKind,
        styledBlocks: styledBlocks,
        measuredWidth: -1,
        heights: [],
        naturalMaxWidth: -1,
        naturalWidth: 0
      )
    )
    cacheBinding = (cache, rowId, textVersion, theme.version, paletteKind)
    setNeedsLayout()
  }

  /// Total height at `width`; measures only blocks that changed since the last pass at that width.
  func height(for width: CGFloat) -> CGFloat {
    lastMeasured = 0
    if abs(width - measuredWidth) > 0.25 {
      measuredWidth = width
      dirty = Set(blockViews.indices)
    }
    if !dirty.isEmpty {
      for index in dirty {
        heights[index] = measure(blockViews[index], width: width)
        lastMeasured += 1
      }
      dirty.removeAll(keepingCapacity: true)
      if let b = cacheBinding {
        b.cache.updateMeasurements(
          rowId: b.rowId,
          textVersion: b.textVersion,
          themeVersion: b.themeVersion,
          paletteKind: b.paletteKind,
          width: width,
          heights: heights,
          naturalMaxWidth: cachedNaturalGeneration == renderGeneration ? cachedNaturalMaxWidth : nil,
          naturalWidth: cachedNaturalGeneration == renderGeneration ? cachedNaturalWidth : nil
        )
      }
    }
    guard !heights.isEmpty else { return 0 }
    var total: CGFloat = 0
    for h in heights { total += h }
    return ceil(total + spacing * CGFloat(heights.count - 1))
  }

  /// Widest line any block needs, capped at `maxWidth` (user bubbles hug short messages).
  /// Cached per `(maxWidth, renderGeneration)` so `contentHeight` and `layoutContent` never double-measure.
  func naturalWidth(maxWidth: CGFloat) -> CGFloat {
    if cachedNaturalGeneration == renderGeneration && abs(cachedNaturalMaxWidth - maxWidth) < 0.25 {
      return cachedNaturalWidth
    }
    var widest: CGFloat = 0
    for view in blockViews {
      guard let text = view as? FeedTextView, let attributed = text.attributedText else {
        cachedNaturalMaxWidth = maxWidth
        cachedNaturalWidth = maxWidth
        cachedNaturalGeneration = renderGeneration
        return maxWidth
      }
      let inset = text.textContainerInset.left + text.textContainerInset.right
      let rect = attributed.boundingRect(with: CGSize(width: maxWidth - inset, height: .greatestFiniteMagnitude),
                                         options: [.usesLineFragmentOrigin, .usesFontLeading], context: nil)
      widest = max(widest, ceil(rect.width) + inset)
    }
    let result = min(maxWidth, max(widest, 1))
    cachedNaturalMaxWidth = maxWidth
    cachedNaturalWidth = result
    cachedNaturalGeneration = renderGeneration
    return result
  }

  override func sizeThatFits(_ size: CGSize) -> CGSize { CGSize(width: size.width, height: height(for: size.width)) }

  override func layoutSubviews() {
    super.layoutSubviews()
    _ = height(for: bounds.width)
    var y: CGFloat = 0
    for (index, view) in blockViews.enumerated() {
      let frame = CGRect(x: 0, y: y, width: bounds.width, height: heights[index])
      if view.frame != frame {
        view.frame = frame
      }
      y += heights[index] + spacing
    }
  }

  private func measure(_ view: UIView, width: CGFloat) -> CGFloat {
    ceil(view.sizeThatFits(CGSize(width: width, height: .greatestFiniteMagnitude)).height)
  }

  private func blockView(at index: Int, for block: MarkdownBlock, theme: FeedTheme) -> UIView {
    switch block {
    case .paragraph(let runs) where theme.mathRenderingEnabled && runs.count == 1 && runs[0].displayFormula:
      return blockViewForKind(at: index, wantsCode: false, wantsRule: false, wantsFormula: true)
    case .code: return blockViewForKind(at: index, wantsCode: true, wantsRule: false)
    case .rule: return blockViewForKind(at: index, wantsCode: false, wantsRule: true)
    default: return blockViewForKind(at: index, wantsCode: false, wantsRule: false)
    }
  }

  private func blockViewForKind(at index: Int, wantsCode: Bool, wantsRule: Bool, wantsFormula: Bool = false) -> UIView {
    if index < blockViews.count {
      let existing = blockViews[index]
      let fits = wantsFormula ? existing is FeedFormulaView : wantsCode ? existing is FeedCodeBlockView : wantsRule ? existing is FeedRuleView : existing is FeedTextView
      if fits { return existing }
      existing.removeFromSuperview()
    }
    let view: UIView
    if wantsFormula {
      view = FeedFormulaView()
    } else if wantsCode {
      let code = FeedCodeBlockView()
      code.onCopy = { [weak self] text in self?.onCopyCode?(text) }
      view = code
    } else if wantsRule {
      view = FeedRuleView()
    } else {
      let text = FeedTextView()
      text.onLink = { [weak self] target in self?.onLink?(target) }
      view = text
    }
    addSubview(view)
    if index < blockViews.count {
      blockViews[index] = view
    } else {
      blockViews.append(view)
      heights.append(0)
    }
    return view
  }

  private func style(_ view: UIView, block: MarkdownBlock, theme: FeedTheme, palette: MarkdownPalette) {
    _ = styleAndCapture(view, block: block, theme: theme, palette: palette)
  }

  private func styleAndCapture(_ view: UIView, block: MarkdownBlock, theme: FeedTheme, palette: MarkdownPalette) -> FeedMarkdownRenderCache.StyledBlock {
    if let code = view as? FeedCodeBlockView, case .code(let lang, let text, _) = block {
      code.render(lang: lang, code: text, theme: theme, palette: palette)
      return .code(lang: lang, code: text)
    }
    if let rule = view as? FeedRuleView {
      rule.backgroundColor = palette.rule
      return .rule
    }
    if let display = view as? FeedFormulaView, case .paragraph(let runs) = block {
      let formula = FeedMathAttachment(runs[0], font: theme.styles.bodyFont, ink: palette.body, standalone: true)
      display.bind(formula, row: boundRow)
      return .formula(formula)
    }
    guard let text = view as? FeedTextView else { return .rule }
    var formulas: [FeedMathAttachment] = []
    var links: [(url: String, image: Bool)] = []
    var isQuoted = false
    text.setQuoteStyle(nil)
    let attributed: NSAttributedString
    switch block {
    case .paragraph(let runs):
      attributed = FeedAttributed.runs(runs, font: theme.styles.bodyFont, line: theme.body.line,
                                       palette: palette, theme: theme, links: &links,
                                       paragraphStyle: theme.styles.bodyProseParagraph, formulas: &formulas)
    case .heading(let level, let runs):
      let idx = max(0, min(5, level - 1))
      attributed = FeedAttributed.runs(runs, font: theme.styles.headingFonts[idx], line: ceil(theme.headings[idx] * 1.3),
                                       palette: palette, theme: theme, links: &links,
                                       paragraphStyle: theme.styles.headingProseParagraphs[idx],
                                       headingLevel: level, formulas: &formulas)
    case .quote(let runs):
      isQuoted = true
      text.setQuoteStyle(palette)
      attributed = FeedAttributed.runs(runs, font: theme.styles.bodyFont, line: theme.body.line,
                                       palette: palette, theme: theme, links: &links,
                                       paragraphStyle: theme.styles.bodyProseParagraph, formulas: &formulas)
    case .list(let ordered, let start, let items):
      let result = NSMutableAttributedString()
      let paragraph = theme.styles.listParagraph(ordered: ordered, start: start, count: items.count)
      let markerAttrs: [NSAttributedString.Key: Any] = [
        .font: theme.styles.bodyFont,
        .foregroundColor: palette.body,
        .paragraphStyle: paragraph,
      ]
      for (index, item) in items.enumerated() {
        let marker = ordered ? "\(start + index).\t" : "•\t"
        result.append(NSAttributedString(string: marker, attributes: markerAttrs))
        result.append(FeedAttributed.runs(item, font: theme.styles.bodyFont, line: theme.body.line,
                                          palette: palette, theme: theme, links: &links,
                                          paragraphStyle: paragraph, formulas: &formulas))
        if index < items.count - 1 {
          result.append(NSAttributedString(string: "\n", attributes: markerAttrs))
        }
      }
      attributed = result
    case .code, .rule:
      attributed = NSAttributedString()
    }
    text.bindFormulaText(attributed, attachments: formulas, row: boundRow)
    text.links = links
    return .text(attributed: attributed, links: links, quoted: isQuoted, formulas: formulas)
  }
}

final class FeedRuleView: UIView {
  override var intrinsicContentSize: CGSize { CGSize(width: UIView.noIntrinsicMetric, height: 1) }
  override func sizeThatFits(_ size: CGSize) -> CGSize { CGSize(width: size.width, height: 1) }
}
#endif
