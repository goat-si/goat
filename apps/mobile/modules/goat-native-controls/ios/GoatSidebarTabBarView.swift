import ExpoModulesCore
import UIKit

private final class WorkspaceTabBar: UITabBar {
  var onContentLayout: ((CGRect, CGFloat, CGFloat) -> Void)?

  override func layoutSubviews() {
    super.layoutSubviews()
    // iOS 26.6 doesn't copy item identifiers onto its tab buttons; the bar holds no other controls.
    let identified = tabButtons(in: self) { $0.accessibilityIdentifier?.hasPrefix("workspace-tab-") == true }
    let buttons = identified.isEmpty ? tabButtons(in: self) { _ in true } : identified
    let row = buttons.reduce(CGRect.null) { $0.union(convert($1.bounds, from: $1)) }
    if !row.isNull {
      let minButtonWidth = buttons.map(\.bounds.width).min() ?? row.width
      let minButtonHeight = buttons.map(\.bounds.height).min() ?? row.height
      onContentLayout?(row, minButtonWidth, minButtonHeight)
    }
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

struct SidebarTabBarLayoutMetrics: Equatable {
  static let minTouchTarget: CGFloat = 44
  static let pillHeight: CGFloat = 56
  static let standardComposeSize: CGFloat = 52
  static let compactComposeSize: CGFloat = 44
  static let standardComposeGap: CGFloat = 10
  static let minComposeGap: CGFloat = 4
  static let standardHorizontalMargin: CGFloat = 12
  static let minHorizontalMargin: CGFloat = 4
  static let standardPillInsetX: CGFloat = 6
  static let minPillInsetX: CGFloat = 2
  static let pillInsetY: CGFloat = 6
  static let defaultSpacing: CGFloat = 2
  static let preferredTabWidth: CGFloat = 54
  static let liquidGlassExtraInset: CGFloat = 16

  let pillFrame: CGRect
  let composeFrame: CGRect?
  let showsComposeButton: Bool
  let pillInsetX: CGFloat
  let pillInsetY: CGFloat
  let spacing: CGFloat
  let tabButtonWidth: CGFloat
  let tabButtonHeight: CGFloat
  let contentWidth: CGFloat
  let scrollEnabled: Bool

  static func standardMinimumWidth(tabCount: Int, showsCompose: Bool) -> CGFloat {
    let count = CGFloat(max(tabCount, 1))
    let composeReserve: CGFloat = showsCompose ? (standardComposeSize + standardComposeGap) : 0
    return count * minTouchTarget
      + standardPillInsetX * 2
      + standardHorizontalMargin * 2
      + composeReserve
  }

  static func liquidGlassMinimumWidth(tabCount: Int, showsCompose: Bool, compact: Bool) -> CGFloat {
    let count = CGFloat(max(tabCount, 1))
    let composeReserve: CGFloat = showsCompose ? (compact ? 64 : 76) : 0
    return max(
      standardMinimumWidth(tabCount: tabCount, showsCompose: showsCompose),
      count * minTouchTarget + composeReserve + liquidGlassExtraInset
    )
  }

  static func compute(
    boundsWidth: CGFloat,
    boundsHeight: CGFloat,
    safeAreaBottom: CGFloat,
    tabCount: Int,
    showsCompose: Bool
  ) -> SidebarTabBarLayoutMetrics {
    let count = CGFloat(max(tabCount, 1))
    let bottomOffset = max(safeAreaBottom, 12) + 8
    let pillY = max(0, boundsHeight - bottomOffset - pillHeight)
    let tabButtonHeight = pillHeight - pillInsetY * 2
    let standardMinWidth = standardMinimumWidth(tabCount: tabCount, showsCompose: showsCompose)
    let effectiveWidth = floor(max(0, boundsWidth))

    if effectiveWidth >= standardMinWidth {
      let horizontalMargin = standardHorizontalMargin
      let pillInsetX = standardPillInsetX
      let composeSize = standardComposeSize
      let composeGap = standardComposeGap
      let availableWidth = max(0, boundsWidth - horizontalMargin * 2)
      let reservedForCompose: CGFloat = showsCompose ? (composeSize + composeGap) : 0
      let maxPillWidth = max(0, availableWidth - reservedForCompose)
      let minWidthWithSpacing =
        count * minTouchTarget + pillInsetX * 2 + max(0, count - 1) * defaultSpacing
      let spacing: CGFloat = minWidthWithSpacing <= maxPillWidth ? defaultSpacing : 0
      let minPillWidth = count * minTouchTarget + pillInsetX * 2 + max(0, count - 1) * spacing
      let preferredPillWidth =
        count * preferredTabWidth + pillInsetX * 2 + max(0, count - 1) * spacing
      let pillWidth = min(maxPillWidth, max(min(minPillWidth, maxPillWidth), preferredPillWidth))
      let totalWidth = pillWidth + reservedForCompose
      let startX = max(horizontalMargin, floor((boundsWidth - totalWidth) / 2))
      let pillFrame = CGRect(x: startX, y: pillY, width: pillWidth, height: pillHeight)
      let composeFrame: CGRect? = showsCompose
        ? CGRect(
            x: pillFrame.maxX + composeGap,
            y: pillFrame.midY - composeSize / 2,
            width: composeSize,
            height: composeSize
          )
        : nil
      let innerWidth = max(0, pillWidth - pillInsetX * 2 - max(0, count - 1) * spacing)
      return SidebarTabBarLayoutMetrics(
        pillFrame: pillFrame,
        composeFrame: composeFrame,
        showsComposeButton: showsCompose,
        pillInsetX: pillInsetX,
        pillInsetY: pillInsetY,
        spacing: spacing,
        tabButtonWidth: innerWidth / count,
        tabButtonHeight: tabButtonHeight,
        contentWidth: pillWidth,
        scrollEnabled: false
      )
    }

    // Narrow host (< standardMinWidth, e.g. < 318pt for 5 tabs + Compose):
    // compress outer margins, pill horizontal inset, compose gap and compose diameter (never < 44pt)
    // first so all tabs remain visible at >= 44pt without scrolling down to 280pt; below that,
    // keep every tab button strictly 44x44pt inside a horizontally scrollable pill.
    var deficit = max(0, standardMinWidth - effectiveWidth)
    let marginCut = min(standardHorizontalMargin - minHorizontalMargin, ceil(deficit / 2))
    let horizontalMargin = standardHorizontalMargin - marginCut
    deficit = max(0, deficit - marginCut * 2)

    let insetCut = min(standardPillInsetX - minPillInsetX, ceil(deficit / 2))
    let pillInsetX = standardPillInsetX - insetCut
    deficit = max(0, deficit - insetCut * 2)

    var composeGap = standardComposeGap
    var composeSize = standardComposeSize
    if showsCompose {
      let gapCut = min(standardComposeGap - minComposeGap, ceil(deficit))
      composeGap -= gapCut
      deficit = max(0, deficit - gapCut)

      let sizeCut = min(standardComposeSize - compactComposeSize, ceil(deficit))
      composeSize -= sizeCut
    }

    let availableWidth = max(0, effectiveWidth - horizontalMargin * 2)
    let minSingleTabPill = minTouchTarget + pillInsetX * 2
    let canShowCompose =
      showsCompose && (availableWidth - (composeSize + composeGap) >= minSingleTabPill)
    let reservedForCompose: CGFloat = canShowCompose ? (composeSize + composeGap) : 0
    let maxPillWidth = max(0, availableWidth - reservedForCompose)
    let requiredPillWidth = count * minTouchTarget + pillInsetX * 2
    let scrollEnabled = requiredPillWidth > maxPillWidth
    let pillWidth = scrollEnabled
      ? maxPillWidth
      : min(maxPillWidth, max(requiredPillWidth, count * preferredTabWidth + pillInsetX * 2))
    let contentWidth = scrollEnabled ? requiredPillWidth : pillWidth
    let tabButtonWidth = scrollEnabled
      ? minTouchTarget
      : max(minTouchTarget, (pillWidth - pillInsetX * 2) / count)
    let totalWidth = pillWidth + reservedForCompose
    let startX = max(horizontalMargin, floor((effectiveWidth - totalWidth) / 2))
    let pillFrame = CGRect(x: startX, y: pillY, width: pillWidth, height: pillHeight)
    let composeFrame: CGRect? = canShowCompose
      ? CGRect(
          x: pillFrame.maxX + composeGap,
          y: pillFrame.midY - composeSize / 2,
          width: composeSize,
          height: composeSize
        )
      : nil

    return SidebarTabBarLayoutMetrics(
      pillFrame: pillFrame,
      composeFrame: composeFrame,
      showsComposeButton: canShowCompose,
      pillInsetX: pillInsetX,
      pillInsetY: pillInsetY,
      spacing: 0,
      tabButtonWidth: tabButtonWidth,
      tabButtonHeight: tabButtonHeight,
      contentWidth: contentWidth,
      scrollEnabled: scrollEnabled
    )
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
  private var isNarrowGlassFallbackActive = false
  private var glassLayoutInsufficientWidth: CGFloat?
  private var recessedBarConfigured = false
  private var usesRecessedPresentation: Bool { usesLegacyRecessedBar || isNarrowGlassFallbackActive }
  private var lastScrollSyncKey: (tab: String, width: CGFloat, scrollEnabled: Bool)?

  // iOS 26+ native Liquid Glass floating UITabBar
  private let tabBar = WorkspaceTabBar()
  private lazy var tabBarTrailing = tabBar.trailingAnchor.constraint(equalTo: trailingAnchor)
  private var itemsByTab: [String: UITabBarItem] = [:]
  private let glassComposeButton = UIButton(type: .system)

  // Pre-iOS 26 (and narrow-host <44pt fallback) Recessed Precision opaque floating capsule bar
  private let legacyPillShadow = UIView()
  private let legacyPillSurface = UIView()
  private let legacyScrollView = UIScrollView()
  private let legacyStack = UIStackView()
  private var legacyButtonsByTab: [String: UIButton] = [:]
  private let legacyComposeShadow = UIView()
  private let legacyComposeButton = UIButton(type: .system)
  private var lastLayoutMetrics: SidebarTabBarLayoutMetrics?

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
      if !usesLegacyRecessedBar {
        configureGlassCompose()
      }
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
      glassLayoutInsufficientWidth = nil
      if !usesLegacyRecessedBar {
        updateGlassTrailingConstraint()
        tabBar.setNeedsLayout()
      }
      setNeedsLayout()
    }
  }
  var showsCompose = false {
    didSet {
      glassLayoutInsufficientWidth = nil
      if !usesLegacyRecessedBar {
        glassComposeButton.isHidden = usesRecessedPresentation || !showsCompose
        updateGlassTrailingConstraint()
        tabBar.setNeedsLayout()
      }
      if recessedBarConfigured {
        legacyComposeButton.isHidden = !usesRecessedPresentation || !showsCompose
        legacyComposeShadow.isHidden = !usesRecessedPresentation || !showsCompose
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
      setupLegacyRecessedBarIfNeeded()
    } else {
      setupLiquidGlassBar()
    }
    updateItems()
  }

  private func resolvedGlassTrailingConstant() -> CGFloat {
    showsCompose ? (compact ? -64 : -76) : 0
  }

  private func updateGlassTrailingConstraint() {
    guard !usesLegacyRecessedBar else { return }
    let next = resolvedGlassTrailingConstant()
    if tabBarTrailing.constant != next {
      tabBarTrailing.constant = next
    }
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
    tabBar.onContentLayout = { [weak self] frame, minButtonWidth, minButtonHeight in
      self?.handleGlassContentLayout(
        frame: frame,
        minButtonWidth: minButtonWidth,
        minButtonHeight: minButtonHeight
      )
    }
    glassComposeButton.accessibilityLabel = "New chat"
    glassComposeButton.addAction(UIAction { [weak self] _ in self?.onCompose() }, for: .touchUpInside)
    glassComposeButton.isHidden = true
    addSubview(glassComposeButton)
    configureGlassCompose()
    prepareItems()
  }

  private func setupLegacyRecessedBarIfNeeded() {
    guard !recessedBarConfigured else { return }
    recessedBarConfigured = true

    legacyPillShadow.backgroundColor = .clear
    legacyPillShadow.layer.masksToBounds = false
    legacyPillShadow.isHidden = !usesRecessedPresentation
    addSubview(legacyPillShadow)

    legacyPillSurface.layer.masksToBounds = true
    legacyPillSurface.layer.cornerCurve = .continuous
    legacyPillShadow.addSubview(legacyPillSurface)

    legacyScrollView.showsHorizontalScrollIndicator = false
    legacyScrollView.showsVerticalScrollIndicator = false
    legacyScrollView.bounces = true
    legacyScrollView.alwaysBounceHorizontal = false
    legacyScrollView.alwaysBounceVertical = false
    legacyScrollView.contentInsetAdjustmentBehavior = .never
    legacyScrollView.isScrollEnabled = false
    legacyPillSurface.addSubview(legacyScrollView)

    legacyStack.axis = .horizontal
    legacyStack.alignment = .fill
    legacyStack.distribution = .fillEqually
    legacyStack.spacing = SidebarTabBarLayoutMetrics.defaultSpacing
    legacyScrollView.addSubview(legacyStack)

    legacyComposeShadow.backgroundColor = .clear
    legacyComposeShadow.layer.masksToBounds = false
    legacyComposeShadow.isHidden = !usesRecessedPresentation || !showsCompose
    addSubview(legacyComposeShadow)

    legacyComposeButton.accessibilityLabel = "New chat"
    legacyComposeButton.addAction(UIAction { [weak self] _ in self?.onCompose() }, for: .touchUpInside)
    legacyComposeButton.isHidden = !usesRecessedPresentation || !showsCompose
    legacyComposeButton.layer.masksToBounds = true
    legacyComposeButton.layer.cornerCurve = .continuous
    legacyComposeShadow.addSubview(legacyComposeButton)

    configureLegacyCompose()
    rebuildLegacyButtons()
    applyLegacyTheme()
  }

  private func configureLegacyCompose() {
    legacyComposeButton.configuration = nil
    legacyComposeButton.setImage(tabIcon(UIImage(systemName: "square.and.pencil")), for: .normal)
    legacyComposeButton.tintColor = selectedColor
    legacyComposeButton.backgroundColor = barBackgroundColor
  }

  private func configureGlassCompose() {
    var configuration: UIButton.Configuration
    if #available(iOS 26.0, *) {
      configuration = .glass()
    } else {
      configuration = .plain()
    }
    configuration.cornerStyle = .capsule
    configuration.baseForegroundColor = selectedColor
    configuration.image = tabIcon(UIImage(systemName: "square.and.pencil"))
    glassComposeButton.configuration = configuration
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

  private func rebuildLegacyButtons() {
    guard recessedBarConfigured else { return }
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
  }

  private func updateItems() {
    glassLayoutInsufficientWidth = nil
    if recessedBarConfigured {
      rebuildLegacyButtons()
      applyLegacyTheme()
    }
    if !usesLegacyRecessedBar {
      tabBar.items = tabs.enumerated().compactMap { index, tab in
        guard let item = itemsByTab[tab] else { return nil }
        item.tag = index
        return item
      }
    }
    updateSelection()
    setNeedsLayout()
  }

  private func applyLegacyTheme() {
    guard recessedBarConfigured else { return }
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

    legacyComposeButton.backgroundColor = resolvedBg
    legacyComposeButton.tintColor = resolvedSelected
    legacyComposeButton.layer.borderWidth = hairline
    legacyComposeButton.layer.borderColor = resolvedBorder.cgColor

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

  private func syncGlassFallbackModeForCurrentWidth() {
    guard !usesLegacyRecessedBar, bounds.width > 0 else { return }
    let widthKey = floor(bounds.width)
    if let insufficient = glassLayoutInsufficientWidth, widthKey > insufficient {
      glassLayoutInsufficientWidth = nil
    }
    let needsFallbackByWidth = widthKey < SidebarTabBarLayoutMetrics.liquidGlassMinimumWidth(
      tabCount: tabs.count,
      showsCompose: showsCompose,
      compact: compact
    )
    let shouldFallback = needsFallbackByWidth || glassLayoutInsufficientWidth != nil
    if shouldFallback && !recessedBarConfigured {
      setupLegacyRecessedBarIfNeeded()
    }
    if shouldFallback != isNarrowGlassFallbackActive {
      isNarrowGlassFallbackActive = shouldFallback
    }
    tabBar.isHidden = shouldFallback
    glassComposeButton.isHidden = shouldFallback || !showsCompose
    if recessedBarConfigured {
      legacyPillShadow.isHidden = !shouldFallback
      if !shouldFallback {
        legacyComposeShadow.isHidden = true
        legacyComposeButton.isHidden = true
      }
    }
  }

  private func syncSelectedTabScrollPosition(animated: Bool, force: Bool = false) {
    guard recessedBarConfigured, usesRecessedPresentation else { return }
    let widthKey = floor(bounds.width)
    let syncKey = (tab: selectedTab, width: widthKey, scrollEnabled: legacyScrollView.isScrollEnabled)
    if !force, let previous = lastScrollSyncKey, previous == syncKey {
      return
    }
    lastScrollSyncKey = syncKey
    guard legacyScrollView.isScrollEnabled else {
      if legacyScrollView.contentOffset != .zero {
        legacyScrollView.setContentOffset(.zero, animated: false)
      }
      return
    }
    guard let button = legacyButtonsByTab[selectedTab] else { return }
    legacyStack.layoutIfNeeded()
    let targetRect = legacyScrollView.convert(button.bounds, from: button)
      .insetBy(dx: -(lastLayoutMetrics?.pillInsetX ?? SidebarTabBarLayoutMetrics.minPillInsetX), dy: 0)
    legacyScrollView.scrollRectToVisible(targetRect, animated: animated)
  }

  override func layoutSubviews() {
    if !usesLegacyRecessedBar {
      syncGlassFallbackModeForCurrentWidth()
      updateGlassTrailingConstraint()
    }
    super.layoutSubviews()
    guard usesRecessedPresentation, bounds.width > 0, bounds.height > 0 else { return }
    setupLegacyRecessedBarIfNeeded()
    let metrics = SidebarTabBarLayoutMetrics.compute(
      boundsWidth: bounds.width,
      boundsHeight: bounds.height,
      safeAreaBottom: safeAreaInsets.bottom,
      tabCount: max(legacyButtonsByTab.count, 1),
      showsCompose: showsCompose
    )
    lastLayoutMetrics = metrics

    legacyPillShadow.isHidden = false
    legacyPillShadow.frame = metrics.pillFrame
    legacyPillShadow.layer.shadowPath = UIBezierPath(
      roundedRect: legacyPillShadow.bounds,
      cornerRadius: SidebarTabBarLayoutMetrics.pillHeight / 2
    ).cgPath
    legacyPillSurface.frame = legacyPillShadow.bounds
    legacyPillSurface.layer.cornerRadius = SidebarTabBarLayoutMetrics.pillHeight / 2

    legacyScrollView.frame = legacyPillSurface.bounds
    legacyScrollView.isScrollEnabled = metrics.scrollEnabled
    legacyScrollView.contentSize = CGSize(
      width: metrics.contentWidth,
      height: SidebarTabBarLayoutMetrics.pillHeight
    )

    legacyStack.spacing = metrics.spacing
    legacyStack.frame = CGRect(
      x: metrics.pillInsetX,
      y: metrics.pillInsetY,
      width: max(0, metrics.contentWidth - metrics.pillInsetX * 2),
      height: metrics.tabButtonHeight
    )
    legacyStack.layoutIfNeeded()

    if let composeFrame = metrics.composeFrame, metrics.showsComposeButton {
      legacyComposeShadow.isHidden = false
      legacyComposeButton.isHidden = false
      legacyComposeShadow.frame = composeFrame
      legacyComposeShadow.layer.shadowPath = UIBezierPath(
        roundedRect: legacyComposeShadow.bounds,
        cornerRadius: composeFrame.height / 2
      ).cgPath
      legacyComposeButton.frame = legacyComposeShadow.bounds
      legacyComposeButton.layer.cornerRadius = composeFrame.height / 2
    } else {
      legacyComposeShadow.isHidden = true
      legacyComposeButton.isHidden = true
    }

    syncSelectedTabScrollPosition(animated: false)
  }

  internal func handleGlassContentLayout(
    frame: CGRect,
    minButtonWidth: CGFloat,
    minButtonHeight: CGFloat
  ) {
    guard !usesRecessedPresentation, frame.height > 0, bounds.width > 0 else { return }
    let row = convert(frame, from: tabBar)
    let buttonsTooSmall =
      minButtonWidth < SidebarTabBarLayoutMetrics.minTouchTarget ||
      minButtonHeight < SidebarTabBarLayoutMetrics.minTouchTarget
    let requiredComposeRoom =
      SidebarTabBarLayoutMetrics.minComposeGap + SidebarTabBarLayoutMetrics.minTouchTarget + 4
    let composeLacksRoom = showsCompose && (bounds.width - row.maxX < requiredComposeRoom)

    if buttonsTooSmall || composeLacksRoom {
      glassLayoutInsufficientWidth = floor(bounds.width)
      syncGlassFallbackModeForCurrentWidth()
      setNeedsLayout()
      layoutIfNeeded()
      return
    }

    guard showsCompose else { return }
    let defaultSize = max(SidebarTabBarLayoutMetrics.minTouchTarget, row.height + 8)
    let trailingSpace = bounds.width - row.maxX - SidebarTabBarLayoutMetrics.minComposeGap - 4
    let size = max(
      SidebarTabBarLayoutMetrics.minTouchTarget,
      min(defaultSize, trailingSpace)
    )
    let gap: CGFloat = bounds.width >= row.maxX + 16 + size + 4
      ? 16
      : max(SidebarTabBarLayoutMetrics.minComposeGap, bounds.width - row.maxX - size - 4)
    let x = min(
      row.maxX + gap,
      max(row.maxX + SidebarTabBarLayoutMetrics.minComposeGap, bounds.width - size - 4)
    )
    glassComposeButton.frame = CGRect(x: x, y: row.midY - size / 2, width: size, height: size)
  }

  override func hitTest(_ point: CGPoint, with event: UIEvent?) -> UIView? {
    if usesRecessedPresentation {
      if !legacyComposeShadow.isHidden,
         !legacyComposeButton.isHidden,
         let target = legacyComposeButton.hitTest(convert(point, to: legacyComposeButton), with: event) {
        return target
      }
      return legacyPillSurface.hitTest(convert(point, to: legacyPillSurface), with: event)
    }
    if showsCompose,
       !glassComposeButton.isHidden,
       let target = glassComposeButton.hitTest(convert(point, to: glassComposeButton), with: event) {
      return target
    }
    return tabBar.hitTest(convert(point, to: tabBar), with: event)
  }

  override func safeAreaInsetsDidChange() {
    super.safeAreaInsetsDidChange()
    if usesRecessedPresentation {
      setNeedsLayout()
    }
  }

  override func didMoveToWindow() {
    super.didMoveToWindow()
    updateSelection()
    if recessedBarConfigured {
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
    if recessedBarConfigured {
      applyLegacyTheme()
      syncSelectedTabScrollPosition(animated: window != nil, force: true)
    }
    if !usesLegacyRecessedBar,
       let item = itemsByTab[selectedTab],
       tabBar.items?.contains(item) == true,
       tabBar.selectedItem !== item {
      tabBar.selectedItem = item
    }
  }

  func tabBar(_ tabBar: UITabBar, didSelect item: UITabBarItem) {
    guard tabs.indices.contains(item.tag) else { return }
    onSelectionChange(["tab": tabs[item.tag]])
  }
}
