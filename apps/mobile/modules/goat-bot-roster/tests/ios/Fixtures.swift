import Foundation

enum RosterFixtures {
  static let pngBase64 =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg=="
  static let pin = ["M14 4l6 6-2 2-3-1-4 4 1 3-2 2-3.5-3.5L3 20l3.5-3.5L3 13l2-2 3 1 4-4-1-3 2-2z"]

  static func frame(_ size: Double, ring: String? = nil) -> [String: Any] {
    ["radius": size / 2, "fill": "#F2F2F2", "inset": NSNull(), "ring": ring ?? NSNull()]
  }

  static func art(_ size: Double) -> [String: Any] {
    [
      "size": size,
      "frame": frame(size),
      "content": [
        "kind": "art",
        "art": [
          "viewBox": [2, 2, 20, 20],
          "scale": 0.86,
          "paths": [
            ["d": "M4 4 H20 V20 H4 Z", "fill": "#111111"],
            ["d": "M8 10 a1 1 0 0 1 2 0", "stroke": "#FFFFFF", "strokeWidth": 1.35, "round": true],
            ["d": "M16.8 4.2 H18.7", "stroke": "#111111", "strokeWidth": 1, "transform": [2, 0, 0, 2, -4, 0]],
          ],
        ] as [String: Any],
      ] as [String: Any],
      "photo": NSNull(),
    ]
  }

  static func picture(_ size: Double, _ text: String) -> [String: Any] {
    [
      "size": size,
      "frame": ["radius": size / 2, "fill": "#3366FF", "inset": NSNull(), "ring": NSNull()],
      "content": ["kind": "picture", "text": text, "fontSize": size / 2, "color": "#FFFFFF", "opacity": 1],
      "photo": NSNull(),
    ]
  }

  static func row(
    _ id: String, section: String, name: String, status: String = "plain", subtitle: String = "Member bot",
    avatar: [String: Any], pin: Bool? = nil, unpin: Bool = false, dot: Bool = false, showSubtitle: Bool = false
  ) -> [String: Any] {
    [
      "id": id,
      "section": section,
      "name": name,
      "subtitle": subtitle,
      "showSubtitle": showSubtitle,
      "status": status,
      "label": "Open \(name). \(subtitle)",
      "needsYouDot": dot,
      "avatar": avatar,
      "pin": pin.map { ["label": "Pin \(name)", "enabled": $0] as [String: Any] } ?? NSNull(),
      "unpin": unpin ? ["label": "Unpin \(name)", "text": "Unpin"] as [String: Any] : NSNull(),
    ]
  }

  static func model(
    rows: [[String: Any]]? = nil, populated: Bool = true, fontScale: Double = 1, more: String? = nil,
    epoch: String = "e1"
  ) -> [String: Any] {
    let defaultRows: [[String: Any]] = [
      row("main", section: "pinned", name: "GOAT", subtitle: "Main assistant", avatar: art(66)),
      row("b1", section: "pinned", name: "Atlas", avatar: picture(66, "A"), unpin: true, dot: true),
      row("b2", section: "list", name: "Scout", status: "needsYou", subtitle: "Needs you · Studio",
          avatar: picture(34, "S"), pin: true, dot: true),
      row("b3", section: "list", name: "Echo", subtitle: "Writes the weekly notes", avatar: art(34), pin: false),
    ]
    return [
      "epoch": epoch,
      "populated": populated,
      "source": "live",
      "fontScale": fontScale,
      "theme": [
        "screen": "#FFFFFF", "groupedCard": "#F2F2F2", "foreground": "#111111", "foregroundMuted": "#666666",
        "border": "#E0E0E0", "rowHover": "rgba(0, 0, 0, 0.05)", "attention": "#0169CC", "statusOnline": "#22AA55",
        "icon": "#111111", "iconMuted": "#888888",
      ],
      "pinIcon": pin,
      "listHeader": "Bots",
      "more": more.map { ["label": $0] as Any } ?? NSNull(),
      "rows": rows ?? defaultRows,
    ]
  }

  static func json(_ object: [String: Any]) -> String {
    String(data: try! JSONSerialization.data(withJSONObject: object), encoding: .utf8)!
  }
}
