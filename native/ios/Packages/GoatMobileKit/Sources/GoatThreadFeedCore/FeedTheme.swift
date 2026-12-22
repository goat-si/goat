#if canImport(UIKit)
import UIKit

/// Thread-safe monotonic version generator for decoded themes so caches key cleanly on `FeedTheme.version`.
private enum FeedThemeVersionCounter {
  private static let lock = NSLock()
  private static var current: UInt64 = 0

  static func next() -> UInt64 {
    lock.lock()
    current &+= 1
    let value = current
    lock.unlock()
    return value
  }
}

/// Pre-resolved immutable typography, paragraph styles, and palettes for one `FeedTheme` so hot scroll
/// and streaming paths avoid per-run `UIFont` / `UIFontDescriptor` / `NSMutableParagraphStyle` allocations.
final class FeedThemeStyles: @unchecked Sendable {
  let bodyFont: UIFont
  let bodyBoldFont: UIFont
  let bodyItalicFont: UIFont
  let bodyBoldItalicFont: UIFont
  let smallFont: UIFont
  let smallMediumFont: UIFont
  let smallSemiboldFont: UIFont
  let metaFont: UIFont
  let monoFont: UIFont
  let monoSmallFont: UIFont
  let monoSmallMediumFont: UIFont
  let inlineCodeBodyFont: UIFont
  let inlineCodeBodyBoldFont: UIFont
  let inlineCodeBodyItalicFont: UIFont
  let inlineCodeBodyBoldItalicFont: UIFont
  let headingFonts: [UIFont]
  let headingItalicFonts: [UIFont]
  let headingCodeFonts: [UIFont]
  let headingCodeBoldFonts: [UIFont]
  let headingCodeItalicFonts: [UIFont]
  let headingCodeBoldItalicFonts: [UIFont]

  /// Prose styles include `.hangulWordPriority`; code/tool styles keep default line breaking.
  let bodyProseParagraph: NSParagraphStyle
  let headingProseParagraphs: [NSParagraphStyle]
  /// Ordered-list styles by marker digit count (index 0 is one digit), so a long list costs no measuring per render.
  private let orderedListParagraphs: [NSParagraphStyle]
  private let bulletListParagraph: NSParagraphStyle
  let codeParagraph: NSParagraphStyle
  let toolOutputAttributes: [NSAttributedString.Key: Any]
  let codeBlockAttributes: [NSAttributedString.Key: Any]

  let assistantPalette: MarkdownPalette
  let userPalette: MarkdownPalette
  let mutedPalette: MarkdownPalette

  init(
    colors: [String: UIColor],
    body: (size: CGFloat, line: CGFloat),
    small: (size: CGFloat, line: CGFloat),
    headings: [CGFloat],
    code: (size: CGFloat, line: CGFloat)
  ) {
    func color(_ role: String) -> UIColor { colors[role] ?? .label }
    func italicize(_ base: UIFont) -> UIFont {
      let traits = base.fontDescriptor.symbolicTraits.union(.traitItalic)
      if let descriptor = base.fontDescriptor.withSymbolicTraits(traits) {
        return UIFont(descriptor: descriptor, size: base.pointSize)
      }
      return base
    }
    func makeProseParagraph(_ line: CGFloat) -> NSParagraphStyle {
      let style = NSMutableParagraphStyle()
      style.minimumLineHeight = line
      style.maximumLineHeight = line
      style.alignment = .natural
      style.lineBreakStrategy.insert(.hangulWordPriority)
      return style.copy() as! NSParagraphStyle
    }

    let bodyRegular = UIFont.systemFont(ofSize: body.size, weight: .regular)
    let bodySemi = UIFont.systemFont(ofSize: body.size, weight: .semibold)
    bodyFont = bodyRegular
    bodyBoldFont = bodySemi
    bodyItalicFont = italicize(bodyRegular)
    bodyBoldItalicFont = italicize(bodySemi)

    smallFont = UIFont.systemFont(ofSize: small.size, weight: .regular)
    smallMediumFont = UIFont.systemFont(ofSize: small.size, weight: .medium)
    smallSemiboldFont = UIFont.systemFont(ofSize: small.size, weight: .semibold)
    metaFont = UIFont.systemFont(ofSize: small.size - 2, weight: .medium)

    monoFont = UIFont.monospacedSystemFont(ofSize: code.size, weight: .regular)
    monoSmallFont = UIFont.monospacedSystemFont(ofSize: small.size, weight: .regular)
    monoSmallMediumFont = UIFont.monospacedSystemFont(ofSize: small.size, weight: .medium)

    let inlineCodeSize = max(12, body.size - 1.5)
    let inlineMono = UIFont.monospacedSystemFont(ofSize: inlineCodeSize, weight: .regular)
    let inlineMonoBold = UIFont.monospacedSystemFont(ofSize: inlineCodeSize, weight: .semibold)
    inlineCodeBodyFont = inlineMono
    inlineCodeBodyBoldFont = inlineMonoBold
    inlineCodeBodyItalicFont = italicize(inlineMono)
    inlineCodeBodyBoldItalicFont = italicize(inlineMonoBold)

    headingFonts = headings.map { UIFont.systemFont(ofSize: $0, weight: .semibold) }
    headingItalicFonts = headingFonts.map(italicize)
    headingCodeFonts = headings.map { UIFont.monospacedSystemFont(ofSize: max(12, $0 - 1.5), weight: .regular) }
    headingCodeBoldFonts = headings.map { UIFont.monospacedSystemFont(ofSize: max(12, $0 - 1.5), weight: .semibold) }
    headingCodeItalicFonts = headingCodeFonts.map(italicize)
    headingCodeBoldItalicFonts = headingCodeBoldFonts.map(italicize)

    bodyProseParagraph = makeProseParagraph(body.line)
    headingProseParagraphs = headings.map { makeProseParagraph(ceil($0 * 1.3)) }

    func width(_ text: String) -> CGFloat { (text as NSString).size(withAttributes: [.font: bodyRegular]).width }
    func makeListParagraph(markerWidth: CGFloat) -> NSParagraphStyle {
      // 22pt is the column short lists have always used; wider markers push it out.
      let column = max(22, ceil(markerWidth + body.size * 0.375))
      let style = NSMutableParagraphStyle()
      style.minimumLineHeight = body.line
      style.maximumLineHeight = body.line
      style.headIndent = column
      style.tabStops = [NSTextTab(textAlignment: .left, location: column)]
      // With no interval, a tab past the last stop ends layout and drops the rest of the list.
      style.defaultTabInterval = column
      style.paragraphSpacing = 4
      style.lineBreakStrategy.insert(.hangulWordPriority)
      return style.copy() as! NSParagraphStyle
    }
    let digitWidth = (0...9).map { width(String($0)) }.max() ?? 0
    let dotWidth = width(".")
    // The parser reads at most nine digits, and counting on from there can add one.
    orderedListParagraphs = (1...10).map { makeListParagraph(markerWidth: CGFloat($0) * digitWidth + dotWidth) }
    bulletListParagraph = makeListParagraph(markerWidth: width("•"))

    let rawCodeStyle = NSMutableParagraphStyle()
    rawCodeStyle.minimumLineHeight = code.line
    rawCodeStyle.maximumLineHeight = code.line
    rawCodeStyle.alignment = .natural
    codeParagraph = rawCodeStyle.copy() as! NSParagraphStyle

    let assistant = MarkdownPalette(
      body: color("mdBody"), strong: color("mdStrong"), link: color("mdLink"),
      codeText: color("mdCodeText"), codeBackground: color("mdCodeBg"),
      quoteBackground: color("mdBlockquoteBg"), quoteBorder: color("mdBlockquoteBorder"),
      rule: color("mdHr")
    )
    assistantPalette = assistant

    var user = assistant
    user.body = color("userBubbleForeground")
    user.strong = color("userBubbleForeground")
    user.codeText = color("userBubbleForegroundMuted")
    userPalette = user

    var muted = assistant
    muted.body = color("foregroundMuted")
    muted.strong = color("foregroundSecondary")
    mutedPalette = muted

    let codeAttrs: [NSAttributedString.Key: Any] = [
      .font: monoFont,
      .foregroundColor: color("mdCodeText"),
      .paragraphStyle: codeParagraph,
    ]
    toolOutputAttributes = codeAttrs
    codeBlockAttributes = codeAttrs
  }

  /// One style for a whole list, so every item aligns with the one that has the widest marker.
  func listParagraph(ordered: Bool, start: Int, count: Int) -> NSParagraphStyle {
    guard ordered else { return bulletListParagraph }
    let digits = String(start + max(0, count - 1)).count
    return orderedListParagraphs[min(digits, orderedListParagraphs.count) - 1]
  }
}

/// Colors and type sizes from the React Native theme payload (`src/theme.ts`). Only sRGB hex and
/// `rgb()` / `rgba()` strings are accepted, the same as the TS `parseFeedColor`.
struct FeedTheme {
  let version: UInt64
  var dark: Bool
  var colors: [String: UIColor]
  var body: (size: CGFloat, line: CGFloat)
  var small: (size: CGFloat, line: CGFloat)
  var headings: [CGFloat]
  var code: (size: CGFloat, line: CGFloat)
  var mathRenderingEnabled = true
  let styles: FeedThemeStyles

  init(
    version: UInt64 = FeedThemeVersionCounter.next(),
    dark: Bool,
    colors: [String: UIColor],
    body: (size: CGFloat, line: CGFloat),
    small: (size: CGFloat, line: CGFloat),
    headings: [CGFloat],
    code: (size: CGFloat, line: CGFloat)
  ) {
    self.version = version
    self.dark = dark
    self.colors = colors
    self.body = body
    self.small = small
    self.headings = headings
    self.code = code
    self.styles = FeedThemeStyles(colors: colors, body: body, small: small, headings: headings, code: code)
  }

  static func parseColor(_ value: String) -> UIColor? {
    let trimmed = value.trimmingCharacters(in: .whitespaces)
    if trimmed.hasPrefix("#") {
      let hex = trimmed.dropFirst()
      guard hex.count == 6 || hex.count == 8, let raw = UInt64(hex, radix: 16) else { return nil }
      let value = hex.count == 6 ? (raw << 8) | 0xFF : raw
      return UIColor(red: CGFloat((value >> 24) & 0xFF) / 255, green: CGFloat((value >> 16) & 0xFF) / 255,
                     blue: CGFloat((value >> 8) & 0xFF) / 255, alpha: CGFloat(value & 0xFF) / 255)
    }
    let lower = trimmed.lowercased()
    guard lower.hasPrefix("rgb"), let open = lower.firstIndex(of: "("), lower.hasSuffix(")") else { return nil }
    let parts = lower[lower.index(after: open)..<lower.index(before: lower.endIndex)]
      .split(separator: ",").map { $0.trimmingCharacters(in: .whitespaces) }
    guard parts.count == 3 || parts.count == 4 else { return nil }
    let channels = parts.prefix(3).compactMap { Int($0) }
    guard channels.count == 3, channels.allSatisfy({ (0...255).contains($0) }) else { return nil }
    let alpha = parts.count == 4 ? Double(parts[3]) : 1
    guard let alpha, (0...1).contains(alpha) else { return nil }
    return UIColor(red: CGFloat(channels[0]) / 255, green: CGFloat(channels[1]) / 255,
                   blue: CGFloat(channels[2]) / 255, alpha: CGFloat(alpha))
  }

  /// Nil when any color or size is missing or malformed: the view keeps its previous theme.
  static func decode(_ json: String) -> FeedTheme? {
    guard let root = JSONValue.parse(Data(json.utf8)), let rawColors = root["colors"]?.object,
          let typography = root["typography"] else { return nil }
    var colors: [String: UIColor] = [:]
    colors.reserveCapacity(rawColors.count)
    for (role, value) in rawColors {
      guard let string = value.string, let color = parseColor(string) else { return nil }
      colors[role] = color
    }
    for role in requiredRoles where colors[role] == nil { return nil }
    func style(_ key: String) -> (CGFloat, CGFloat)? {
      guard let size = typography[key]?["fontSize"]?.number, let line = typography[key]?["lineHeight"]?.number,
            size > 0, line > 0 else { return nil }
      return (CGFloat(size), CGFloat(line))
    }
    guard let body = style("body"), let small = style("small"), let code = style("code"),
          let headings = typography["headings"]?.array?.compactMap(\.number), headings.count == 6 else { return nil }
    var theme = FeedTheme(dark: root["scheme"]?.string == "dark", colors: colors, body: body, small: small,
                     headings: headings.map { CGFloat($0) }, code: code)
    theme.mathRenderingEnabled = root["mathRenderingEnabled"]?.bool != false
    return theme
  }

  static let requiredRoles = [
    "canvas", "foreground", "foregroundSecondary", "foregroundMuted", "iconSubtle", "border", "borderSubtle",
    "separator", "card", "userBubble", "userBubbleForeground", "userBubbleForegroundMuted", "mdBody", "mdStrong",
    "mdLink", "mdBlockquoteBorder", "mdBlockquoteBg", "mdCodeBg", "mdCodeText", "mdHr", "danger", "warning",
    "attentionSurface", "statusRunning", "statusDone", "statusFailed",
  ]

  func color(_ role: String) -> UIColor { colors[role] ?? .label }

  /// Weights stop at semibold (DESIGN.md: 400 / 500 / 600 only).
  func font(_ size: CGFloat, _ weight: UIFont.Weight = .regular) -> UIFont { .systemFont(ofSize: size, weight: weight) }
  func mono(_ size: CGFloat? = nil, _ weight: UIFont.Weight = .regular) -> UIFont {
    if size == nil && weight == .regular { return styles.monoFont }
    return .monospacedSystemFont(ofSize: size ?? code.size, weight: weight)
  }

  /// Always returns a fresh mutable copy so callers cannot mutate shared paragraph styles across prose/code.
  func paragraph(_ line: CGFloat, alignment: NSTextAlignment = .natural) -> NSMutableParagraphStyle {
    let style = NSMutableParagraphStyle()
    style.minimumLineHeight = line
    style.maximumLineHeight = line
    style.alignment = alignment
    return style
  }

  func statusColor(_ status: String?) -> UIColor {
    switch status {
    case "running": return color("statusRunning")
    case "done": return color("statusDone")
    case "failed": return color("statusFailed")
    default: return color("warning")
    }
  }

  /// Neutral fallback used until React Native sends the real theme (matches the shipped dark values).
  static let fallback = FeedTheme(
    version: 0,
    dark: true,
    colors: [:],
    body: (16, 23), small: (14, 19), headings: [21, 19, 17, 15, 15, 15], code: (13, 19))
}
#endif
