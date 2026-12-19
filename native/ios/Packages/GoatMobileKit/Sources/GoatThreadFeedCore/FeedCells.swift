#if canImport(UIKit)
import UIKit

/// What a cell can ask of the feed view (events, toggles, markdown caches, the WebView pool).
protocol FeedCellHost: AnyObject {
  func emit(_ event: String, _ payload: [String: Any])
  func toggle(row: FeedRow, collapsed: Bool)
  func isCollapsed(_ row: FeedRow) -> Bool
  /// Parsed blocks for the row's text plus how many leading blocks are unchanged since the last call.
  func markdown(rowId: String, text: String) -> (blocks: [MarkdownBlock], unchangedPrefix: Int)
  /// Zero-copy split blocks + monotonic text version for hot streaming and reuse cache lookups.
  func markdownSplit(rowId: String, text: String) -> (stable: [MarkdownBlock], tail: [MarkdownBlock], unchangedPrefix: Int, textVersion: UInt64)
  var renderCache: FeedMarkdownRenderCache { get }
  var webViews: FeedWebViewPool { get }
}

extension FeedRow {
  func string(_ key: String) -> String? { fields[key]?.string }
  func bool(_ key: String) -> Bool { fields[key]?.bool ?? false }
}

/// Base cell: a vertical stack inside the feed gutters. Subclasses fill `stack` and override `render`.
class FeedCell: UICollectionViewCell {
  weak var host: FeedCellHost?
  var theme = FeedTheme.fallback
  private(set) var row: FeedRow?
  let stack = UIStackView()
  /// Times this cell instance was configured; the harness uses it to prove in-place tail updates.
  private(set) var configureCount = 0

  override init(frame: CGRect) {
    super.init(frame: frame)
    stack.axis = .vertical
    stack.spacing = 8
    contentView.addSubview(stack)
    stack.translatesAutoresizingMaskIntoConstraints = false
    let bottom = stack.bottomAnchor.constraint(equalTo: contentView.bottomAnchor, constant: -6)
    bottom.priority = .init(999)
    NSLayoutConstraint.activate([
      stack.topAnchor.constraint(equalTo: contentView.topAnchor, constant: 6),
      stack.leadingAnchor.constraint(equalTo: contentView.leadingAnchor, constant: 16),
      stack.trailingAnchor.constraint(equalTo: contentView.trailingAnchor, constant: -16),
      bottom,
    ])
    setup()
  }

  @available(*, unavailable)
  required init?(coder: NSCoder) { fatalError("init(coder:) is unused") }

  func setup() {}
  func render(_ row: FeedRow) {}

  func configure(_ row: FeedRow, theme: FeedTheme, host: FeedCellHost) {
    configureCount += 1
    self.row = row
    accessibilityIdentifier = "thread-feed-row-" + row.id
    self.theme = theme
    self.host = host
    render(row)
  }

  func setRow(_ row: FeedRow) {
    self.row = row
  }

  /// Auto Layout self-sizing at exact layout width so all Auto Layout subclasses size accurately
  /// under `FeedCollectionViewLayout` (never unwrapping multi-line labels or collapsing width).
  override func preferredLayoutAttributesFitting(_ attributes: UICollectionViewLayoutAttributes) -> UICollectionViewLayoutAttributes {
    let fitted = attributes.copy() as! UICollectionViewLayoutAttributes
    let target = CGSize(width: attributes.size.width, height: UIView.layoutFittingCompressedSize.height)
    let size = contentView.systemLayoutSizeFitting(
      target,
      withHorizontalFittingPriority: .required,
      verticalFittingPriority: .fittingSizeLevel
    )
    fitted.size = CGSize(width: attributes.size.width, height: max(1, ceil(size.height)))
    return fitted
  }

  /// Streaming text changed; the default redraws the row, cells with text views override this.
  func updateText(_ row: FeedRow, lane: FeedLaneName) {
    self.row = row
    render(row)
  }

  func emit(_ event: String, _ payload: [String: Any] = [:]) {
    guard let row else { return }
    var body = payload
    body["rowId"] = row.id
    host?.emit(event, body)
  }

  func linkHandler() -> (FeedLinkTarget) -> Void {
    { [weak self] target in
      switch target {
      case .web(let url): self?.emit("onOpenLink", ["url": url])
      case .file(let path): self?.emit("onOpenFileLink", ["path": path])
      case .media(let url): self?.emit("onOpenLink", ["url": url])
      case .thread(let threadId): self?.emit("onOpenThread", ["threadId": threadId])
      case .goat(let url): self?.emit("onOpenLink", ["url": url])
      case .blocked: break
      }
    }
  }

  func label(_ font: UIFont, _ color: UIColor, lines: Int = 0) -> UILabel {
    let label = UILabel()
    label.font = font
    label.textColor = color
    label.numberOfLines = lines
    return label
  }

  func tapAction(_ action: @escaping () -> Void) -> UITapGestureRecognizer {
    let tap = FeedTap(action: action)
    return tap
  }
}

final class FeedTap: UITapGestureRecognizer {
  private let action: () -> Void
  init(action: @escaping () -> Void) {
    self.action = action
    super.init(target: nil, action: nil)
    addTarget(self, action: #selector(fire))
  }
  @objc private func fire() { action() }
}

final class FeedDot: UIView {
  init(size: CGFloat = 7) {
    super.init(frame: .zero)
    layer.cornerRadius = size / 2
    NSLayoutConstraint.activate([widthAnchor.constraint(equalToConstant: size), heightAnchor.constraint(equalToConstant: size)])
  }
  @available(*, unavailable)
  required init?(coder: NSCoder) { fatalError("init(coder:) is unused") }
}

func feedRow(_ views: [UIView], spacing: CGFloat = 8, alignment: UIStackView.Alignment = .center) -> UIStackView {
  let row = UIStackView(arrangedSubviews: views)
  row.axis = .horizontal
  row.spacing = spacing
  row.alignment = alignment
  return row
}

func feedButton(_ title: String, theme: FeedTheme, primary: Bool, action: @escaping () -> Void) -> UIButton {
  var config = UIButton.Configuration.filled()
  config.title = title
  config.cornerStyle = .capsule
  config.baseBackgroundColor = primary ? theme.color("foreground") : theme.color("card")
  config.baseForegroundColor = primary ? theme.color("canvas") : theme.color("foreground")
  config.contentInsets = NSDirectionalEdgeInsets(top: 8, leading: 14, bottom: 8, trailing: 14)
  config.titleTextAttributesTransformer = UIConfigurationTextAttributesTransformer { attributes in
    var next = attributes
    next.font = theme.font(theme.small.size, .semibold)
    return next
  }
  let button = UIButton(configuration: config, primaryAction: UIAction { _ in action() })
  if !primary {
    button.layer.cornerRadius = 18
    button.layer.borderWidth = 1
    button.layer.borderColor = theme.color("border").cgColor
  }
  button.heightAnchor.constraint(greaterThanOrEqualToConstant: 36).isActive = true
  button.setContentHuggingPriority(.required, for: .horizontal)
  button.setContentCompressionResistancePriority(.required, for: .horizontal)
  return button
}

// MARK: - Message rows (manual layout: streaming never re-solves Auto Layout for the whole message)

/// Cells whose height comes from `FeedMarkdownView` instead of Auto Layout.
class FeedManualCell: FeedCell {
  override init(frame: CGRect) {
    super.init(frame: frame)
    addInteraction(UIContextMenuInteraction(delegate: self))
  }

  @available(*, unavailable)
  required init?(coder: NSCoder) { fatalError("init(coder:) is unused") }

  static let gutter: CGFloat = 16
  static let vertical: CGFloat = 6

  /// Height of the content at `width` (the cell's width minus the gutters).
  private var renderedRowId: ExactRowID?

  func contentHeight(width: CGFloat) -> CGFloat { 0 }

  /// Re-renders only changed blocks when the same row streams; a reused cell consults the bounded LRU render cache.
  func renderMarkdown(_ view: FeedMarkdownView, _ row: FeedRow, palette: MarkdownPalette, paletteKind: MarkdownPaletteKind) {
    guard let host else { return }
    let parsed = host.markdownSplit(rowId: row.id, text: row.text?.value ?? "")
    let key = ExactRowID(row.id)
    view.boundRow = key
    let sameRow = renderedRowId == key
    if sameRow {
      view.renderSplit(
        stable: parsed.stable,
        tail: parsed.tail,
        theme: theme,
        palette: palette,
        unchangedPrefix: parsed.unchangedPrefix,
        force: false
      )
    } else {
      view.renderCached(
        rowId: key,
        textVersion: parsed.textVersion,
        stable: parsed.stable,
        tail: parsed.tail,
        theme: theme,
        palette: palette,
        paletteKind: paletteKind,
        cache: host.renderCache
      )
    }
    renderedRowId = key
  }

  override func configure(_ row: FeedRow, theme: FeedTheme, host: FeedCellHost) {
    // A configure (reuse, theme or field change) draws everything again.
    renderedRowId = nil
    super.configure(row, theme: theme, host: host)
  }
  func layoutContent(in rect: CGRect) {}

  override func preferredLayoutAttributesFitting(_ attributes: UICollectionViewLayoutAttributes) -> UICollectionViewLayoutAttributes {
    let fitted = attributes.copy() as! UICollectionViewLayoutAttributes
    let width = max(0, attributes.size.width - 2 * Self.gutter)
    fitted.size.height = ceil(contentHeight(width: width) + 2 * Self.vertical)
    return fitted
  }

  override func layoutSubviews() {
    super.layoutSubviews()
    layoutContent(in: contentView.bounds.insetBy(dx: Self.gutter, dy: Self.vertical))
  }
}

final class FeedUserCell: FeedManualCell {
  private let bubble = UIView()
  let body = FeedMarkdownView()
  private let footer = FeedMessageFooter(alignment: .trailing)
  private let padding = UIEdgeInsets(top: 10, left: 14, bottom: 10, right: 14)

  override func setup() {
    bubble.layer.cornerRadius = 18
    bubble.addSubview(body)
    contentView.addSubview(bubble)
    contentView.addSubview(footer)
  }

  override func render(_ row: FeedRow) {
    bubble.backgroundColor = theme.color("userBubble")
    bubble.alpha = row.bool("pending") ? 0.6 : 1
    body.onLink = linkHandler()
    renderMarkdown(body, row, palette: .user(theme), paletteKind: .user)
    footer.configure(row, theme: theme) { [weak self] actionId in self?.emit("onRowAction", ["actionId": actionId]) }
    setNeedsLayout()
  }

  override func updateText(_ row: FeedRow, lane: FeedLaneName) {
    setRow(row)
    renderMarkdown(body, row, palette: .user(theme), paletteKind: .user)
    setNeedsLayout()
  }

  private func bodyWidth(_ width: CGFloat) -> CGFloat {
    body.naturalWidth(maxWidth: width * 0.82 - padding.left - padding.right)
  }

  override func contentHeight(width: CGFloat) -> CGFloat {
    body.height(for: bodyWidth(width)) + padding.top + padding.bottom + footer.height
  }

  override func layoutContent(in rect: CGRect) {
    let inner = bodyWidth(rect.width)
    let height = body.height(for: inner)
    let width = inner + padding.left + padding.right
    bubble.frame = CGRect(x: rect.maxX - width, y: rect.minY, width: width, height: height + padding.top + padding.bottom)
    body.frame = CGRect(x: padding.left, y: padding.top, width: inner, height: height)
    footer.frame = CGRect(x: rect.minX, y: bubble.frame.maxY, width: rect.width, height: footer.height)
  }
}

final class FeedAssistantCell: FeedManualCell {
  let body = FeedMarkdownView()
  private let footer = FeedMessageFooter(alignment: .leading)

  override func setup() {
    contentView.addSubview(body)
    contentView.addSubview(footer)
  }

  override func render(_ row: FeedRow) {
    body.onLink = linkHandler()
    body.onCopyCode = { [weak self] code in self?.emit("onCopyCode", ["code": code]) }
    renderMarkdown(body, row, palette: .assistant(theme), paletteKind: .assistant)
    footer.configure(row, theme: theme) { [weak self] actionId in self?.emit("onRowAction", ["actionId": actionId]) }
    setNeedsLayout()
  }

  override func updateText(_ row: FeedRow, lane: FeedLaneName) {
    setRow(row)
    renderMarkdown(body, row, palette: .assistant(theme), paletteKind: .assistant)
    setNeedsLayout()
  }

  override func contentHeight(width: CGFloat) -> CGFloat { body.height(for: width) + footer.height }
  override func layoutContent(in rect: CGRect) {
    let height = body.height(for: rect.width)
    body.frame = CGRect(x: rect.minX, y: rect.minY, width: rect.width, height: height)
    footer.frame = CGRect(x: rect.minX, y: rect.minY + height, width: rect.width, height: footer.height)
  }
}

/// The meta text and small action buttons under a message (copy, edit, fork). Empty rows take no height.
/// Pools excess `UIButton` instances off-hierarchy and skips subview churn when actions/meta/theme match.
final class FeedMessageFooter: UIView {
  enum Alignment { case leading, trailing }
  private struct ActionSpec: Equatable {
    let id: String
    let label: String
    let symbol: String?
  }

  private let alignment: Alignment
  private let meta = UILabel()
  private var buttons: [UIButton] = []
  private var buttonPool: [UIButton] = []
  private var actionSpecs: [ActionSpec] = []
  private var lastMeta: String?
  private var lastThemeVersion: UInt64 = .max
  private var onAction: ((String) -> Void)?
  private(set) var height: CGFloat = 0
  private static let rowHeight: CGFloat = 30

  init(alignment: Alignment) {
    self.alignment = alignment
    super.init(frame: .zero)
    addSubview(meta)
  }

  @available(*, unavailable)
  required init?(coder: NSCoder) { fatalError("init(coder:) is unused") }

  @objc private func actionTapped(_ sender: UIButton) {
    let idx = sender.tag
    guard actionSpecs.indices.contains(idx) else { return }
    onAction?(actionSpecs[idx].id)
  }

  func configure(_ row: FeedRow, theme: FeedTheme, onAction: @escaping (String) -> Void) {
    self.onAction = onAction
    let rawActions = row.fields["actions"]?.array ?? []
    var nextSpecs: [ActionSpec] = []
    nextSpecs.reserveCapacity(rawActions.count)
    for item in rawActions {
      guard let id = item["id"]?.string, let label = item["label"]?.string else { continue }
      nextSpecs.append(ActionSpec(id: id, label: label, symbol: item["symbol"]?.string))
    }
    let nextMeta = row.string("meta")
    if lastThemeVersion == theme.version && lastMeta == nextMeta && actionSpecs == nextSpecs {
      return
    }
    let themeChanged = lastThemeVersion != theme.version
    lastThemeVersion = theme.version
    lastMeta = nextMeta
    actionSpecs = nextSpecs

    while buttons.count > nextSpecs.count {
      let extra = buttons.removeLast()
      extra.removeFromSuperview()
      buttonPool.append(extra)
    }
    while buttons.count < nextSpecs.count {
      let button: UIButton
      if let reused = buttonPool.popLast() {
        button = reused
      } else {
        button = UIButton(type: .system)
        button.addAction(UIAction { [weak self, weak button] _ in
          guard let self, let button else { return }
          self.actionTapped(button)
        }, for: .touchUpInside)
      }
      addSubview(button)
      buttons.append(button)
    }

    let iconSubtle = theme.color("iconSubtle")
    let symbolConfig = UIImage.SymbolConfiguration(pointSize: 13, weight: .regular)
    for (index, spec) in nextSpecs.enumerated() {
      let button = buttons[index]
      button.tag = index
      var config = UIButton.Configuration.plain()
      config.contentInsets = NSDirectionalEdgeInsets(top: 4, leading: 6, bottom: 4, trailing: 6)
      config.baseForegroundColor = iconSubtle
      if let symbol = spec.symbol, let image = UIImage(systemName: symbol) {
        config.image = image
        config.preferredSymbolConfigurationForImage = symbolConfig
      } else {
        config.title = spec.label
        let metaFont = theme.styles.metaFont
        config.titleTextAttributesTransformer = UIConfigurationTextAttributesTransformer { attributes in
          var next = attributes
          next.font = metaFont
          return next
        }
      }
      button.configuration = config
      button.accessibilityLabel = spec.label
    }

    meta.text = nextMeta
    if themeChanged || meta.font == nil {
      meta.font = theme.styles.metaFont
      meta.textColor = theme.color("foregroundSecondary")
    }
    meta.isHidden = nextMeta?.isEmpty ?? true
    height = buttons.isEmpty && meta.isHidden ? 0 : Self.rowHeight
    isHidden = height == 0
    setNeedsLayout()
  }

  override func layoutSubviews() {
    super.layoutSubviews()
    // Trailing: [actions][meta] against the right edge (user bubble); leading: [actions][meta] from the left.
    var items: [UIView] = buttons
    if !meta.isHidden { items.append(meta) }
    let sizes = items.map { $0.sizeThatFits(CGSize(width: bounds.width, height: Self.rowHeight)) }
    let total = sizes.reduce(0) { $0 + $1.width } + CGFloat(max(0, items.count - 1)) * 2
    var x = alignment == .trailing ? bounds.width - total : 0
    for (view, size) in zip(items, sizes) {
      view.frame = CGRect(x: x, y: (Self.rowHeight - size.height) / 2, width: size.width, height: size.height)
      x += size.width + 2
    }
  }
}

final class FeedReasoningCell: FeedManualCell {
  private let header = UIView()
  private let chevron = UIImageView()
  private let title = UILabel()
  let body = FeedMarkdownView()
  private let titleInset: CGFloat = 22

  private func headerHeight(for width: CGFloat) -> CGFloat {
    let size = title.sizeThatFits(CGSize(width: max(1, width - titleInset), height: .greatestFiniteMagnitude))
    return max(24, ceil(size.height))
  }

  override func setup() {
    title.numberOfLines = 0
    title.adjustsFontForContentSizeCategory = true
    header.addSubview(chevron)
    header.addSubview(title)
    header.addGestureRecognizer(FeedTap { [weak self] in
      guard let self, let row = self.row, let host = self.host else { return }
      host.toggle(row: row, collapsed: !host.isCollapsed(row))
    })
    contentView.addSubview(header)
    contentView.addSubview(body)
  }

  private var collapsed: Bool { row.map { host?.isCollapsed($0) ?? true } ?? true }

  override func render(_ row: FeedRow) {
    chevron.image = UIImage(systemName: collapsed ? "chevron.right" : "chevron.down")
    chevron.tintColor = theme.color("iconSubtle")
    chevron.contentMode = .center
    title.text = row.string("label") ?? ""
    title.font = UIFontMetrics(forTextStyle: .footnote).scaledFont(for: theme.font(theme.small.size, .medium), compatibleWith: traitCollection)
    title.textColor = theme.color("foregroundMuted")
    body.isHidden = collapsed
    if !collapsed {
      body.onLink = linkHandler()
      renderMarkdown(body, row, palette: .muted(theme), paletteKind: .muted)
    }
    setNeedsLayout()
  }

  override func updateText(_ row: FeedRow, lane: FeedLaneName) {
    setRow(row)
    guard !collapsed else { return }
    renderMarkdown(body, row, palette: .muted(theme), paletteKind: .muted)
    setNeedsLayout()
  }

  override func contentHeight(width: CGFloat) -> CGFloat {
    headerHeight(for: width) + (collapsed ? 0 : 8 + body.height(for: width))
  }

  override func layoutContent(in rect: CGRect) {
    let headerHeight = headerHeight(for: rect.width)
    header.frame = CGRect(x: rect.minX, y: rect.minY, width: rect.width, height: headerHeight)
    chevron.frame = CGRect(x: 0, y: 0, width: 16, height: headerHeight)
    title.frame = CGRect(x: titleInset, y: 0, width: max(0, rect.width - titleInset), height: headerHeight)
    if !collapsed { body.frame = CGRect(x: rect.minX, y: rect.minY + headerHeight + 8, width: rect.width, height: body.height(for: rect.width)) }
  }
}

final class FeedToolCell: FeedCell {
  private let dot = FeedDot()
  private let title = UILabel()
  private let summary = UILabel()
  private let chevron = UIImageView()
  private let outputWell = UIView()
  let output = UILabel()

  override func setup() {
    title.setContentCompressionResistancePriority(.required, for: .horizontal)
    title.setContentHuggingPriority(.required, for: .horizontal)
    summary.lineBreakMode = .byTruncatingTail
    summary.numberOfLines = 1
    summary.setContentHuggingPriority(.defaultLow, for: .horizontal)
    summary.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
    chevron.setContentHuggingPriority(.required, for: .horizontal)
    let header = feedRow([dot, title, summary, chevron], spacing: 8)
    header.addGestureRecognizer(FeedTap { [weak self] in
      guard let self, let row = self.row, let host = self.host else { return }
      host.toggle(row: row, collapsed: !host.isCollapsed(row))
    })
    output.numberOfLines = 0
    outputWell.layer.cornerRadius = 10
    outputWell.addSubview(output)
    output.translatesAutoresizingMaskIntoConstraints = false
    NSLayoutConstraint.activate([
      output.topAnchor.constraint(equalTo: outputWell.topAnchor, constant: 8),
      output.bottomAnchor.constraint(equalTo: outputWell.bottomAnchor, constant: -8),
      output.leadingAnchor.constraint(equalTo: outputWell.leadingAnchor, constant: 10),
      output.trailingAnchor.constraint(equalTo: outputWell.trailingAnchor, constant: -10),
    ])
    stack.spacing = 6
    stack.addArrangedSubview(header)
    stack.addArrangedSubview(outputWell)
  }

  override func render(_ row: FeedRow) {
    let collapsed = host?.isCollapsed(row) ?? true
    dot.backgroundColor = theme.statusColor(row.string("status"))
    title.text = row.string("title")
    title.font = theme.font(theme.small.size, .medium)
    title.textColor = theme.color("foregroundSecondary")
    summary.text = row.string("summary")
    summary.font = theme.font(theme.small.size)
    summary.textColor = theme.color("foregroundMuted")
    chevron.image = UIImage(systemName: collapsed ? "chevron.right" : "chevron.down")
    chevron.tintColor = theme.color("iconSubtle")
    outputWell.backgroundColor = theme.color("mdCodeBg")
    outputWell.isHidden = collapsed || (row.output?.value.isEmpty ?? true)
    if !outputWell.isHidden { setOutput(row) }
  }

  var isOutputHidden: Bool { outputWell.isHidden }

  override func updateText(_ row: FeedRow, lane: FeedLaneName) {
    setRow(row)
    guard lane == .output, !outputWell.isHidden || (row.output?.value.isEmpty == false && !(host?.isCollapsed(row) ?? true)) else {
      if lane == .output && (host?.isCollapsed(row) ?? true) { return }
      return super.updateText(row, lane: lane)
    }
    outputWell.isHidden = false
    setOutput(row)
  }

  private func setOutput(_ row: FeedRow) {
    output.attributedText = NSAttributedString(string: row.output?.value ?? "", attributes: theme.styles.toolOutputAttributes)
  }
}

// MARK: - Cards

final class FeedDiffCell: FeedCell {
  private let icon = UIImageView(image: UIImage(systemName: "doc.text"))
  private let path = UILabel()
  private let added = UILabel()
  private let removed = UILabel()

  override func setup() {
    path.lineBreakMode = .byTruncatingMiddle
    path.setContentHuggingPriority(.defaultLow, for: .horizontal)
    path.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
    for fixed in [icon, added, removed] as [UIView] {
      fixed.setContentHuggingPriority(.required, for: .horizontal)
      fixed.setContentCompressionResistancePriority(.required, for: .horizontal)
    }
    let line = feedRow([icon, path, added, removed])
    line.isLayoutMarginsRelativeArrangement = true
    line.layoutMargins = UIEdgeInsets(top: 10, left: 12, bottom: 10, right: 12)
    line.layer.cornerRadius = 12
    line.layer.borderWidth = 1
    line.addGestureRecognizer(FeedTap { [weak self] in
      guard let turnId = self?.row?.string("turnId") else { return }
      self?.emit("onOpenTurnDiff", ["turnId": turnId])
    })
    stack.addArrangedSubview(line)
  }

  override func render(_ row: FeedRow) {
    let line = stack.arrangedSubviews[0]
    line.backgroundColor = theme.color("card")
    line.layer.borderColor = theme.color("borderSubtle").cgColor
    icon.tintColor = theme.color("iconSubtle")
    path.text = row.string("path")
    path.font = theme.mono(theme.small.size)
    path.textColor = theme.color("foreground")
    added.text = "+\(row.fields["additions"]?.count ?? 0)"
    added.font = theme.mono(theme.small.size, .medium)
    added.textColor = theme.color("statusDone")
    removed.text = "−\(row.fields["deletions"]?.count ?? 0)"
    removed.font = theme.mono(theme.small.size, .medium)
    removed.textColor = theme.color("danger")
  }
}

final class FeedPlanCell: FeedCell {
  override func render(_ row: FeedRow) {
    stack.arrangedSubviews.forEach { $0.removeFromSuperview() }
    stack.spacing = 6
    stack.addArrangedSubview(label(theme.font(theme.small.size, .semibold), theme.color("foregroundSecondary")))
    (stack.arrangedSubviews[0] as? UILabel)?.text = row.string("title")
    for item in row.fields["items"]?.array ?? [] {
      let state = item["state"]?.string ?? "pending"
      let icon = UIImageView(image: UIImage(systemName: state == "done" ? "checkmark.circle.fill" : state == "active" ? "circle.inset.filled" : "circle"))
      icon.tintColor = state == "done" ? theme.color("statusDone") : state == "active" ? theme.color("statusRunning") : theme.color("iconSubtle")
      let text = label(theme.font(theme.body.size), state == "done" ? theme.color("foregroundMuted") : theme.color("foreground"))
      text.text = item["text"]?.string
      stack.addArrangedSubview(feedRow([icon, text], spacing: 8, alignment: .firstBaseline))
    }
  }
}

final class FeedApprovalCell: FeedCell {
  private let card = UIStackView()

  override func setup() {
    card.axis = .vertical
    card.spacing = 10
    card.isLayoutMarginsRelativeArrangement = true
    card.layoutMargins = UIEdgeInsets(top: 14, left: 14, bottom: 14, right: 14)
    card.layer.cornerRadius = 14
    card.layer.borderWidth = 1
    stack.addArrangedSubview(card)
  }

  override func render(_ row: FeedRow) {
    card.arrangedSubviews.forEach { $0.removeFromSuperview() }
    card.backgroundColor = theme.color("card")
    card.layer.borderColor = theme.color("border").cgColor
    let dot = FeedDot()
    dot.backgroundColor = theme.color("warning")
    let title = label(theme.font(theme.body.size, .semibold), theme.color("foreground"))
    title.text = row.string("title")
    card.addArrangedSubview(feedRow([dot, title], spacing: 8, alignment: .firstBaseline))
    if let detail = row.string("detail") {
      let text = label(theme.font(theme.small.size), theme.color("foregroundMuted"))
      text.text = detail
      card.addArrangedSubview(text)
    }
    if let command = row.string("command") {
      let code = FeedCodeBlockView()
      code.copyButton.isHidden = true
      code.render(lang: "", code: command, theme: theme, palette: .assistant(theme))
      card.addArrangedSubview(code)
    }
    guard !row.bool("resolved") else { card.alpha = 0.6; return }
    card.alpha = 1
    let decisions = row.fields["decisions"]?.array?.compactMap(\.string) ?? []
    let labels = row.fields["labels"]?.array?.compactMap(\.string) ?? []
    let buttons = UIStackView()
    buttons.axis = .horizontal
    buttons.spacing = 8
    buttons.distribution = .fillEqually
    for (index, decision) in decisions.enumerated() {
      let title = labels[index]
      let requestId = row.string("requestId") ?? ""
      buttons.addArrangedSubview(feedButton(title, theme: theme, primary: decision == "accept") { [weak self] in
        self?.emit("onApprovalDecision", ["requestId": requestId, "decision": decision])
      })
    }
    card.addArrangedSubview(buttons)
  }
}

final class FeedWorkCell: FeedCell {
  private let card = UIStackView()

  override func setup() {
    card.axis = .vertical
    card.spacing = 6
    card.isLayoutMarginsRelativeArrangement = true
    card.layoutMargins = UIEdgeInsets(top: 12, left: 12, bottom: 12, right: 12)
    card.layer.cornerRadius = 14
    card.layer.borderWidth = 1
    card.addGestureRecognizer(FeedTap { [weak self] in
      guard let threadId = self?.row?.string("threadId") else { return }
      self?.emit("onOpenThread", ["threadId": threadId])
    })
    stack.addArrangedSubview(card)
  }

  override func render(_ row: FeedRow) {
    card.arrangedSubviews.forEach { $0.removeFromSuperview() }
    card.backgroundColor = theme.color("card")
    card.layer.borderColor = theme.color("borderSubtle").cgColor
    let dot = FeedDot()
    dot.backgroundColor = theme.statusColor(row.string("status"))
    let title = label(theme.font(theme.body.size, .medium), theme.color("foreground"))
    title.text = row.string("title")
    title.setContentHuggingPriority(.defaultLow, for: .horizontal)
    title.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
    var line: [UIView] = [dot, title]
    if row.kind == .subagent, row.bool("canSteer"), let steer = row.string("steerLabel") {
      let threadId = row.string("threadId") ?? ""
      line.append(feedButton(steer, theme: theme, primary: false) { [weak self] in
        self?.emit("onSteer", ["threadId": threadId])
      })
    }
    if row.kind == .botActivity, let machine = row.string("machine") {
      let pill = label(theme.font(12, .medium), theme.color("foregroundMuted"))
      pill.text = " " + machine + " "
      pill.backgroundColor = .clear
      pill.layer.borderColor = theme.color("border").cgColor
      pill.layer.borderWidth = 1
      pill.layer.cornerRadius = 8
      pill.clipsToBounds = true
      pill.setContentHuggingPriority(.required, for: .horizontal)
      pill.setContentCompressionResistancePriority(.required, for: .horizontal)
      line.append(pill)
    }
    card.addArrangedSubview(feedRow(line))
    if let detail = row.string("detail") {
      let text = label(theme.font(theme.small.size), theme.color("foregroundMuted"))
      text.text = detail
      card.addArrangedSubview(text)
    }
  }
}

final class FeedArtifactCell: FeedCell {
  private let card = UIStackView()

  override func setup() {
    card.axis = .horizontal
    card.spacing = 10
    card.alignment = .center
    card.isLayoutMarginsRelativeArrangement = true
    card.layoutMargins = UIEdgeInsets(top: 10, left: 12, bottom: 10, right: 12)
    card.layer.cornerRadius = 14
    card.layer.borderWidth = 1
    card.addGestureRecognizer(FeedTap { [weak self] in
      guard let artifactId = self?.row?.string("artifactId") else { return }
      self?.emit("onOpenArtifact", ["artifactId": artifactId])
    })
    stack.addArrangedSubview(card)
  }

  override func render(_ row: FeedRow) {
    card.arrangedSubviews.forEach { $0.removeFromSuperview() }
    card.backgroundColor = theme.color("card")
    card.layer.borderColor = theme.color("borderSubtle").cgColor
    let icon = UIImageView(image: UIImage(systemName: "doc.richtext"))
    icon.tintColor = theme.color("iconSubtle")
    let title = label(theme.font(theme.body.size, .medium), theme.color("foreground"))
    title.text = row.string("title")
    let texts = UIStackView(arrangedSubviews: [title])
    texts.axis = .vertical
    texts.setContentHuggingPriority(.defaultLow, for: .horizontal)
    texts.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
    if let subtitle = row.string("subtitle") {
      let text = label(theme.font(theme.small.size), theme.color("foregroundMuted"))
      text.text = subtitle
      texts.addArrangedSubview(text)
    }
    icon.setContentHuggingPriority(.required, for: .horizontal)
    var views: [UIView] = [icon, texts]
    if let templateId = row.string("templateId"), let templateLabel = row.string("templateLabel") {
      views.append(feedButton(templateLabel, theme: theme, primary: false) { [weak self] in
        self?.emit("onUseArtifactTemplate", ["templateId": templateId])
      })
    } else {
      let open = UIImageView(image: UIImage(systemName: "arrow.up.right"))
      open.tintColor = theme.color("iconSubtle")
      open.setContentHuggingPriority(.required, for: .horizontal)
      views.append(open)
    }
    views.forEach(card.addArrangedSubview)
  }
}

final class FeedMediaCell: FeedCell {
  override func render(_ row: FeedRow) {
    stack.arrangedSubviews.forEach { $0.removeFromSuperview() }
    let chips = UIStackView()
    chips.axis = .horizontal
    chips.spacing = 8
    for item in row.fields["items"]?.array ?? [] {
      let kind = item["kind"]?.string
      let icon = UIImageView(image: UIImage(systemName: kind == "image" ? "photo" : kind == "video" ? "play.rectangle" : "doc"))
      icon.tintColor = theme.color("iconSubtle")
      let text = label(theme.font(theme.small.size), theme.color("foreground"), lines: 1)
      text.text = item["label"]?.string
      let chip = feedRow([icon, text], spacing: 6)
      chip.isLayoutMarginsRelativeArrangement = true
      chip.layoutMargins = UIEdgeInsets(top: 8, left: 10, bottom: 8, right: 12)
      chip.backgroundColor = theme.color("card")
      chip.layer.cornerRadius = 12
      chip.layer.borderWidth = 1
      chip.layer.borderColor = theme.color("borderSubtle").cgColor
      let itemId = item["id"]?.string ?? ""
      chip.addGestureRecognizer(FeedTap { [weak self] in self?.emit("onOpenMedia", ["itemId": itemId]) })
      chips.addArrangedSubview(chip)
    }
    let scroll = UIScrollView()
    scroll.showsHorizontalScrollIndicator = false
    scroll.addSubview(chips)
    chips.translatesAutoresizingMaskIntoConstraints = false
    NSLayoutConstraint.activate([
      chips.topAnchor.constraint(equalTo: scroll.contentLayoutGuide.topAnchor),
      chips.bottomAnchor.constraint(equalTo: scroll.contentLayoutGuide.bottomAnchor),
      chips.leadingAnchor.constraint(equalTo: scroll.contentLayoutGuide.leadingAnchor),
      chips.trailingAnchor.constraint(equalTo: scroll.contentLayoutGuide.trailingAnchor),
      chips.heightAnchor.constraint(equalTo: scroll.frameLayoutGuide.heightAnchor),
    ])
    stack.addArrangedSubview(scroll)
  }
}

final class FeedStatusCell: FeedCell {
  private let icon = UIImageView()
  private let text = UILabel()

  override func setup() {
    text.numberOfLines = 0
    icon.setContentHuggingPriority(.required, for: .horizontal)
    stack.addArrangedSubview(feedRow([icon, text], spacing: 8, alignment: .top))
  }

  override func render(_ row: FeedRow) {
    let tone = row.string("tone")
    let color = tone == "danger" ? theme.color("danger") : tone == "warning" ? theme.color("warning") : theme.color("foregroundMuted")
    icon.image = UIImage(systemName: tone == "danger" ? "xmark.octagon" : tone == "warning" ? "exclamationmark.triangle" : "info.circle")
    icon.tintColor = color
    text.font = theme.font(theme.small.size)
    text.textColor = color
    text.text = row.text?.value
  }
}

final class FeedSeparatorCell: FeedCell {
  private let text = UILabel()
  private let left = UIView()
  private let right = UIView()

  override func setup() {
    for line in [left, right] { line.heightAnchor.constraint(equalToConstant: 1).isActive = true }
    let line = feedRow([left, text, right], spacing: 10)
    left.widthAnchor.constraint(equalTo: right.widthAnchor).isActive = true
    text.setContentHuggingPriority(.required, for: .horizontal)
    stack.addArrangedSubview(line)
  }

  override func render(_ row: FeedRow) {
    text.text = row.string("label")
    text.font = theme.font(12, .medium)
    text.textColor = theme.color("foregroundMuted")
    left.backgroundColor = theme.color("separator")
    right.backgroundColor = theme.color("separator")
  }
}

/// The cell class registered for each kind.
func feedCellClass(_ kind: FeedKind) -> FeedCell.Type {
  switch kind {
  case .user: return FeedUserCell.self
  case .assistant: return FeedAssistantCell.self
  case .reasoning: return FeedReasoningCell.self
  case .tool: return FeedToolCell.self
  case .diff: return FeedDiffCell.self
  case .plan: return FeedPlanCell.self
  case .approval: return FeedApprovalCell.self
  case .subagent, .botActivity: return FeedWorkCell.self
  case .artifact: return FeedArtifactCell.self
  case .media: return FeedMediaCell.self
  case .status: return FeedStatusCell.self
  case .separator: return FeedSeparatorCell.self
  case .htmlRender, .mcpApp: return FeedWebViewCell.self
  }
}
#endif
