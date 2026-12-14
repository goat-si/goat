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

  static func assistant(_ theme: FeedTheme) -> MarkdownPalette {
    MarkdownPalette(body: theme.color("mdBody"), strong: theme.color("mdStrong"), link: theme.color("mdLink"),
                    codeText: theme.color("mdCodeText"), codeBackground: theme.color("mdCodeBg"),
                    quoteBackground: theme.color("mdBlockquoteBg"), quoteBorder: theme.color("mdBlockquoteBorder"),
                    rule: theme.color("mdHr"))
  }

  static func user(_ theme: FeedTheme) -> MarkdownPalette {
    var palette = assistant(theme)
    palette.body = theme.color("userBubbleForeground")
    palette.strong = theme.color("userBubbleForeground")
    palette.codeText = theme.color("userBubbleForegroundMuted")
    return palette
  }

  static func muted(_ theme: FeedTheme) -> MarkdownPalette {
    var palette = assistant(theme)
    palette.body = theme.color("foregroundMuted")
    palette.strong = theme.color("foregroundSecondary")
    return palette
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

  override func drawText(in rect: CGRect) { super.drawText(in: rect.inset(by: textContainerInset)) }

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
                   links: inout [(url: String, image: Bool)]) -> NSAttributedString {
    let result = NSMutableAttributedString()
    let paragraph = theme.paragraph(line)
    // Prefer Korean word boundaries in prose. The code-block view uses its own style.
    paragraph.lineBreakStrategy.insert(.hangulWordPriority)
    let base: [NSAttributedString.Key: Any] = [.font: font, .foregroundColor: palette.body, .paragraphStyle: paragraph]
    for run in runs {
      var attributes = base
      var text = run.text
      var mono = false
      switch run.kind {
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
      attributes[.font] = face
      if run.strike { attributes[.strikethroughStyle] = NSUnderlineStyle.single.rawValue }
      result.append(NSAttributedString(string: text, attributes: attributes))
    }
    return result
  }
}

/// A fenced code block: language, copy button and a horizontally scrolling body.
final class FeedCodeBlockView: UIView {
  let languageLabel = UILabel()
  let copyButton = UIButton(type: .system)
  let scroll = UIScrollView()
  let body = UILabel()
  var onCopy: ((String) -> Void)?
  private var code = ""

  override init(frame: CGRect) {
    super.init(frame: frame)
    layer.cornerRadius = 10
    layer.borderWidth = 1
    let header = UIStackView(arrangedSubviews: [languageLabel, UIView(), copyButton])
    header.axis = .horizontal
    header.alignment = .center
    copyButton.setImage(UIImage(systemName: "doc.on.doc"), for: .normal)
    copyButton.addAction(UIAction { [weak self] _ in self.map { $0.onCopy?($0.code) } }, for: .touchUpInside)
    body.numberOfLines = 0
    scroll.showsHorizontalScrollIndicator = false
    scroll.alwaysBounceHorizontal = false
    scroll.addSubview(body)
    body.translatesAutoresizingMaskIntoConstraints = false
    let column = UIStackView(arrangedSubviews: [header, scroll])
    column.axis = .vertical
    column.spacing = 6
    addSubview(column)
    column.translatesAutoresizingMaskIntoConstraints = false
    NSLayoutConstraint.activate([
      column.topAnchor.constraint(equalTo: topAnchor, constant: 8),
      column.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 12),
      column.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -12),
      column.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -10),
      body.topAnchor.constraint(equalTo: scroll.contentLayoutGuide.topAnchor),
      body.leadingAnchor.constraint(equalTo: scroll.contentLayoutGuide.leadingAnchor),
      body.trailingAnchor.constraint(equalTo: scroll.contentLayoutGuide.trailingAnchor),
      body.bottomAnchor.constraint(equalTo: scroll.contentLayoutGuide.bottomAnchor),
      body.heightAnchor.constraint(equalTo: scroll.frameLayoutGuide.heightAnchor),
      body.widthAnchor.constraint(greaterThanOrEqualTo: scroll.frameLayoutGuide.widthAnchor),
      copyButton.widthAnchor.constraint(equalToConstant: 32),
      copyButton.heightAnchor.constraint(equalToConstant: 28),
    ])
  }

  @available(*, unavailable)
  required init?(coder: NSCoder) { fatalError("init(coder:) is unused") }

  private var bodyHeight: CGFloat = 0

  /// Manual height for the markdown view: header, the code lines and the padding.
  override func sizeThatFits(_ size: CGSize) -> CGSize {
    CGSize(width: size.width, height: 8 + 28 + 6 + bodyHeight + 10)
  }

  func render(lang: String, code: String, theme: FeedTheme, palette: MarkdownPalette) {
    self.code = code
    bodyHeight = CGFloat(max(1, code.split(separator: "\n", omittingEmptySubsequences: false).count)) * theme.code.line
    backgroundColor = palette.codeBackground
    layer.borderColor = theme.color("borderSubtle").cgColor
    languageLabel.text = lang
    languageLabel.font = theme.font(12, .medium)
    languageLabel.textColor = theme.color("foregroundMuted")
    copyButton.tintColor = theme.color("iconSubtle")
    body.attributedText = NSAttributedString(string: code.isEmpty ? " " : code, attributes: [
      .font: theme.mono(), .foregroundColor: palette.codeText, .paragraphStyle: theme.paragraph(theme.code.line),
    ])
  }
}

/// Renders markdown blocks with manual layout. A streaming append restyles and measures only the
/// blocks that changed; every other block keeps its view and cached height (no Auto Layout pass over
/// the whole message).
final class FeedMarkdownView: UIView {
  private(set) var rendered: [MarkdownBlock] = []
  private var blockViews: [UIView] = []
  private var heights: [CGFloat] = []
  private var dirty = Set<Int>()
  private var measuredWidth: CGFloat = -1
  let spacing: CGFloat = 8
  var onLink: ((FeedLinkTarget) -> Void)?
  var onCopyCode: ((String) -> Void)?
  /// Block views restyled by the last render (the harness checks streaming cost with it).
  private(set) var lastTouched = 0
  /// Block views measured by the last height pass.
  private(set) var lastMeasured = 0

  /// `unchangedPrefix`: leading blocks the caller knows equal the previous render (same row, streaming);
  /// they are skipped without comparing.
  func render(_ blocks: [MarkdownBlock], theme: FeedTheme, palette: MarkdownPalette, unchangedPrefix: Int = 0,
              force: Bool = false) {
    lastTouched = 0
    let skip = force ? 0 : min(unchangedPrefix, rendered.count, blockViews.count, blocks.count)
    for index in skip..<blocks.count {
      let block = blocks[index]
      if !force, index < rendered.count, index < blockViews.count, rendered[index] == block { continue }
      lastTouched += 1
      let view = blockView(at: index, for: block)
      style(view, block: block, theme: theme, palette: palette)
      dirty.insert(index)
    }
    while blockViews.count > blocks.count {
      blockViews.removeLast().removeFromSuperview()
      heights.removeLast()
    }
    dirty = dirty.filter { $0 < blockViews.count }
    rendered = blocks
    setNeedsLayout()
  }

  /// Total height at `width`; measures only blocks that changed since the last pass at that width.
  func height(for width: CGFloat) -> CGFloat {
    lastMeasured = 0
    if width != measuredWidth {
      measuredWidth = width
      dirty = Set(blockViews.indices)
    }
    for index in dirty {
      heights[index] = measure(blockViews[index], width: width)
      lastMeasured += 1
    }
    dirty.removeAll()
    guard !heights.isEmpty else { return 0 }
    return ceil(heights.reduce(0, +) + spacing * CGFloat(heights.count - 1))
  }

  /// Widest line any block needs, capped at `maxWidth` (user bubbles hug short messages).
  func naturalWidth(maxWidth: CGFloat) -> CGFloat {
    var widest: CGFloat = 0
    for view in blockViews {
      guard let text = view as? FeedTextView, let attributed = text.attributedText else { return maxWidth }
      let inset = text.textContainerInset.left + text.textContainerInset.right
      let rect = attributed.boundingRect(with: CGSize(width: maxWidth - inset, height: .greatestFiniteMagnitude),
                                         options: [.usesLineFragmentOrigin, .usesFontLeading], context: nil)
      widest = max(widest, ceil(rect.width) + inset)
    }
    return min(maxWidth, max(widest, 1))
  }

  override func sizeThatFits(_ size: CGSize) -> CGSize { CGSize(width: size.width, height: height(for: size.width)) }

  override func layoutSubviews() {
    super.layoutSubviews()
    _ = height(for: bounds.width)
    var y: CGFloat = 0
    for (index, view) in blockViews.enumerated() {
      view.frame = CGRect(x: 0, y: y, width: bounds.width, height: heights[index])
      y += heights[index] + spacing
    }
  }

  private func measure(_ view: UIView, width: CGFloat) -> CGFloat {
    ceil(view.sizeThatFits(CGSize(width: width, height: .greatestFiniteMagnitude)).height)
  }

  private func blockView(at index: Int, for block: MarkdownBlock) -> UIView {
    let wantsCode: Bool
    let wantsRule: Bool
    switch block {
    case .code: wantsCode = true; wantsRule = false
    case .rule: wantsCode = false; wantsRule = true
    default: wantsCode = false; wantsRule = false
    }
    if index < blockViews.count {
      let existing = blockViews[index]
      let fits = wantsCode ? existing is FeedCodeBlockView : wantsRule ? existing is FeedRuleView : existing is FeedTextView
      if fits { return existing }
      existing.removeFromSuperview()
    }
    let view: UIView
    if wantsCode {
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
    if let code = view as? FeedCodeBlockView, case .code(let lang, let text, _) = block {
      code.render(lang: lang, code: text, theme: theme, palette: palette)
      return
    }
    if let rule = view as? FeedRuleView { rule.backgroundColor = palette.rule; return }
    guard let text = view as? FeedTextView else { return }
    var links: [(url: String, image: Bool)] = []
    text.setQuoteStyle(nil)
    switch block {
    case .paragraph(let runs):
      text.attributedText = FeedAttributed.runs(runs, font: theme.font(theme.body.size), line: theme.body.line,
                                                palette: palette, theme: theme, links: &links)
    case .heading(let level, let runs):
      let size = theme.headings[max(0, min(5, level - 1))]
      text.attributedText = FeedAttributed.runs(runs, font: theme.font(size, .semibold), line: ceil(size * 1.3),
                                                palette: palette, theme: theme, links: &links)
    case .quote(let runs):
      text.setQuoteStyle(palette)
      text.attributedText = FeedAttributed.runs(runs, font: theme.font(theme.body.size), line: theme.body.line,
                                                palette: palette, theme: theme, links: &links)
    case .list(let ordered, let start, let items):
      let result = NSMutableAttributedString()
      for (index, item) in items.enumerated() {
        let marker = ordered ? "\(start + index).\t" : "•\t"
        let line = NSMutableAttributedString(string: marker, attributes: [
          .font: theme.font(theme.body.size), .foregroundColor: palette.body,
        ])
        line.append(FeedAttributed.runs(item, font: theme.font(theme.body.size), line: theme.body.line,
                                        palette: palette, theme: theme, links: &links))
        if index < items.count - 1 { line.append(NSAttributedString(string: "\n")) }
        let style = NSMutableParagraphStyle()
        style.minimumLineHeight = theme.body.line
        style.maximumLineHeight = theme.body.line
        style.headIndent = 22
        style.tabStops = [NSTextTab(textAlignment: .left, location: 22)]
        style.paragraphSpacing = 4
        line.addAttribute(.paragraphStyle, value: style, range: NSRange(location: 0, length: line.length))
        result.append(line)
      }
      text.attributedText = result
    case .code, .rule:
      break
    }
    text.links = links
  }
}

final class FeedRuleView: UIView {
  override var intrinsicContentSize: CGSize { CGSize(width: UIView.noIntrinsicMetric, height: 1) }
  override func sizeThatFits(_ size: CGSize) -> CGSize { CGSize(width: size.width, height: 1) }
}
