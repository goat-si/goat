import Foundation
import UIKit

private func check(_ condition: @autoclosure () -> Bool, _ message: String) {
  if !condition() {
    fputs("FAIL: \(message)\n", stderr)
    exit(1)
  }
}

private func findButtons(in root: UIView) -> [UIButton] {
  var out: [UIButton] = []
  for sub in root.subviews {
    if let button = sub as? UIButton {
      out.append(button)
    }
    out.append(contentsOf: findButtons(in: sub))
  }
  return out
}

private func findScrollView(in root: UIView) -> UIScrollView? {
  for sub in root.subviews {
    if let scroll = sub as? UIScrollView { return scroll }
    if let found = findScrollView(in: sub) { return found }
  }
  return nil
}

@MainActor
private func runAllTests() {
  // 1. Standard >= 318pt geometry preservation (5 tabs + Compose).
  let std318 = SidebarTabBarLayoutMetrics.compute(
    boundsWidth: 318,
    boundsHeight: 128,
    safeAreaBottom: 20,
    tabCount: 5,
    showsCompose: true
  )
  check(!std318.scrollEnabled, "318pt must not scroll")
  check(std318.pillInsetX == 6, "318pt preserves pillInsetX=6")
  check(std318.spacing == 0, "318pt uses spacing=0")
  check(std318.tabButtonWidth == 44, "318pt gives 44pt buttons (got \(std318.tabButtonWidth))")
  check(std318.tabButtonHeight == 44, "318pt gives 44pt height")
  check(std318.composeFrame?.width == 52 && std318.composeFrame?.height == 52, "318pt preserves 52pt compose")
  check(std318.pillFrame.minX == 12, "318pt preserves 12pt margin")
  check((std318.composeFrame?.maxX ?? 999) <= 318, "318pt compose inside bounds")

  let std326 = SidebarTabBarLayoutMetrics.compute(
    boundsWidth: 326,
    boundsHeight: 128,
    safeAreaBottom: 20,
    tabCount: 5,
    showsCompose: true
  )
  check(std326.spacing == 2, "326pt preserves default spacing=2")
  check(std326.tabButtonWidth >= 44, "326pt buttons >= 44pt")

  // 2. Sweep narrow and wide hosts across 4 and 5 tabs, with and without Compose.
  let widths: [CGFloat] = [90, 180, 220, 232, 236, 240, 260, 279.5, 280, 299, 300, 317, 318, 326, 375, 420]
  for tabCount in [4, 5] {
    for showsCompose in [true, false] {
      for width in widths {
        let m = SidebarTabBarLayoutMetrics.compute(
          boundsWidth: width,
          boundsHeight: 128,
          safeAreaBottom: 20,
          tabCount: tabCount,
          showsCompose: showsCompose
        )
        check(
          m.tabButtonWidth >= 44 - 0.001,
          "tabButtonWidth < 44 for w=\(width) tabs=\(tabCount) compose=\(showsCompose): \(m.tabButtonWidth)"
        )
        check(
          m.tabButtonHeight >= 44 - 0.001,
          "tabButtonHeight < 44 for w=\(width) tabs=\(tabCount) compose=\(showsCompose): \(m.tabButtonHeight)"
        )
        check(
          m.pillFrame.minX >= 0 && m.pillFrame.maxX <= width + 0.001,
          "pillFrame out of bounds for w=\(width): \(m.pillFrame)"
        )
        if let compose = m.composeFrame {
          check(compose.width >= 44 && compose.height >= 44, "compose < 44pt for w=\(width): \(compose)")
          check(compose.minX >= m.pillFrame.maxX, "compose overlaps pill for w=\(width): \(compose) vs \(m.pillFrame)")
          check(compose.maxX <= width + 0.001, "compose overflows bounds for w=\(width): \(compose)")
        }
      }
    }
  }

  // 3. Exact 280pt iPad min sidebar with 5 tabs + Compose fits without scrolling at >= 44pt.
  let narrow280 = SidebarTabBarLayoutMetrics.compute(
    boundsWidth: 280,
    boundsHeight: 128,
    safeAreaBottom: 20,
    tabCount: 5,
    showsCompose: true
  )
  check(!narrow280.scrollEnabled, "280pt 5 tabs + compose fits without scrolling")
  check(narrow280.tabButtonWidth == 44, "280pt tabs are 44pt")
  check(narrow280.composeFrame?.width == 44, "280pt compose is 44pt")

  // 4. Half-point 279.5pt does not shrink below 44pt; enables scroll cleanly.
  let narrow279 = SidebarTabBarLayoutMetrics.compute(
    boundsWidth: 279.5,
    boundsHeight: 128,
    safeAreaBottom: 20,
    tabCount: 5,
    showsCompose: true
  )
  check(narrow279.scrollEnabled, "279.5pt enables horizontal scroll fallback")
  check(narrow279.tabButtonWidth == 44, "279.5pt tabs remain strict 44pt")

  // 5. Real UIKit GoatSidebarTabBarView verification in legacy recessed mode.
  GoatNativeControlsModule.isLegacyPreIos26PreviewEnabled = true
  let view = GoatSidebarTabBarView(appContext: nil)
  view.tabs = ["bots", "threads", "inbox", "library", "settings"]
  view.showsCompose = true

  for width in [CGFloat(240), CGFloat(280), CGFloat(300), CGFloat(318), CGFloat(375)] {
    view.frame = CGRect(x: 0, y: 0, width: width, height: 128)
    view.layoutSubviews()

    let buttons = findButtons(in: view)
    let tabButtons = buttons.filter { $0.accessibilityIdentifier?.hasPrefix("workspace-tab-") == true }
    check(tabButtons.count == 5, "expected 5 tab buttons at w=\(width), got \(tabButtons.count)")
    for button in tabButtons {
      check(
        button.bounds.width >= 44 - 0.001 && button.bounds.height >= 44 - 0.001,
        "UIButton \(button.accessibilityIdentifier ?? "") below 44pt at w=\(width): \(button.bounds)"
      )
    }

    let composeButtons = buttons.filter { $0.accessibilityLabel == "New chat" && !$0.isHidden }
    check(composeButtons.count == 1, "expected 1 visible compose button at w=\(width)")
    let compose = composeButtons[0]
    let composeInView = view.convert(compose.bounds, from: compose)
    check(
      composeInView.width >= 44 - 0.001 && composeInView.height >= 44 - 0.001,
      "compose UIButton below 44pt at w=\(width): \(composeInView)"
    )
    check(composeInView.maxX <= width + 0.001, "compose overflows view at w=\(width): \(composeInView)")
  }

  // 6. Scrollable selection sync & offset reset when widening back out of scroll mode.
  view.frame = CGRect(x: 0, y: 0, width: 220, height: 128)
  view.layoutSubviews()
  let scrollView = findScrollView(in: view)
  check(scrollView != nil && scrollView!.isScrollEnabled, "220pt activates scrollView")
  view.selectedTab = "settings"
  check(scrollView!.contentOffset.x > 0, "selecting trailing tab scrolls it into view")

  // Manual scroll offset is preserved across unrelated same-width relayouts (e.g. keyboard/safe-area).
  scrollView!.setContentOffset(CGPoint(x: 4, y: 0), animated: false)
  view.layoutSubviews()
  check(abs(scrollView!.contentOffset.x - 4) < 0.001, "same-width relayout preserves user scroll offset")

  // Widen back to 320pt: scroll disables and offset resets to zero.
  view.frame = CGRect(x: 0, y: 0, width: 320, height: 128)
  view.layoutSubviews()
  check(!scrollView!.isScrollEnabled, "320pt disables scrolling")
  check(scrollView!.contentOffset.x == 0, "320pt resets contentOffset.x to 0")

  // 7. Degenerate width hides compose via layout state without losing showsCompose when widened.
  view.frame = CGRect(x: 0, y: 0, width: 90, height: 128)
  view.layoutSubviews()
  let hiddenCompose = findButtons(in: view).filter { $0.accessibilityLabel == "New chat" && !$0.isHidden }
  check(hiddenCompose.isEmpty, "90pt hides compose cleanly")
  view.frame = CGRect(x: 0, y: 0, width: 320, height: 128)
  view.layoutSubviews()
  let restoredCompose = findButtons(in: view).filter { $0.accessibilityLabel == "New chat" && !$0.isHidden }
  check(restoredCompose.count == 1, "widening to 320pt restores compose button")

  // 8. Non-legacy (iOS 26+) mode: narrow -> wide -> narrow recovery + runtime measurement fallback.
  GoatNativeControlsModule.isLegacyPreIos26PreviewEnabled = false
  let glassView = GoatSidebarTabBarView(appContext: nil)
  glassView.tabs = ["bots", "threads", "inbox", "library", "settings"]
  glassView.showsCompose = true

  // 280pt: falls back to recessed bar with 5x >= 44pt buttons + compose.
  glassView.frame = CGRect(x: 0, y: 0, width: 280, height: 128)
  glassView.layoutSubviews()
  let fallbackTabButtons = findButtons(in: glassView).filter {
    $0.accessibilityIdentifier?.hasPrefix("workspace-tab-") == true
  }
  check(fallbackTabButtons.count == 5, "narrow glass view activates 5 recessed fallback buttons at 280pt")
  for button in fallbackTabButtons {
    check(
      button.bounds.width >= 44 - 0.001 && button.bounds.height >= 44 - 0.001,
      "narrow glass fallback button below 44pt: \(button.bounds)"
    )
  }
  let tabBars = glassView.subviews.compactMap { $0 as? UITabBar }
  check(tabBars.count == 1 && tabBars[0].isHidden, "UITabBar hidden while in narrow fallback at 280pt")

  // Widen to 360pt: recovers back to Liquid Glass UITabBar + bounded compose button.
  glassView.frame = CGRect(x: 0, y: 0, width: 360, height: 128)
  glassView.layoutSubviews()
  check(!tabBars[0].isHidden, "widening to 360pt restores Liquid Glass UITabBar")
  glassView.handleGlassContentLayout(
    frame: CGRect(x: 16, y: 40, width: 240, height: 48),
    minButtonWidth: 48,
    minButtonHeight: 48
  )
  check(!tabBars[0].isHidden, "valid 360pt glass measurement stays in Liquid Glass")
  let visibleGlassCompose = findButtons(in: glassView).filter {
    $0.accessibilityLabel == "New chat" && !$0.isHidden
  }
  check(visibleGlassCompose.count == 1, "360pt Liquid Glass shows 1 compose button")
  let composeRect360 = glassView.convert(visibleGlassCompose[0].bounds, from: visibleGlassCompose[0])
  check(composeRect360.width >= 44 && composeRect360.height >= 44, "360pt glass compose >= 44pt")
  check(composeRect360.maxX <= 360 + 0.001, "360pt glass compose stays inside bounds: \(composeRect360)")

  // At 318pt boundary: if UIKit lays out row.maxX = 274 (leaving only 44pt < 52pt for compose + gap + margin),
  // runtime measurement fallback switches cleanly to recessed bar with zero overflow.
  glassView.frame = CGRect(x: 0, y: 0, width: 318, height: 128)
  glassView.layoutSubviews()
  glassView.handleGlassContentLayout(
    frame: CGRect(x: 12, y: 40, width: 262, height: 48),
    minButtonWidth: 48,
    minButtonHeight: 48
  )
  check(tabBars[0].isHidden, "318pt tight compose room triggers recessed fallback")
  let composeAfterFallback = findButtons(in: glassView).filter {
    $0.accessibilityLabel == "New chat" && !$0.isHidden
  }
  check(composeAfterFallback.count == 1, "recessed fallback at 318pt keeps compose visible")
  let fallbackComposeRect = glassView.convert(composeAfterFallback[0].bounds, from: composeAfterFallback[0])
  check(fallbackComposeRect.width >= 44 && fallbackComposeRect.maxX <= 318 + 0.001, "318pt fallback compose in bounds")

  // Widening past 318pt (to 360pt) clears runtime fallback and restores Liquid Glass again.
  glassView.frame = CGRect(x: 0, y: 0, width: 360, height: 128)
  glassView.layoutSubviews()
  check(!tabBars[0].isHidden, "widening past insufficient width restores Liquid Glass")

  // Runtime measurement where a UIKit tab button is 43.5pt (< 44pt) wide also triggers recessed fallback.
  glassView.handleGlassContentLayout(
    frame: CGRect(x: 16, y: 40, width: 217.5, height: 48),
    minButtonWidth: 43.5,
    minButtonHeight: 48
  )
  check(tabBars[0].isHidden, "tab button 43.5pt (< 44pt) wide triggers recessed fallback")

  // Widening to 380pt clears fallback; an individual 43.5pt button height inside a 48pt row still triggers fallback.
  glassView.frame = CGRect(x: 0, y: 0, width: 380, height: 128)
  glassView.layoutSubviews()
  check(!tabBars[0].isHidden, "widening to 380pt restores Liquid Glass")
  glassView.handleGlassContentLayout(
    frame: CGRect(x: 16, y: 40, width: 240, height: 48),
    minButtonWidth: 48,
    minButtonHeight: 43.5
  )
  check(tabBars[0].isHidden, "tab button 43.5pt (< 44pt) tall inside 48pt row triggers recessed fallback")

  print("PASS GoatSidebarTabBarView narrow-host 44pt touch-target suite")
}

MainActor.assumeIsolated {
  runAllTests()
}
