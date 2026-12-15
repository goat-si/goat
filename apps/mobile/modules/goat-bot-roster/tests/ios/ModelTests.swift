import UIKit

func approx(_ a: CGFloat, _ b: CGFloat, _ tolerance: CGFloat = 0.05) -> Bool { abs(a - b) <= tolerance }

func testPathParser() {
  let square = RosterSvgPath.parse("M0 0 H10 V10 H0 Z")
  check(square?.boundingBoxOfPath == CGRect(x: 0, y: 0, width: 10, height: 10), "absolute H V Z")
  let relative = RosterSvgPath.parse("m2 2 l4 0 l0 4 l-4 0 z")
  check(relative?.boundingBoxOfPath == CGRect(x: 2, y: 2, width: 4, height: 4), "relative l and z")
  let implicit = RosterSvgPath.parse("M0 0 10 0 10 10")
  check(implicit?.boundingBoxOfPath == CGRect(x: 0, y: 0, width: 10, height: 10), "implicit lineto after M")
  let packed = RosterSvgPath.parse("M1.5-2.5L3,4e0")
  check(packed?.boundingBoxOfPath == CGRect(x: 1.5, y: -2.5, width: 1.5, height: 6.5), "packed numbers, signs, exponents")
  // A full circle from two arcs, as the bot-face pill uses (a r r 0 0 1 w 0).
  if let circle = RosterSvgPath.parse("M0 5 a5 5 0 0 1 10 0 a5 5 0 0 1 -10 0 z") {
    let box = circle.boundingBoxOfPath
    check(approx(box.minX, 0) && approx(box.minY, 0) && approx(box.width, 10) && approx(box.height, 10), "arc circle box \(box)")
  } else {
    check(false, "arc circle parses")
  }
  // Large-arc and sweep flags packed without separators.
  if let packedArc = RosterSvgPath.parse("M0 0A5 5 0 1110 0") {
    check(approx(packedArc.boundingBoxOfPath.height, 5, 0.1), "packed arc flags draw a half circle")
  } else {
    check(false, "packed arc flags parse")
  }
  let quad = RosterSvgPath.parse("M0 0 Q 5 10 10 0 T 20 0")
  check(quad != nil && approx(quad!.boundingBoxOfPath.maxX, 20), "Q and T")
  let cubic = RosterSvgPath.parse("M0 0 C 0 10 10 10 10 0 S 20 -10 20 0")
  check(cubic != nil && approx(cubic!.boundingBoxOfPath.maxX, 20), "C and S")
  check(RosterSvgPath.parse("") == nil, "empty path refused")
  check(RosterSvgPath.parse("L0 0") == nil, "line before move refused")
  check(RosterSvgPath.parse("M0 0 X 5") == nil, "unknown command refused")
  check(RosterSvgPath.parse("M0 0 L5") == nil, "missing coordinate refused")
  check(RosterSvgPath.parse("M0 0 A 5 5 0 2 0 10 0") == nil, "bad arc flag refused")
  // The pin glyph MobileBotSvgChips draws.
  check(RosterSvgPath.parse("M14 4l6 6-2 2-3-1-4 4 1 3-2 2-3.5-3.5L3 20l3.5-3.5L3 13l2-2 3 1 4-4-1-3 2-2z") != nil, "pin glyph")
}

func testColors() {
  check(RosterColor.parse("#FF0000") != nil, "hex")
  check(RosterColor.parse("#ff000080") != nil, "hex alpha")
  check(RosterColor.parse("rgba(10, 20, 30, 0.5)") != nil, "rgba")
  check(RosterColor.parse("rgb(10,20,30)") != nil, "rgb")
  check(RosterColor.parse("oklch(0.5 0.1 200)") == nil, "oklch refused (convert in JS first)")
  check(RosterColor.parse("#12345") == nil, "short hex refused")
  check(RosterColor.parse("rgba(300, 0, 0, 1)") == nil, "channel range")
  check(RosterColor.parse("rgba(0, 0, 0, 2)") == nil, "alpha range")
}

func testModelValidation() {
  let good = RosterFixtures.json(RosterFixtures.model())
  do {
    let model = try RosterModelData.decode(good)
    _ = try model.validate()
    check(model.rows.count == 4, "fixture rows")
  } catch {
    check(false, "fixture decodes and validates: \(error)")
  }
  func reason(_ json: String) -> RosterModelError? {
    do {
      _ = try RosterModelData.decode(json).validate()
      return nil
    } catch let error as RosterModelError {
      return error
    } catch {
      return .decode
    }
  }
  check(reason("{") == .decode, "broken JSON")
  var badColor = RosterFixtures.model()
  badColor["theme"] = (badColor["theme"] as! [String: Any]).merging(["screen": "oklch(1 0 0)"]) { $1 }
  check(reason(RosterFixtures.json(badColor)) == .color("screen"), "bad theme colour")
  var badPath = RosterFixtures.model()
  badPath["pinIcon"] = ["M0 0 Q"]
  check(reason(RosterFixtures.json(badPath)) == .path("pin"), "bad pin path")
  var duplicate = RosterFixtures.model()
  let rows = duplicate["rows"] as! [[String: Any]]
  duplicate["rows"] = rows + [rows[0]]
  check(reason(RosterFixtures.json(duplicate)) == .duplicateRow, "duplicate id")
}

func testImageSources() {
  let root = NSTemporaryDirectory()
  let loader = RosterImageLoader(allowedRoots: [root])
  check(loader.source(for: "https://example.com/a.png") == nil, "network refused")
  check(loader.source(for: "http://pen.invalid/api/bots/avatars/av_1") == nil, "host path refused")
  check(loader.source(for: "file:///etc/hosts") == nil, "file outside the app refused")
  let inside = URL(fileURLWithPath: root).appendingPathComponent("roster-test.png")
  check(loader.source(for: inside.absoluteString) != nil, "file inside tmp allowed")
  check(loader.source(for: "file://" + root + "../../etc/hosts") == nil, "traversal refused")
  check(loader.source(for: "data:image/svg+xml;base64,PHN2Zz48L3N2Zz4=") == nil, "SVG data refused")
  check(loader.source(for: "data:image/png,abc") == nil, "non-base64 data refused")
  check(loader.source(for: "data:image/png;base64," + RosterFixtures.pngBase64) != nil, "PNG data allowed")
  let big = String(repeating: "A", count: RosterImageLoader.maxBytes * 2)
  check(loader.source(for: "data:image/png;base64," + big) == nil, "oversized data refused")
  if case let .data(data)? = loader.source(for: "data:image/png;base64," + RosterFixtures.pngBase64) {
    let image = RosterImageLoader.decode(.data(data), pixelSize: 8)
    check(image != nil && image!.size.width <= 8, "PNG decodes and downsamples")
  }
  if case let .data(data)? = loader.source(for: "data:image/png;base64,AAAAAAAA") {
    check(RosterImageLoader.decode(.data(data), pixelSize: 8) == nil, "garbage does not decode")
  }
  // An extreme panorama decodes with a bounded longest side, and its short side still covers the avatar.
  let renderer = UIGraphicsImageRenderer(size: CGSize(width: 4000, height: 10), format: {
    let format = UIGraphicsImageRendererFormat()
    format.scale = 1
    return format
  }())
  let wide = renderer.pngData { context in
    UIColor.red.setFill()
    context.fill(CGRect(x: 0, y: 0, width: 4000, height: 10))
  }
  if let image = RosterImageLoader.decode(.data(wide), pixelSize: 8) {
    let pixels = CGSize(width: image.size.width * image.scale, height: image.size.height * image.scale)
    check(max(pixels.width, pixels.height) <= CGFloat(RosterImageLoader.maxDecodedSide), "panorama longest side bounded \(pixels)")
  } else {
    check(false, "panorama decodes")
  }
}
