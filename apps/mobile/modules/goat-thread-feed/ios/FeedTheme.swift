import UIKit

/// Colors and type sizes from the React Native theme payload (`src/theme.ts`). Only sRGB hex and
/// `rgb()` / `rgba()` strings are accepted, the same as the TS `parseFeedColor`.
struct FeedTheme {
  var dark: Bool
  var colors: [String: UIColor]
  var body: (size: CGFloat, line: CGFloat)
  var small: (size: CGFloat, line: CGFloat)
  var headings: [CGFloat]
  var code: (size: CGFloat, line: CGFloat)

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
    return FeedTheme(dark: root["scheme"]?.string == "dark", colors: colors, body: body, small: small,
                     headings: headings.map { CGFloat($0) }, code: code)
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
    .monospacedSystemFont(ofSize: size ?? code.size, weight: weight)
  }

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
    dark: true,
    colors: [:],
    body: (16, 23), small: (14, 19), headings: [21, 19, 17, 15, 15, 15], code: (13, 19))
}
