import ExpoModulesCore
import UIKit

private final class WorkspaceTabBar: UITabBar {
  var onContentLayout: ((CGRect) -> Void)?

  override func layoutSubviews() {
    super.layoutSubviews()
    // iOS 26.6 doesn't copy item identifiers onto its tab buttons; the bar holds no other controls.
    let identified = tabButtons(in: self) { $0.accessibilityIdentifier?.hasPrefix("workspace-tab-") == true }
    let buttons = identified.isEmpty ? tabButtons(in: self) { _ in true } : identified
    let row = buttons.reduce(CGRect.null) { $0.union(convert($1.bounds, from: $1)) }
    if !row.isNull { onContentLayout?(row) }
  }

  override func safeAreaInsetsDidChange() {
    super.safeAreaInsetsDidChange()
    invalidateIntrinsicContentSize()
  }

  private func tabButtons(in view: UIView, matching match: (UIView) -> Bool) -> [UIView] {
    view.subviews.filter { !$0.isHidden }.flatMap { subview in
      if subview is UIControl, match(subview) { return [subview] }
      return tabButtons(in: subview, matching: match)
    }
  }
}

final class GoatSidebarTabBarView: ExpoView, UITabBarDelegate {
  let onSelectionChange = EventDispatcher()
  let onCompose = EventDispatcher()

  private static func shouldUseLegacyRecessedBar() -> Bool {
    if GoatNativeControlsModule.isLegacyPreIos26PreviewEnabled {
      return true
    }
    if #available(iOS 26.0, *) {
      return false
    }
    return true
  }

  private let usesLegacyRecessedBar = GoatSidebarTabBarView.shouldUseLegacyRecessedBar()

  // iOS 26+ native Liquid Glass floating UITabBar
  private let tabBar = WorkspaceTabBar()
  private lazy var tabBarTrailing = tabBar.trailingAnchor.constraint(equalTo: trailingAnchor)
  private var itemsByTab: [String: UITabBarItem] = [:]

  // Pre-iOS 26 Recessed Precision opaque floating capsule bar
  private let legacyPillShadow = UIView()
  private let legacyPillSurface = UIView()
  private let legacyStack = UIStackView()
  private var legacyButtonsByTab: [String: UIButton] = [:]
  private let legacyComposeShadow = UIView()

  private let composeButton = UIButton(type: .system)
  private var iconByTab: [String: UIImage] = [:]
  private var selectedIconByTab: [String: UIImage] = [:]

  private static let tabLabels: [String: String] = [
    "bots": "Bots",
    "threads": "Threads",
    "inbox": "Inbox",
    "library": "Library",
    "pullRequests": "PRs",
    "usage": "Usage",
    "settings": "Settings",
  ]

  // Geometric SF Symbols matching NAVIGATION_TAB_ICONS (zero sparkles on any iOS version).
  private static let tabSymbols: [String: String] = [
    "bots": "bubble.left.and.bubble.right",
    "threads": "text.alignleft",
    "inbox": "tray",
    "library": "square.grid.2x2",
    "usage": "chart.bar.xaxis",
    "settings": "gearshape",
  ]

  var tabs = ["bots", "threads", "inbox", "library", "settings"] {
    didSet { if tabs != oldValue { updateItems() } }
  }
  var selectedTab = "bots" { didSet { updateSelection() } }
  var selectedColor: UIColor = .label {
    didSet {
      tabBar.tintColor = selectedColor
      applyLegacyTheme()
    }
  }
  var mutedColor: UIColor = .secondaryLabel {
    didSet {
      applyLegacyTheme()
    }
  }
  var barBackgroundColor: UIColor = .secondarySystemBackground {
    didSet { applyLegacyTheme() }
  }
  var barBorderColor: UIColor = .separator {
    didSet { applyLegacyTheme() }
  }
  var selectedFillColor: UIColor = .tertiarySystemFill {
    didSet { applyLegacyTheme() }
  }
  var compact = false {
    didSet {
      if usesLegacyRecessedBar {
        setNeedsLayout()
      } else {
        tabBarTrailing.constant = showsCompose ? (compact ? -64 : -76) : 0
        tabBar.setNeedsLayout()
      }
    }
  }
  var showsCompose = false {
    didSet {
      composeButton.isHidden = !showsCompose
      legacyComposeShadow.isHidden = !usesLegacyRecessedBar || !showsCompose
      if !usesLegacyRecessedBar {
        tabBarTrailing.constant = showsCompose ? (compact ? -64 : -76) : 0
        tabBar.setNeedsLayout()
      }
      setNeedsLayout()
    }
  }
  var appearance = "light" {
    didSet {
      overrideUserInterfaceStyle = appearance == "dark" ? .dark : .light
      applyLegacyTheme()
    }
  }

  required init(appContext: AppContext? = nil) {
    super.init(appContext: appContext)
    prepareIcons()
    if usesLegacyRecessedBar {
      setupLegacyRecessedBar()
    } else {
      setupLiquidGlassBar()
    }
    updateItems()
  }

  private func setupLiquidGlassBar() {
    tabBar.itemPositioning = .fill
    tabBar.tintColor = selectedColor
    // iPad's regular bar uses a compressed inline row even with fill positioning.
    // This floating sidebar control needs the same full-size items as a phone bar.
    if #available(iOS 17.0, *) {
      tabBar.traitOverrides.horizontalSizeClass = .compact
    }
    tabBar.delegate = self
    tabBar.translatesAutoresizingMaskIntoConstraints = false
    addSubview(tabBar)
    NSLayoutConstraint.activate([
      tabBar.leadingAnchor.constraint(equalTo: leadingAnchor),
      tabBarTrailing,
      tabBar.bottomAnchor.constraint(equalTo: bottomAnchor),
    ])
    // UIKit's floating row changes with window geometry. Follow its laid-out items
    // instead of estimating their position from a second set of safe-area updates.
    tabBar.onContentLayout = { [weak self] frame in self?.layoutCompose(alongside: frame) }
    composeButton.accessibilityLabel = "New chat"
    composeButton.addAction(UIAction { [weak self] _ in self?.onCompose() }, for: .touchUpInside)
    composeButton.isHidden = true
    addSubview(composeButton)
    configureCompose()
    prepareItems()
  }

  private func setupLegacyRecessedBar() {
    legacyPillShadow.backgroundColor = .clear
    legacyPillShadow.layer.masksToBounds = false
    addSubview(legacyPillShadow)

    legacyPillSurface.layer.masksToBounds = true
    legacyPillSurface.layer.cornerCurve = .continuous
    legacyPillShadow.addSubview(legacyPillSurface)

    legacyStack.axis = .horizontal
    legacyStack.alignment = .fill
    legacyStack.distribution = .fillEqually
    legacyStack.spacing = 2
    legacyPillSurface.addSubview(legacyStack)

    legacyComposeShadow.backgroundColor = .clear
    legacyComposeShadow.layer.masksToBounds = false
    legacyComposeShadow.isHidden = true
    addSubview(legacyComposeShadow)

    composeButton.accessibilityLabel = "New chat"
    composeButton.addAction(UIAction { [weak self] _ in self?.onCompose() }, for: .touchUpInside)
    composeButton.isHidden = true
    composeButton.layer.masksToBounds = true
    composeButton.layer.cornerCurve = .continuous
    legacyComposeShadow.addSubview(composeButton)

    configureCompose()
    applyLegacyTheme()
  }

  private func configureCompose() {
    if usesLegacyRecessedBar {
      composeButton.configuration = nil
      composeButton.setImage(tabIcon(UIImage(systemName: "square.and.pencil")), for: .normal)
      composeButton.tintColor = selectedColor
      composeButton.backgroundColor = barBackgroundColor
      return
    }
    var configuration: UIButton.Configuration
    if #available(iOS 26.0, *) {
      configuration = .glass()
    } else {
      configuration = .plain()
    }
    configuration.cornerStyle = .capsule
    configuration.baseForegroundColor = selectedColor
    configuration.image = tabIcon(UIImage(systemName: "square.and.pencil"))
    composeButton.configuration = configuration
  }

  private func prepareIcons() {
    let iconBundle = Bundle(for: Self.self)
      .url(forResource: "GoatNativeControlIcons", withExtension: "bundle")
      .flatMap(Bundle.init(url:))
    let pullRequestIcon = UIImage(named: "pull-request", in: iconBundle, compatibleWith: nil)?
      .withRenderingMode(.alwaysTemplate)
    for tab in Self.tabLabels.keys {
      let rawIcon = tab == "pullRequests"
        ? pullRequestIcon
        : UIImage(systemName: Self.tabSymbols[tab] ?? "circle")
      if let rendered = tabIcon(rawIcon) {
        iconByTab[tab] = rendered
      }
      if tab == "inbox", let selected = tabIcon(UIImage(systemName: "tray.fill")) {
        selectedIconByTab[tab] = selected
      }
    }
  }

  private func prepareItems() {
    for (tab, label) in Self.tabLabels {
      let item = UITabBarItem(title: nil, image: iconByTab[tab], tag: 0)
      item.accessibilityLabel = label
      item.accessibilityIdentifier = "workspace-tab-\(tab)"
      if let selectedImage = selectedIconByTab[tab] {
        item.selectedImage = selectedImage
      }
      itemsByTab[tab] = item
    }
  }

  private func updateItems() {
    if usesLegacyRecessedBar {
      for view in legacyStack.arrangedSubviews {
        legacyStack.removeArrangedSubview(view)
        view.removeFromSuperview()
      }
      legacyButtonsByTab.removeAll()
      for tab in tabs {
        guard let label = Self.tabLabels[tab] else { continue }
        let button = UIButton(type: .custom)
        button.accessibilityLabel = label
        button.accessibilityIdentifier = "workspace-tab-\(tab)"
        button.layer.cornerCurve = .continuous
        button.layer.cornerRadius = 22
        button.contentHorizontalAlignment = .center
        button.contentVerticalAlignment = .center
        button.addAction(UIAction { [weak self] _ in
          self?.onSelectionChange(["tab": tab])
        }, for: .touchUpInside)
        legacyButtonsByTab[tab] = button
        legacyStack.addArrangedSubview(button)
      }
      applyLegacyTheme()
      setNeedsLayout()
      return
    }
    tabBar.items = tabs.enumerated().compactMap { index, tab in
      guard let item = itemsByTab[tab] else { return nil }
      item.tag = index
      return item
    }
    updateSelection()
  }

  private func applyLegacyTheme() {
    guard usesLegacyRecessedBar else { return }
    let isDark = appearance == "dark"
    let hairline = 1.0 / max(traitCollection.displayScale, 1.0)
    let resolvedBg = barBackgroundColor.resolvedColor(with: traitCollection)
    let resolvedBorder = barBorderColor.resolvedColor(with: traitCollection)
    let resolvedSelected = selectedColor.resolvedColor(with: traitCollection)
    let resolvedMuted = mutedColor.resolvedColor(with: traitCollection)
    let resolvedFill = selectedFillColor.resolvedColor(with: traitCollection)

    legacyPillSurface.backgroundColor = resolvedBg
    legacyPillSurface.layer.borderWidth = hairline
    legacyPillSurface.layer.borderColor = resolvedBorder.cgColor

    legacyPillShadow.layer.shadowColor = UIColor.black.cgColor
    legacyPillShadow.layer.shadowOpacity = isDark ? 0.38 : 0.09
    legacyPillShadow.layer.shadowRadius = isDark ? 14 : 10
    legacyPillShadow.layer.shadowOffset = CGSize(width: 0, height: isDark ? 6 : 4)

    composeButton.backgroundColor = resolvedBg
    composeButton.tintColor = resolvedSelected
    composeButton.layer.borderWidth = hairline
    composeButton.layer.borderColor = resolvedBorder.cgColor

    legacyComposeShadow.layer.shadowColor = UIColor.black.cgColor
    legacyComposeShadow.layer.shadowOpacity = isDark ? 0.38 : 0.09
    legacyComposeShadow.layer.shadowRadius = isDark ? 14 : 10
    legacyComposeShadow.layer.shadowOffset = CGSize(width: 0, height: isDark ? 6 : 4)

    for (tab, button) in legacyButtonsByTab {
      let isSelected = tab == selectedTab
      button.backgroundColor = isSelected ? resolvedFill : .clear
      button.tintColor = isSelected ? resolvedSelected : resolvedMuted
      let icon = (isSelected ? selectedIconByTab[tab] : nil) ?? iconByTab[tab]
      button.setImage(icon, for: .normal)
      button.accessibilityTraits = isSelected ? [.button, .selected] : [.button]
    }
  }

  override func layoutSubviews() {
    super.layoutSubviews()
    guard usesLegacyRecessedBar, bounds.width > 0, bounds.height > 0 else { return }
    let pillHeight: CGFloat = 56
    let composeSize: CGFloat = 52
    let composeGap: CGFloat = 10
    let horizontalMargin: CGFloat = 12
    let pillInset: CGFloat = 6
    let bottomOffset = max(safeAreaInsets.bottom, 12) + 8
    let availableWidth = max(0, bounds.width - horizontalMargin * 2)
    let tabCount = CGFloat(max(legacyButtonsByTab.count, 1))
    let reservedForCompose = showsCompose ? (composeSize + composeGap) : 0
    let maxPillWidth = max(0, availableWidth - reservedForCompose)
    let defaultSpacing: CGFloat = 2
    let minWidthWithSpacing =
      tabCount * 44 + pillInset * 2 + max(0, tabCount - 1) * defaultSpacing
    let spacing: CGFloat = minWidthWithSpacing <= maxPillWidth ? defaultSpacing : 0
    legacyStack.spacing = spacing
    let minPillWidth = tabCount * 44 + pillInset * 2 + max(0, tabCount - 1) * spacing
    let preferredPillWidth = tabCount * 54 + pillInset * 2 + max(0, tabCount - 1) * spacing
    let pillWidth = min(maxPillWidth, max(min(minPillWidth, maxPillWidth), preferredPillWidth))
    let totalWidth = pillWidth + reservedForCompose
    let startX = max(horizontalMargin, floor((bounds.width - totalWidth) / 2))
    let pillY = max(0, bounds.height - bottomOffset - pillHeight)

    let pillFrame = CGRect(x: startX, y: pillY, width: pillWidth, height: pillHeight)
    legacyPillShadow.frame = pillFrame
    legacyPillShadow.layer.shadowPath = UIBezierPath(roundedRect: legacyPillShadow.bounds, cornerRadius: pillHeight / 2).cgPath
    legacyPillSurface.frame = legacyPillShadow.bounds
    legacyPillSurface.layer.cornerRadius = pillHeight / 2
    legacyStack.frame = legacyPillSurface.bounds.insetBy(dx: pillInset, dy: pillInset)

    if showsCompose {
      let composeFrame = CGRect(
        x: pillFrame.maxX + composeGap,
        y: pillFrame.midY - composeSize / 2,
        width: composeSize,
        height: composeSize
      )
      legacyComposeShadow.frame = composeFrame
      legacyComposeShadow.layer.shadowPath = UIBezierPath(roundedRect: legacyComposeShadow.bounds, cornerRadius: composeSize / 2).cgPath
      composeButton.frame = legacyComposeShadow.bounds
      composeButton.layer.cornerRadius = composeSize / 2
    }
  }

  private func layoutCompose(alongside frame: CGRect) {
    guard !usesLegacyRecessedBar, showsCompose, frame.height > 0 else { return }
    let row = convert(frame, from: tabBar)
    let size = row.height + 8
    composeButton.frame = CGRect(x: row.maxX + 16, y: row.midY - size / 2, width: size, height: size)
  }

  override func hitTest(_ point: CGPoint, with event: UIEvent?) -> UIView? {
    if usesLegacyRecessedBar {
      if showsCompose,
         let target = composeButton.hitTest(convert(point, to: composeButton), with: event) {
        return target
      }
      return legacyPillSurface.hitTest(convert(point, to: legacyPillSurface), with: event)
    }
    if showsCompose, let target = composeButton.hitTest(convert(point, to: composeButton), with: event) {
      return target
    }
    return tabBar.hitTest(convert(point, to: tabBar), with: event)
  }

  override func safeAreaInsetsDidChange() {
    super.safeAreaInsetsDidChange()
    if usesLegacyRecessedBar {
      setNeedsLayout()
    }
  }

  override func didMoveToWindow() {
    super.didMoveToWindow()
    updateSelection()
    if usesLegacyRecessedBar {
      applyLegacyTheme()
    }
  }

  // Give symbols and bitmap assets the same image box; UIKit otherwise scales symbols independently.
  private func tabIcon(_ image: UIImage?) -> UIImage? {
    guard let image else { return nil }
    let canvas = CGSize(width: 28, height: 28)
    let scale = min(24 / image.size.width, 24 / image.size.height)
    let size = CGSize(width: image.size.width * scale, height: image.size.height * scale)
    return UIGraphicsImageRenderer(size: canvas).image { _ in
      image.draw(in: CGRect(x: (canvas.width - size.width) / 2, y: (canvas.height - size.height) / 2, width: size.width, height: size.height))
    }.withRenderingMode(.alwaysTemplate)
  }

  private func updateSelection() {
    if usesLegacyRecessedBar {
      applyLegacyTheme()
      return
    }
    guard let item = itemsByTab[selectedTab], tabBar.items?.contains(item) == true else { return }
    guard tabBar.selectedItem !== item else { return }
    tabBar.selectedItem = item
  }

  func tabBar(_ tabBar: UITabBar, didSelect item: UITabBarItem) {
    guard tabs.indices.contains(item.tag) else { return }
    onSelectionChange(["tab": tabs[item.tag]])
  }
}
