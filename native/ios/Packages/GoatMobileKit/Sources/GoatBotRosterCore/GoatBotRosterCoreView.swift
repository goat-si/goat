#if canImport(UIKit)
import os
import UIKit

/// The Bot Home pinned grid and bot rows, drawn natively from the model React Native sends. It lays itself
/// out for its width and React Native's font scale, gives its height to Yoga (setStyleSize), reports taps
/// with the model's epoch, and stamps the first frame that shows a populated roster.
public final class GoatBotRosterCoreView: UIView {
  public var onRosterAction: (([String: Any]) -> Void)?
  public var onFirstPopulatedDisplay: (([String: Any]) -> Void)?
  public var onUnsupported: (([String: Any]) -> Void)?
  public var onMeasuredHeightChange: ((CGFloat) -> Void)?

  private static let log = Logger(subsystem: "si.goat.mobile", category: "GoatBotRoster")

  private(set) var model: RosterModelData?
  private var palette: RosterPalette?
  private var lastJson: String?
  private var failed = false

  let grid = UIView()
  private(set) var tiles: [String: RosterTileView] = [:]
  private(set) var rows: [String: RosterRowView] = [:]
  let header = UILabel()
  let more = RosterControl()
  private let moreText = UILabel()

  /// Height this view last measured for its width; what it asks Yoga for.
  private(set) var measuredHeight: CGFloat = 0
  /// The last request and the frame height it was made against: asked once per height and frame.
  private var lastRequest: (height: CGFloat, frame: CGFloat)?

  private var propsAppliedAt: CFTimeInterval?
  /// A populated model arrived and its first frame is not stamped yet.
  var awaitingFirstFrame: Bool { propsAppliedAt != nil && !stamped }
  private var stamped = false
  private var displayLink: CADisplayLink?

  public override init(frame: CGRect = .zero) {
    super.init(frame: frame)
    clipsToBounds = false
    isAccessibilityElement = false
    grid.accessibilityIdentifier = "bots-pinned-grid"
    grid.isAccessibilityElement = false
    addSubview(grid)
    header.isAccessibilityElement = true
    header.accessibilityTraits = .staticText
    addSubview(header)
    more.pressedAlpha = 0.75
    more.accessibilityIdentifier = "bots-show-more"
    more.layer.borderWidth = 1
    moreText.isAccessibilityElement = false
    moreText.textAlignment = .center
    more.addSubview(moreText)
    more.onTap = { [weak self] in self?.send("toggleMore", botId: nil) }
    addSubview(more)
  }

  @available(*, unavailable)
  public required init?(coder: NSCoder) {
    fatalError("init(coder:) is unused")
  }

  // MARK: - Model

  public func setModelJson(_ json: String) {
    guard json != lastJson, !failed else { return }
    lastJson = json
    let next: RosterModelData
    let palette: RosterPalette
    do {
      next = try RosterModelData.decode(json)
      palette = try next.validate()
    } catch let error as RosterModelError {
      fail(Self.reason(error))
      return
    } catch {
      fail("decode")
      return
    }
    model = next
    self.palette = palette
    reconcile(next, palette: palette)
    if !next.populated || next.rows.isEmpty {
      propsAppliedAt = nil
      displayLink?.invalidate()
      displayLink = nil
    } else if !stamped, propsAppliedAt == nil {
      propsAppliedAt = CACurrentMediaTime()
    }
    setNeedsLayout()
  }

  private static func reason(_ error: RosterModelError) -> String {
    switch error {
    case .decode: return "decode"
    case let .color(role): return "color:\(role)"
    case let .path(kind): return "path:\(kind)"
    case let .section(name): return "section:\(name)"
    case .duplicateRow: return "duplicate-row"
    }
  }

  private func fail(_ reason: String) {
    failed = true
    propsAppliedAt = nil
    displayLink?.invalidate()
    displayLink = nil
    Self.log.error("unsupported model: \(reason, privacy: .public)")
    onUnsupported?(["reason": reason])
  }

  private func send(_ kind: String, botId: String?) {
    guard let model else { return }
    var payload: [String: Any] = ["kind": kind, "epoch": model.epoch]
    payload["botId"] = botId ?? NSNull()
    onRosterAction?(payload)
  }

  /// Keeps one view per bot id, so a status, face or photo change updates a view in place.
  private func reconcile(_ model: RosterModelData, palette: RosterPalette) {
    let pinned = model.rows.filter { $0.section == "pinned" }
    let listed = model.rows.filter { $0.section == "list" }
    for (id, view) in tiles where !pinned.contains(where: { $0.id == id }) {
      view.removeFromSuperview()
      tiles[id] = nil
    }
    for (id, view) in rows where !listed.contains(where: { $0.id == id }) {
      view.removeFromSuperview()
      rows[id] = nil
    }
    for row in pinned {
      let tile = tiles[row.id] ?? makeTile(row.id)
      tiles[row.id] = tile
      configure(tile, row, model: model, palette: palette)
    }
    for row in listed {
      let view = rows[row.id] ?? makeRow(row.id)
      rows[row.id] = view
      configure(view, row, model: model, palette: palette)
    }
    header.text = model.listHeader
    header.isHidden = model.listHeader == nil || listed.isEmpty
    header.accessibilityLabel = model.listHeader
    header.textColor = palette.foregroundMuted
    more.isHidden = model.more == nil || listed.isEmpty
    more.accessibilityLabel = model.more?.label
    moreText.text = model.more?.label
    moreText.textColor = palette.foreground
    more.backgroundColor = palette.groupedCard
    more.layer.borderColor = palette.border.cgColor
    // VoiceOver reads the roster in the model's order, whatever order the reused views were created in.
    var ordered: [Any] = []
    for row in pinned {
      if let tile = tiles[row.id] {
        ordered.append(tile.button)
        if row.unpin != nil { ordered.append(tile.unpin) }
      }
    }
    if !header.isHidden { ordered.append(header) }
    for row in listed {
      if let view = rows[row.id] {
        ordered.append(view.button)
        if row.pin != nil { ordered.append(view.pin) }
      }
    }
    if !more.isHidden { ordered.append(more) }
    accessibilityElements = ordered
  }

  private func makeTile(_ id: String) -> RosterTileView {
    let tile = RosterTileView()
    tile.button.onTap = { [weak self] in self?.send("open", botId: id) }
    tile.unpin.onTap = { [weak self] in self?.send("unpin", botId: id) }
    tile.button.accessibilityIdentifier = "bots-pinned-\(id)"
    tile.unpin.accessibilityIdentifier = "bots-unpin-\(id)"
    grid.addSubview(tile)
    return tile
  }

  private func makeRow(_ id: String) -> RosterRowView {
    let view = RosterRowView()
    view.button.onTap = { [weak self] in self?.send("open", botId: id) }
    view.pin.onTap = { [weak self] in self?.send("pin", botId: id) }
    view.button.accessibilityIdentifier = "bots-row-\(id)"
    view.pin.accessibilityIdentifier = "bots-pin-\(id)"
    insertSubview(view, belowSubview: more)
    return view
  }

  private func configure(_ tile: RosterTileView, _ row: RosterRowModel, model: RosterModelData, palette: RosterPalette) {
    tile.button.accessibilityLabel = row.label
    tile.avatar.apply(row.avatar, dot: row.needsYouDot, palette: palette)
    tile.name.text = row.name
    tile.name.textColor = palette.foreground
    tile.subtitle.text = row.subtitle
    tile.subtitle.textColor = palette.foregroundMuted
    tile.subtitle.isHidden = !row.showSubtitle
    tile.unpin.isHidden = row.unpin == nil
    tile.unpin.accessibilityLabel = row.unpin?.label
    tile.unpinText.text = row.unpin?.text
    tile.unpinText.textColor = palette.foregroundMuted
    tile.unpinPill.backgroundColor = palette.groupedCard
    tile.unpinPill.layer.borderColor = palette.border.cgColor
    tile.unpinIcon.paths = model.pinIcon
    tile.unpinIcon.color = palette.iconMuted
  }

  private func configure(_ view: RosterRowView, _ row: RosterRowModel, model: RosterModelData, palette: RosterPalette) {
    view.button.accessibilityLabel = row.label
    view.button.pressedBackground = palette.rowHover
    view.avatar.apply(row.avatar, dot: row.needsYouDot, palette: palette)
    view.name.text = row.name
    view.name.textColor = palette.foreground
    let chip = row.status != "plain"
    view.subtitle.isHidden = chip
    view.subtitle.text = row.subtitle
    view.subtitle.textColor = palette.foregroundMuted
    view.chip.isHidden = !chip
    view.chip.backgroundColor = palette.groupedCard
    view.chip.layer.borderColor = palette.border.cgColor
    view.chipDot.backgroundColor = row.status == "needsYou" ? palette.attention : palette.statusOnline
    view.chipText.text = row.subtitle
    view.chipText.textColor = row.status == "needsYou" ? palette.foreground : palette.foregroundMuted
    view.chip.accessibilityIdentifier = row.status == "needsYou" ? "bot-row-status-needs-you" : "bot-row-status-working"
    view.chevron.tintColor = palette.iconMuted
    view.pin.isHidden = row.pin == nil
    view.pin.accessibilityLabel = row.pin?.label
    view.pin.isEnabled = row.pin?.enabled ?? false
    view.pin.alpha = row.pin?.enabled == false ? 0.4 : 1
    view.pinIcon.paths = model.pinIcon
    view.pinIcon.color = palette.iconMuted
  }

  // MARK: - Layout

  private func font(_ size: CGFloat, _ weight: UIFont.Weight, scale: CGFloat, tabular: Bool = false) -> UIFont {
    tabular
      ? .monospacedDigitSystemFont(ofSize: size * scale, weight: weight)
      : .systemFont(ofSize: size * scale, weight: weight)
  }

  private static func textWidth(_ text: String?, _ font: UIFont) -> CGFloat {
    guard let text, !text.isEmpty else { return 0 }
    return ceil((text as NSString).size(withAttributes: [.font: font]).width)
  }

  public override func layoutSubviews() {
    super.layoutSubviews()
    let width = bounds.width
    guard width > 0, let model else { return }
    let height = layoutContent(width: width, model: model)
    measuredHeight = height
    // Yoga has not applied the measured height (a new model, or a request dropped before Fabric had this
    // view's state): ask once per height and frame. A new frame or a new window asks again.
    if abs(height - bounds.height) > 0.5, lastRequest?.height != height || lastRequest?.frame != bounds.height {
      lastRequest = (height, bounds.height)
      onMeasuredHeightChange?(height)
    }
    if propsAppliedAt != nil, !stamped, displayLink == nil, window != nil {
      let link = CADisplayLink(target: self, selector: #selector(framePresented(_:)))
      link.add(to: .main, forMode: .common)
      displayLink = link
    }
  }

  /// Frames every subview for this width and returns the content height (the React Native classes, in points).
  @discardableResult
  func layoutContent(width: CGFloat, model: RosterModelData) -> CGFloat {
    let scale = CGFloat(model.fontScale > 0 ? model.fontScale : 1)
    let pinned = model.rows.filter { $0.section == "pinned" }
    let listed = model.rows.filter { $0.section == "list" }
    var y: CGFloat = 0

    // Pinned grid: px-4 pt-3 mb-5, wrapped lines with justify-around, gap-y-4.
    let nameFont = font(14, .medium, scale: scale)
    let statusFont = font(13, .regular, scale: scale, tabular: true)
    let unpinFont = font(13, .regular, scale: scale)
    let content = max(0, width - 32)
    let only = pinned.count == 1 && pinned[0].showSubtitle
    var tileWidths: [CGFloat] = []
    for row in pinned {
      if only {
        let natural = max(66, Self.textWidth(row.name, nameFont), Self.textWidth(row.subtitle, statusFont))
        tileWidths.append(min(280, content, natural + 16))
      } else {
        tileWidths.append(min(112, max(96, content * 0.31)))
      }
    }
    var lines: [[Int]] = []
    var line: [Int] = []
    var used: CGFloat = 0
    for (index, tileWidth) in tileWidths.enumerated() {
      if !line.isEmpty, used + tileWidth > content + 0.01 {
        lines.append(line)
        line = []
        used = 0
      }
      line.append(index)
      used += tileWidth
    }
    if !line.isEmpty { lines.append(line) }
    var gridY: CGFloat = 12
    for (lineIndex, members) in lines.enumerated() {
      if lineIndex > 0 { gridY += 16 }
      let total = members.reduce(0) { $0 + tileWidths[$1] }
      let free = max(0, content - total)
      let around = free / CGFloat(members.count)
      var x = 16 + around / 2
      var lineHeight: CGFloat = 0
      for index in members {
        let row = pinned[index]
        guard let tile = tiles[row.id] else { continue }
        let tileWidth = tileWidths[index]
        let inner = only ? tileWidth - 16 : tileWidth
        let innerX: CGFloat = only ? 8 : 0
        tile.avatar.frame = CGRect(x: (inner - 66) / 2, y: 0, width: 66, height: 66)
        tile.name.font = nameFont
        let nameHeight = ceil(nameFont.lineHeight)
        tile.name.frame = CGRect(x: 0, y: 76, width: inner, height: nameHeight)
        var buttonHeight = 76 + nameHeight
        if row.showSubtitle {
          tile.subtitle.font = statusFont
          let subtitleHeight = ceil(statusFont.lineHeight)
          tile.subtitle.frame = CGRect(x: 0, y: buttonHeight + 2, width: inner, height: subtitleHeight)
          buttonHeight += 2 + subtitleHeight
        }
        tile.button.frame = CGRect(x: innerX, y: 0, width: inner, height: buttonHeight)
        var tileHeight = buttonHeight
        if row.unpin != nil {
          tile.unpinText.font = unpinFont
          let textHeight = ceil(17 * scale)
          let textWidth = Self.textWidth(row.unpin?.text, unpinFont)
          let pillWidth = min(tileWidth, max(48, 2 + 10 + 14 + 4 + textWidth + 10))
          let pillHeight = max(36, textHeight + 8 + 2)
          let targetHeight = max(48, pillHeight)
          tile.unpin.frame = CGRect(x: (tileWidth - pillWidth) / 2, y: buttonHeight + 4, width: pillWidth, height: targetHeight)
          tile.unpinPill.frame = CGRect(x: 0, y: (targetHeight - pillHeight) / 2, width: pillWidth, height: pillHeight)
          tile.unpinPill.layer.cornerRadius = pillHeight / 2
          tile.unpinIcon.frame = CGRect(x: 11, y: (targetHeight - 14) / 2, width: 14, height: 14)
          tile.unpinText.frame = CGRect(
            x: 29, y: (targetHeight - textHeight) / 2, width: max(0, pillWidth - 29 - 11), height: textHeight)
          tileHeight += 4 + targetHeight
        }
        tile.frame = CGRect(x: x, y: gridY, width: tileWidth, height: tileHeight)
        lineHeight = max(lineHeight, tileHeight)
        x += tileWidth + around
      }
      gridY += lineHeight
    }
    grid.frame = CGRect(x: 0, y: 0, width: width, height: gridY)
    y = gridY + 20

    // The list: "Bots" header (px-5 pb-1), rows, Show more (px-5 pt-2), mb-4.
    if !listed.isEmpty {
      if !header.isHidden {
        header.font = font(13, .medium, scale: scale)
        let headerHeight = ceil(header.font.lineHeight)
        header.frame = CGRect(x: 20, y: y, width: max(0, width - 40), height: headerHeight)
        y += headerHeight + 4
      }
      let rowNameFont = font(16, .semibold, scale: scale)
      let plainFont = font(13, .regular, scale: scale, tabular: true)
      for row in listed {
        guard let view = rows[row.id] else { continue }
        let pinWidth: CGFloat = row.pin == nil ? 0 : 44
        let buttonWidth = max(0, width - 12 - pinWidth)
        let textX: CGFloat = 20 + 34 + 14
        let textRight = buttonWidth - 8 - 12 - 14
        let textWidth = max(0, textRight - textX)
        let nameHeight = ceil(rowNameFont.lineHeight)
        view.name.font = rowNameFont
        let subtitleHeight: CGFloat
        if row.status == "plain" {
          view.subtitle.font = plainFont
          subtitleHeight = ceil(plainFont.lineHeight)
        } else {
          let chipFont = font(13, row.status == "needsYou" ? .medium : .regular, scale: scale)
          view.chipText.font = chipFont
          let lineHeight = ceil(17 * scale)
          subtitleHeight = lineHeight + 4 + 2
          let labelWidth = Self.textWidth(row.subtitle, chipFont)
          let chipWidth = min(textWidth, 1 + 10 + 8 + 6 + labelWidth + 10 + 1)
          view.chip.layer.cornerRadius = subtitleHeight / 2
          view.chipDot.frame = CGRect(x: 11, y: (subtitleHeight - 8) / 2, width: 8, height: 8)
          view.chipDot.layer.cornerRadius = 4
          view.chipText.frame = CGRect(x: 25, y: 3, width: max(0, chipWidth - 25 - 11), height: lineHeight)
          view.chip.bounds = CGRect(x: 0, y: 0, width: chipWidth, height: subtitleHeight)
        }
        let rowHeight = max(64, 12 + nameHeight + 4 + subtitleHeight + 12)
        let textTop = (rowHeight - (nameHeight + 4 + subtitleHeight)) / 2
        view.frame = CGRect(x: 0, y: y, width: width, height: rowHeight)
        view.button.frame = CGRect(x: 0, y: 0, width: buttonWidth, height: rowHeight)
        view.avatar.frame = CGRect(x: 20, y: (rowHeight - 34) / 2, width: 34, height: 34)
        view.name.frame = CGRect(x: textX, y: textTop, width: textWidth, height: nameHeight)
        let subtitleY = textTop + nameHeight + 4
        view.subtitle.frame = CGRect(x: textX, y: subtitleY, width: textWidth, height: subtitleHeight)
        view.chip.frame = CGRect(x: textX, y: subtitleY, width: view.chip.bounds.width, height: subtitleHeight)
        view.chevron.frame = CGRect(x: buttonWidth - 8 - 12, y: (rowHeight - 12) / 2, width: 12, height: 12)
        view.pin.frame = CGRect(x: width - 12 - 44, y: (rowHeight - 44) / 2, width: 44, height: 44)
        view.pinIcon.frame = CGRect(x: 14.5, y: 14.5, width: 15, height: 15)
        y += rowHeight
      }
      if !more.isHidden {
        let moreFont = font(14, .medium, scale: scale)
        moreText.font = moreFont
        let lineHeight = ceil(19 * scale)
        let moreHeight = max(48, lineHeight + 16 + 2)
        let moreWidth = min(max(0, width - 40), max(48, 2 + 14 + Self.textWidth(model.more?.label, moreFont) + 14))
        y += 8
        more.frame = CGRect(x: 20, y: y, width: moreWidth, height: moreHeight)
        more.layer.cornerRadius = moreHeight / 2
        moreText.frame = CGRect(x: 15, y: (moreHeight - lineHeight) / 2, width: max(0, moreWidth - 30), height: lineHeight)
        y += moreHeight
      }
      y += 16
    }
    return ceil(y)
  }

  // MARK: - First populated frame

  @objc private func framePresented(_ link: CADisplayLink) {
    link.invalidate()
    displayLink = nil
    guard let appliedAt = propsAppliedAt, !stamped, let model, model.populated, !model.rows.isEmpty else { return }
    stamped = true
    let now = CACurrentMediaTime()
    let propsToFrameMs = (now - appliedAt) * 1000
    let sinceStartMs = Self.processStart().map { (Date().timeIntervalSince1970 - $0) * 1000 } ?? -1
    let count = model.rows.count
    Self.log.info(
      "first populated rows=\(count, privacy: .public) source=\(model.source, privacy: .public) propsToFrameMs=\(propsToFrameMs, privacy: .public) sinceProcessStartMs=\(sinceStartMs, privacy: .public)"
    )
    onFirstPopulatedDisplay?([
      "rows": count,
      "source": model.source,
      "propsToFrameMs": propsToFrameMs,
      "sinceProcessStartMs": sinceStartMs,
    ])
  }

  public override func didMoveToWindow() {
    super.didMoveToWindow()
    if window == nil {
      displayLink?.invalidate()
      displayLink = nil
    } else {
      // A height request sent before Fabric had this view's state was dropped: ask again.
      lastRequest = nil
      setNeedsLayout()
    }
  }

  /// Wall-clock process start (seconds since 1970), from the kernel's process table.
  static func processStart() -> TimeInterval? {
    var info = kinfo_proc()
    var size = MemoryLayout<kinfo_proc>.stride
    var mib: [Int32] = [CTL_KERN, KERN_PROC, KERN_PROC_PID, getpid()]
    guard sysctl(&mib, u_int(mib.count), &info, &size, nil, 0) == 0 else { return nil }
    let start = info.kp_proc.p_un.__p_starttime
    return TimeInterval(start.tv_sec) + TimeInterval(start.tv_usec) / 1_000_000
  }
}
#endif
