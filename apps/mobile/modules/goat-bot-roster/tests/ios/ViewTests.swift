import UIKit

private func makeView(_ model: [String: Any], width: CGFloat = 390) -> GoatBotRosterView {
  let view = GoatBotRosterView(appContext: nil)
  view.frame = CGRect(x: 0, y: 0, width: width, height: 300)
  view.setModelJson(RosterFixtures.json(model))
  view.layoutIfNeeded()
  return view
}

private func accessibilityButtons(_ root: UIView) -> [UIView] {
  var out: [UIView] = []
  func walk(_ view: UIView) {
    if view.isHidden { return }
    if view.isAccessibilityElement {
      out.append(view)
      return
    }
    view.subviews.forEach(walk)
  }
  walk(root)
  return out
}

private func spin(until condition: () -> Bool) {
  let deadline = Date().addingTimeInterval(5)
  while !condition(), Date() < deadline {
    RunLoop.main.run(until: Date().addingTimeInterval(0.01))
  }
}

func runViewTests() {
  testLayout()
  testHitFrames()
  testHeightRequests()
  testAccessibility()
  testTaps()
  testReuseAndFailure()
  testAvatars()
  testFirstPopulated()
}

private func testLayout() {
  for width: CGFloat in [320, 390, 430, 744] {
    for scale in [1.0, 1.4, 2.0] {
      let view = makeView(RosterFixtures.model(fontScale: scale), width: width)
      let main = view.tiles["main"]!
      let atlas = view.tiles["b1"]!
      check(approx(main.frame.minY, 12), "grid starts after pt-3 (\(width), \(scale))")
      check(main.frame.maxX <= atlas.frame.minX, "tiles do not overlap (\(width), \(scale))")
      check(main.frame.width >= 96 && main.frame.width <= 112, "tile width clamp (\(width))")
      let scout = view.rows["b2"]!
      let echo = view.rows["b3"]!
      check(scout.frame.height >= 64 && echo.frame.height >= 64, "rows keep 64 minimum")
      check(scout.frame.minY >= view.grid.frame.maxY + 20, "list starts after the grid's mb-5")
      check(approx(echo.frame.minY, scout.frame.maxY), "rows stack")
      check(approx(view.measuredHeight, echo.frame.maxY + 16, 1), "height ends at the list's mb-4 (\(width), \(scale))")
      check(scout.pin.frame.maxX <= width - 12 + 0.01, "pin keeps pr-3")
      check(scout.button.frame.width + 12 + 44 <= width + 0.01, "row button leaves the pin its 44")
      check(scout.chip.frame.maxX <= scout.chevron.frame.minX, "chip stays left of the chevron")
    }
  }
  // Wrapping: six pinned bots on a phone make two lines of three, each spread around.
  let six = (0..<6).map { index in
    RosterFixtures.row("p\(index)", section: "pinned", name: "Bot \(index)", avatar: RosterFixtures.picture(66, "B"))
  }
  let grid = makeView(RosterFixtures.model(rows: six), width: 390)
  let tops = Set(six.indices.map { grid.tiles["p\($0)"]!.frame.minY })
  check(tops.count == 2, "six pinned bots wrap into two lines")
  let first = grid.tiles["p0"]!.frame
  let fourth = grid.tiles["p3"]!.frame
  check(approx(fourth.minY - first.maxY, 16, 0.5), "gap-y-4 between lines")
  check(approx(first.minX - 16, 390 - 16 - grid.tiles["p2"]!.frame.maxX), "justify-around keeps the line centred")
  // Taller text grows the roster.
  let small = makeView(RosterFixtures.model(fontScale: 1)).measuredHeight
  let large = makeView(RosterFixtures.model(fontScale: 2)).measuredHeight
  check(large > small, "font scale grows the height")
  // The only bot shows its status under its name and may be wider than a tile.
  let only = makeView(RosterFixtures.model(rows: [
    RosterFixtures.row("main", section: "pinned", name: "GOAT", subtitle: "Working 3m · Studio",
                       avatar: RosterFixtures.art(66), showSubtitle: true),
  ]))
  check(!only.tiles["main"]!.subtitle.isHidden, "only bot shows its status")
  check(only.tiles["main"]!.frame.width <= 280, "only bot capped at 280")
  check(only.header.isHidden || only.rows.isEmpty, "no header without listed rows")
  // An empty roster still reserves the grid's padding.
  let empty = makeView(RosterFixtures.model(rows: []))
  check(approx(empty.measuredHeight, 32), "empty roster is pt-3 + mb-5")
}

private func testHitFrames() {
  let view = makeView(RosterFixtures.model(more: "…"), width: 320)
  view.frame.size.height = view.measuredHeight
  view.layoutIfNeeded()
  let tile = view.tiles["b1"]!
  let target = tile.unpin.frame
  check(target.height == 48 && target.width >= 48, "unpin reserves a 48pt target")
  check(approx(target.minY - tile.button.frame.maxY, 4), "unpin starts after the 4pt gap")
  check(approx(target.maxY, tile.bounds.maxY), "tile includes the full target")
  check(approx(target.midX, tile.bounds.midX), "unpin stays centred in its column")
  check(tile.unpinPill.frame.height == 36 && tile.unpinPill.frame.midY == 24, "compact pill centred in target")
  check(approx(tile.unpinText.frame.midY, tile.unpin.bounds.midY), "unpin text is centred")
  func hit(_ x: CGFloat, _ y: CGFloat) -> UIView? {
    view.hitTest(tile.convert(CGPoint(x: x, y: y), to: view), with: nil)
  }
  check(hit(target.midX, tile.button.frame.maxY - 1) === tile.button, "last point of open stays open")
  check(hit(target.midX, target.minY - 1) !== tile.unpin, "gap does not unpin")
  check(hit(target.minX - 1, target.midY) !== tile.unpin, "no sideways expansion")
  check(hit(target.minX + 1, target.minY + 1) === tile.unpin, "unpin top edge")
  check(hit(target.maxX - 1, target.maxY - 1) === tile.unpin, "unpin bottom edge")
  let more = view.more.frame
  check(more.width >= 48 && more.height == 48, "short more label keeps a 48pt target")
  check(view.hitTest(CGPoint(x: more.maxX - 1, y: more.maxY - 1), with: nil) === view.more, "more bottom edge")
}

private func testHeightRequests() {
  let view = makeView(RosterFixtures.model())
  let height = view.measuredHeight
  check(view.styleSizeRequests.count == 1, "one height request after the first layout")
  check(view.styleSizeRequests.first?.0 == nil, "width stays Yoga's")
  check(view.styleSizeRequests.first?.1?.doubleValue == Double(height), "requests the measured height")
  // Yoga applied it: no further request.
  view.frame.size.height = height
  view.setNeedsLayout()
  view.layoutIfNeeded()
  check(view.styleSizeRequests.count == 1, "matching height asks nothing")
  // Yoga did not apply it (Fabric state not ready): the next layout asks again.
  view.frame.size.height = 10
  view.setNeedsLayout()
  view.layoutIfNeeded()
  check(view.styleSizeRequests.count == 2, "a dropped request is sent again on the next layout")
  view.setNeedsLayout()
  view.layoutIfNeeded()
  check(view.styleSizeRequests.count == 2, "the same height against the same frame is asked once")
  // Show less shrinks: the request goes down too.
  view.frame.size.height = height
  view.setModelJson(RosterFixtures.json(RosterFixtures.model(rows: [])))
  view.layoutIfNeeded()
  check(view.styleSizeRequests.last?.1?.doubleValue ?? 0 < Double(height), "shrinking requests a smaller height")
}

private func testAccessibility() {
  let view = makeView(RosterFixtures.model(more: "Show more (2)"))
  let elements = accessibilityButtons(view)
  let ids = elements.compactMap { $0.accessibilityIdentifier }
  check(ids.contains("bots-pinned-main") && ids.contains("bots-pinned-b1"), "tiles are elements")
  check(ids.contains("bots-unpin-b1") && !ids.contains("bots-unpin-main"), "only members unpin")
  check(ids.contains("bots-row-b2") && ids.contains("bots-pin-b2") && ids.contains("bots-pin-b3"), "rows and pins")
  check(ids.contains("bots-show-more"), "show more is a button")
  check(view.grid.accessibilityIdentifier == "bots-pinned-grid" && !view.grid.isAccessibilityElement, "grid stays a container")
  let row = view.rows["b2"]!.button
  check(row.accessibilityLabel == "Open Scout. Needs you · Studio", "row label from React Native")
  check(row.accessibilityTraits.contains(.button), "row is a button")
  let disabledPin = view.rows["b3"]!.pin
  check(!disabledPin.isEnabled && disabledPin.accessibilityTraits.contains(.notEnabled), "pin at the cap is disabled")
  check(approx(disabledPin.alpha, 0.4), "disabled pin at 0.4")
  check(elements.contains { $0 === view.header && $0.accessibilityLabel == "Bots" }, "Bots header is read")
  check(view.tiles["b1"]!.unpinText.text == "Unpin", "visible Unpin text")
  let order = (view.accessibilityElements ?? []).compactMap { ($0 as? UIView)?.accessibilityIdentifier ?? ($0 as? UILabel)?.text }
  check(order == ["bots-pinned-main", "bots-pinned-b1", "bots-unpin-b1", "Bots", "bots-row-b2", "bots-pin-b2", "bots-row-b3", "bots-pin-b3", "bots-show-more"], "reading order \(order)")
  // Reused views keep the model's reading order after a reorder.
  var reordered = RosterFixtures.model(more: "Show more (2)")
  var rows = reordered["rows"] as! [[String: Any]]
  rows.swapAt(2, 3)
  reordered["rows"] = rows
  view.setModelJson(RosterFixtures.json(reordered))
  let after = (view.accessibilityElements ?? []).compactMap { ($0 as? UIView)?.accessibilityIdentifier }
  check(after.firstIndex(of: "bots-row-b3")! < after.firstIndex(of: "bots-row-b2")!, "reorder changes the reading order")
}

private func testTaps() {
  let view = makeView(RosterFixtures.model(more: "Show more (2)", epoch: "e7"))
  view.tiles["main"]!.button.sendActions(for: .touchUpInside)
  view.tiles["b1"]!.unpin.sendActions(for: .touchUpInside)
  view.rows["b2"]!.pin.sendActions(for: .touchUpInside)
  view.more.sendActions(for: .touchUpInside)
  let sent = view.onRosterAction.sent
  check(sent.count == 4, "four taps sent")
  check(sent.map { $0["kind"] as? String } == ["open", "unpin", "pin", "toggleMore"], "tap kinds")
  check(sent.map { $0["botId"] as? String } == ["main", "b1", "b2", nil], "tap bot ids")
  check(sent.allSatisfy { $0["epoch"] as? String == "e7" }, "taps carry the epoch")
}

private func testReuseAndFailure() {
  let view = makeView(RosterFixtures.model())
  let scout = view.rows["b2"]
  var next = RosterFixtures.model()
  var rows = next["rows"] as! [[String: Any]]
  rows[2]["subtitle"] = "Working 2m · Studio"
  rows[2]["status"] = "working"
  next["rows"] = rows
  view.setModelJson(RosterFixtures.json(next))
  view.layoutIfNeeded()
  check(view.rows["b2"] === scout, "a status change keeps the row's view")
  check(view.rows["b2"]!.chipText.text == "Working 2m · Studio", "status updated in place")
  rows.remove(at: 3)
  next["rows"] = rows
  view.setModelJson(RosterFixtures.json(next))
  check(view.rows["b3"] == nil, "a removed bot's view goes")
  view.setModelJson("{")
  check(view.onUnsupported.sent.first?["reason"] as? String == "decode", "bad model reports unsupported")
  check(view.rows["b2"] === scout, "a bad model leaves the last good roster")
}

private func testAvatars() {
  // A photo that cannot decode falls back to the face, with the face's frame.
  var photoRow = RosterFixtures.row("p", section: "pinned", name: "Photo", avatar: RosterFixtures.picture(66, "P"))
  var avatar = photoRow["avatar"] as! [String: Any]
  avatar["photo"] = ["uri": "data:image/png;base64,AAAAAAAA", "frame": ["radius": 5, "fill": NSNull(), "inset": NSNull(), "ring": NSNull()]]
  photoRow["avatar"] = avatar
  let view = makeView(RosterFixtures.model(rows: [photoRow]))
  let face = view.tiles["p"]!.avatar
  spin { face.failedPhoto != nil }
  check(face.failedPhoto != nil, "undecodable photo marked failed")
  face.layoutIfNeeded()
  check(face.shownPhoto == nil, "failed photo not shown")
  check(approx(face.layer.sublayers![0].cornerRadius, 33), "fallback uses the face's round frame")
  // A good photo shows inside its crop.
  var good = photoRow
  var goodAvatar = good["avatar"] as! [String: Any]
  goodAvatar["photo"] = ["uri": "data:image/png;base64," + RosterFixtures.pngBase64, "frame": ["radius": 5, "fill": NSNull(), "inset": NSNull(), "ring": NSNull()]]
  good["avatar"] = goodAvatar
  let ok = makeView(RosterFixtures.model(rows: [good]))
  let okFace = ok.tiles["p"]!.avatar
  spin { okFace.shownPhoto != nil || okFace.failedPhoto != nil }
  okFace.layoutIfNeeded()
  check(okFace.shownPhoto != nil, "photo shown")
  check(approx(okFace.layer.sublayers![0].cornerRadius, 5), "photo uses its crop radius")
}

private func testFirstPopulated() {
  let waiting = makeView(RosterFixtures.model(populated: false))
  check(waiting.onFirstPopulatedDisplay.sent.isEmpty, "nothing stamped while not populated")
  check(!waiting.awaitingFirstFrame, "no stamp armed before populated")
  waiting.setModelJson(RosterFixtures.json(RosterFixtures.model(populated: true)))
  check(waiting.awaitingFirstFrame, "populated model arms one stamp")
  waiting.setModelJson(RosterFixtures.json(RosterFixtures.model(populated: false)))
  check(!waiting.awaitingFirstFrame, "a cleared roster cannot stamp a placeholder")
  waiting.setModelJson(RosterFixtures.json(RosterFixtures.model(populated: true)))
  check(waiting.awaitingFirstFrame, "a verified replacement can arm the frame again")
}
