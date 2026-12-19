#if canImport(UIKit)
import UIKit

// The model React Native sends (modules/goat-bot-roster/src/contract.ts), decoded once per change.

struct RosterPathModel: Decodable, Equatable {
  let d: String
  let fill: String?
  let stroke: String?
  let strokeWidth: Double?
  let round: Bool?
  let transform: [Double]?
}

struct RosterArtModel: Decodable, Equatable {
  let viewBox: [Double]
  let scale: Double
  let paths: [RosterPathModel]
}

struct RosterFrameModel: Decodable, Equatable {
  let radius: Double
  let fill: String?
  let inset: String?
  let ring: String?
}

enum RosterContentModel: Decodable, Equatable {
  case art(RosterArtModel)
  case picture(text: String, fontSize: Double, color: String, opacity: Double)

  private enum Keys: String, CodingKey { case kind, art, text, fontSize, color, opacity }

  init(from decoder: Decoder) throws {
    let container = try decoder.container(keyedBy: Keys.self)
    switch try container.decode(String.self, forKey: .kind) {
    case "art":
      self = .art(try container.decode(RosterArtModel.self, forKey: .art))
    case "picture":
      self = .picture(
        text: try container.decode(String.self, forKey: .text),
        fontSize: try container.decode(Double.self, forKey: .fontSize),
        color: try container.decode(String.self, forKey: .color),
        opacity: try container.decode(Double.self, forKey: .opacity)
      )
    case let other:
      throw DecodingError.dataCorruptedError(forKey: .kind, in: container, debugDescription: "content kind \(other)")
    }
  }
}

struct RosterPhotoModel: Decodable, Equatable {
  let uri: String
  let frame: RosterFrameModel
}

struct RosterAvatarModel: Decodable, Equatable {
  let size: Double
  let frame: RosterFrameModel
  let content: RosterContentModel
  let photo: RosterPhotoModel?
}

struct RosterPinModel: Decodable, Equatable {
  let label: String
  let enabled: Bool
}

struct RosterUnpinModel: Decodable, Equatable {
  let label: String
  let text: String
}

struct RosterRowModel: Decodable, Equatable {
  let id: String
  let section: String
  let name: String
  let subtitle: String
  let showSubtitle: Bool
  let status: String
  let label: String
  let needsYouDot: Bool
  let avatar: RosterAvatarModel
  let pin: RosterPinModel?
  let unpin: RosterUnpinModel?
}

struct RosterThemeModel: Decodable, Equatable {
  let screen: String
  let groupedCard: String
  let foreground: String
  let foregroundMuted: String
  let border: String
  let rowHover: String
  let attention: String
  let statusOnline: String
  let icon: String
  let iconMuted: String
}

struct RosterMoreModel: Decodable, Equatable {
  let label: String
}

struct RosterModelData: Decodable, Equatable {
  let epoch: String
  let populated: Bool
  let source: String
  let fontScale: Double
  let theme: RosterThemeModel
  let pinIcon: [String]
  let listHeader: String?
  let more: RosterMoreModel?
  let rows: [RosterRowModel]
}

/// Colours and parsed paths the view draws with, checked when the model arrives.
struct RosterPalette {
  let screen: UIColor
  let groupedCard: UIColor
  let foreground: UIColor
  let foregroundMuted: UIColor
  let border: UIColor
  let rowHover: UIColor
  let attention: UIColor
  let statusOnline: UIColor
  let icon: UIColor
  let iconMuted: UIColor
}

enum RosterModelError: Error, Equatable {
  case decode
  case color(String)
  case path(String)
  case section(String)
  case duplicateRow
}

extension RosterModelData {
  static func decode(_ json: String) throws -> RosterModelData {
    guard let data = json.data(using: .utf8) else { throw RosterModelError.decode }
    do {
      return try JSONDecoder().decode(RosterModelData.self, from: data)
    } catch {
      throw RosterModelError.decode
    }
  }

  /// Every colour parses, every path parses, sections and ids are sound; the view draws nothing else.
  func validate() throws -> RosterPalette {
    func color(_ value: String, _ role: String) throws -> UIColor {
      guard let parsed = RosterColor.parse(value) else { throw RosterModelError.color(role) }
      return parsed
    }
    func optionalColor(_ value: String?, _ role: String) throws {
      if let value { _ = try color(value, role) }
    }
    func frame(_ value: RosterFrameModel) throws {
      try optionalColor(value.fill, "frame.fill")
      try optionalColor(value.inset, "frame.inset")
      try optionalColor(value.ring, "frame.ring")
    }
    var ids = Set<String>()
    for row in rows {
      guard ids.insert(row.id).inserted else { throw RosterModelError.duplicateRow }
      guard row.section == "pinned" || row.section == "list" else { throw RosterModelError.section(row.section) }
      try frame(row.avatar.frame)
      if let photo = row.avatar.photo { try frame(photo.frame) }
      switch row.avatar.content {
      case let .art(art):
        guard art.viewBox.count == 4, art.viewBox[2] > 0, art.viewBox[3] > 0 else {
          throw RosterModelError.path("viewBox")
        }
        for path in art.paths {
          guard RosterPathCache.path(path.d) != nil else { throw RosterModelError.path("art") }
          if let transform = path.transform, transform.count != 6 { throw RosterModelError.path("transform") }
          try optionalColor(path.fill, "path.fill")
          try optionalColor(path.stroke, "path.stroke")
        }
      case let .picture(_, _, value, _):
        _ = try color(value, "picture")
      }
    }
    for icon in pinIcon where RosterPathCache.path(icon) == nil { throw RosterModelError.path("pin") }
    return RosterPalette(
      screen: try color(theme.screen, "screen"),
      groupedCard: try color(theme.groupedCard, "groupedCard"),
      foreground: try color(theme.foreground, "foreground"),
      foregroundMuted: try color(theme.foregroundMuted, "foregroundMuted"),
      border: try color(theme.border, "border"),
      rowHover: try color(theme.rowHover, "rowHover"),
      attention: try color(theme.attention, "attention"),
      statusOnline: try color(theme.statusOnline, "statusOnline"),
      icon: try color(theme.icon, "icon"),
      iconMuted: try color(theme.iconMuted, "iconMuted")
    )
  }

  /// What a tap may change: membership, order, sections and pin affordances. Status lines, faces and photos
  /// never change it. (The epoch carries the same rule for React Native.)
  var structure: [String] {
    rows.map { "\($0.section):\($0.id):\($0.pin?.enabled == true):\($0.unpin != nil)" } + [more?.label ?? ""]
  }
}

enum RosterColor {
  /// #RRGGBB, #RRGGBBAA, rgb() and rgba(), the forms themeColorToNativeColor produces.
  static func parse(_ raw: String) -> UIColor? {
    let value = raw.trimmingCharacters(in: .whitespaces).lowercased()
    if value == "transparent" { return .clear }
    if value.hasPrefix("#") {
      let hex = String(value.dropFirst())
      guard hex.count == 6 || hex.count == 8, let number = UInt64(hex, radix: 16) else { return nil }
      let hasAlpha = hex.count == 8
      let r = CGFloat((number >> (hasAlpha ? 24 : 16)) & 0xFF) / 255
      let g = CGFloat((number >> (hasAlpha ? 16 : 8)) & 0xFF) / 255
      let b = CGFloat((number >> (hasAlpha ? 8 : 0)) & 0xFF) / 255
      let a = hasAlpha ? CGFloat(number & 0xFF) / 255 : 1
      return UIColor(red: r, green: g, blue: b, alpha: a)
    }
    guard value.hasPrefix("rgb"), let open = value.firstIndex(of: "("), value.hasSuffix(")") else { return nil }
    let inner = value[value.index(after: open)..<value.index(before: value.endIndex)]
    let parts = inner.split(separator: ",").map { Double($0.trimmingCharacters(in: .whitespaces)) }
    guard parts.count == 3 || parts.count == 4, parts.allSatisfy({ $0 != nil }) else { return nil }
    let channels = parts.compactMap { $0 }
    guard channels[0...2].allSatisfy({ $0 >= 0 && $0 <= 255 }) else { return nil }
    let alpha = channels.count == 4 ? channels[3] : 1
    guard alpha >= 0 && alpha <= 1 else { return nil }
    return UIColor(
      red: CGFloat(channels[0] / 255), green: CGFloat(channels[1] / 255), blue: CGFloat(channels[2] / 255),
      alpha: CGFloat(alpha)
    )
  }
}

/// Parsed paths by their data; the roster redraws the same few faces on every model.
enum RosterPathCache {
  private static var cache: [String: CGPath] = [:]
  private static var misses = Set<String>()

  static func path(_ data: String) -> CGPath? {
    if let hit = cache[data] { return hit }
    if misses.contains(data) { return nil }
    guard let parsed = RosterSvgPath.parse(data) else {
      if misses.count > 256 { misses.removeAll() }
      misses.insert(data)
      return nil
    }
    if cache.count > 256 { cache.removeAll() }
    cache[data] = parsed
    return parsed
  }
}
#endif
