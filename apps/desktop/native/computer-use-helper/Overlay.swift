// The native agent cursor and window overlay for GOAT 2 computer use: a click-through panel
// ordered directly above the window an agent acts on, drawn from commands the host sends on fd 3.
//
// Lifted from GOAT v1 `apps/desktop/native/computer-use-helper/Overlay.swift` @ 916b5ccc1b2:
// - Accent blue cursor arrow (`cursorLayer`), bounded pulsing think halo (`thinkLayer`),
//   minimum-jerk quintic glide and retargeting spring animation, reduced-motion observer,
//   nested `{fx, fy}` coordinate mapping, and accent blue window glow.
// Extended with GOAT 2's host-owned `AgentCursorOwner` monotonic ordering, independent
// `showAgentCursor` / `cursorNameLabel` / `cursorWindowBorder` settings, `sharingType = .none`,
// and window-server `confirmHidden` synchronization before acking a hide.

import AppKit
import ApplicationServices
import QuartzCore

/// Lightweight background-runloop AXObserver push sync for the overlay's target window.
/// Runs strictly on its own background CFRunLoop (never blocks the main thread or `confirmHidden`),
/// uses only public AXObserverCreate/AXObserverAddNotification, and falls back silently to
/// OverlayFollowController polling when Accessibility is unavailable.
private final class OverlayAXWindowSync {
  private static let notifications = [
    kAXMovedNotification as String,
    kAXResizedNotification as String,
    kAXUIElementDestroyedNotification as String,
  ]

  private let lock = NSLock()
  private var pid: pid_t = 0
  private var observer: AXObserver?
  private var source: CFRunLoopSource?
  private var loop: CFRunLoop?
  private var appElement: AXUIElement?
  private var contextPtr: UnsafeMutableRawPointer?
  private var generation: UInt64 = 0

  private final class CallbackBox {
    let onEvent: (String) -> Void
    init(_ onEvent: @escaping (String) -> Void) { self.onEvent = onEvent }
  }

  func attach(pid targetPid: Int, onEvent: @escaping (String) -> Void) {
    guard targetPid > 0, AXIsProcessTrusted() else { detach(); return }
    let nextPid = pid_t(clamping: targetPid)
    lock.lock()
    if self.pid == nextPid && observer != nil {
      lock.unlock()
      return
    }
    generation &+= 1
    let myGen = generation
    lock.unlock()
    detachLocked(keepGeneration: true)

    Thread.detachNewThread { [weak self] in
      guard let self else { return }
      var created: AXObserver?
      let box = CallbackBox(onEvent)
      let raw = Unmanaged.passRetained(box).toOpaque()
      let status = AXObserverCreate(nextPid, { _, _, name, refcon in
        guard let refcon else { return }
        let retained = Unmanaged<CallbackBox>.fromOpaque(refcon).takeUnretainedValue()
        retained.onEvent(name as String)
      }, &created)
      guard status == .success, let created else {
        Unmanaged<CallbackBox>.fromOpaque(raw).release()
        return
      }
      let appEl = AXUIElementCreateApplication(nextPid)
      for name in Self.notifications {
        _ = AXObserverAddNotification(created, appEl, name as CFString, raw)
      }
      let runSource = AXObserverGetRunLoopSource(created)
      let currentLoop = CFRunLoopGetCurrent()
      self.lock.lock()
      guard self.generation == myGen else {
        self.lock.unlock()
        for name in Self.notifications {
          _ = AXObserverRemoveNotification(created, appEl, name as CFString)
        }
        Unmanaged<CallbackBox>.fromOpaque(raw).release()
        return
      }
      self.pid = nextPid
      self.observer = created
      self.source = runSource
      self.loop = currentLoop
      self.appElement = appEl
      self.contextPtr = raw
      self.lock.unlock()

      if let currentLoop {
        CFRunLoopAddSource(currentLoop, runSource, .defaultMode)
        CFRunLoopRun()
        CFRunLoopRemoveSource(currentLoop, runSource, .defaultMode)
      }
      CFRunLoopSourceInvalidate(runSource)
      for name in Self.notifications {
        _ = AXObserverRemoveNotification(created, appEl, name as CFString)
      }
      Unmanaged<CallbackBox>.fromOpaque(raw).release()
    }
  }

  func detach() {
    detachLocked(keepGeneration: false)
  }

  private func detachLocked(keepGeneration: Bool) {
    lock.lock()
    if !keepGeneration { generation &+= 1 }
    let activeLoop = loop
    let activeSource = source
    pid = 0
    observer = nil
    source = nil
    loop = nil
    appElement = nil
    contextPtr = nil
    lock.unlock()
    if let activeSource { CFRunLoopSourceInvalidate(activeSource) }
    if let activeLoop {
      CFRunLoopStop(activeLoop)
      CFRunLoopWakeUp(activeLoop)
    }
  }

  deinit { detach() }
}

/// Draws the target window's glow border and top-left status pill when `cursorWindowBorder` is on.
final class AgentOverlayView: NSView {
  // Redraw only on a change: a follow tick that finds nothing new must not repaint the border.
  var windowRect = NSRect.zero {
    didSet { if windowRect != oldValue { needsDisplay = true } }
  }
  var borderStyle = OverlayBorderStyle.resolve(phase: "resting", needsYou: false, showBorder: true) {
    didSet { if borderStyle != oldValue { needsDisplay = true } }
  }
  var showsBorder = true {
    didSet { if showsBorder != oldValue { needsDisplay = true } }
  }
  var statusText = "" {
    didSet { if statusText != oldValue { needsDisplay = true } }
  }

  override func draw(_ dirtyRect: NSRect) {
    let strokeVisible = showsBorder && borderStyle.visible
    guard strokeVisible else { return }
    let borderColor = NSColor(
      srgbRed: CGFloat(borderStyle.red),
      green: CGFloat(borderStyle.green),
      blue: CGFloat(borderStyle.blue),
      alpha: CGFloat(borderStyle.opacity))
    let glow = NSBezierPath(
      roundedRect: windowRect.insetBy(dx: -3, dy: -3), xRadius: 12, yRadius: 12)
    glow.lineWidth = borderStyle.widthPx
    borderColor.setStroke()
    glow.stroke()

    if !statusText.isEmpty {
      let paragraph = NSMutableParagraphStyle()
      paragraph.lineBreakMode = .byTruncatingTail
      let attributes: [NSAttributedString.Key: Any] = [
        .font: NSFont.systemFont(ofSize: 12, weight: .semibold),
        .foregroundColor: NSColor.white,
        .paragraphStyle: paragraph,
      ]
      let label = NSAttributedString(string: statusText, attributes: attributes)
      let rawSize = label.size()
      let maxBoxWidth = max(64, windowRect.width - 16)
      let boxWidth = min(rawSize.width + 16, maxBoxWidth)
      let textWidth = max(48, boxWidth - 16)
      let box = NSRect(
        x: windowRect.minX + 8,
        y: windowRect.maxY - rawSize.height - 14,
        width: boxWidth,
        height: rawSize.height + 8)
      let badgeColor =
        borderStyle.needsYou
        ? NSColor(
          srgbRed: CGFloat(OverlayBorderStyle.needsYouRed),
          green: CGFloat(OverlayBorderStyle.needsYouGreen),
          blue: CGFloat(OverlayBorderStyle.needsYouBlue),
          alpha: 0.94)
        : NSColor.black.withAlphaComponent(0.8)
      let pillPath = NSBezierPath(roundedRect: box, xRadius: 6, yRadius: 6)
      badgeColor.setFill()
      pillPath.fill()
      label.draw(
        with: NSRect(x: box.minX + 8, y: box.minY + 4, width: textWidth, height: rawSize.height),
        options: [.usesLineFragmentOrigin, .truncatesLastVisibleLine])
    }
  }
}

/// Thread-safe window-server visibility check using CoreGraphics only (safe off the main thread).
/// Returns `nil` when visibility cannot be confirmed (caller fails closed).
func overlayWindowIsOnScreen(_ windowId: CGWindowID) -> Bool? {
  guard windowId != kCGNullWindowID else { return nil }
  let including =
    CGWindowListCopyWindowInfo([.optionIncludingWindow], windowId) as? [[String: Any]]
  let onScreen =
    CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as? [[String: Any]]
  return HelperSafety.overlayPanelVisible(
    windowId: windowId, including: including, onScreen: onScreen)
}

/// The window server's frame of a window, in Cocoa screen coordinates. Bounds need no Screen
/// Recording grant; only titles do.
func overlayWindowFrame(_ windowId: CGWindowID) -> NSRect? {
  guard
    let list = CGWindowListCopyWindowInfo([.optionIncludingWindow], windowId) as? [[String: Any]],
    let info = list.first,
    // A minimized window or one on another Space: nothing of it shows here, so neither does
    // the overlay (the panel joins every Space).
    HelperSafety.isOnScreen(info),
    let bounds = info[kCGWindowBounds as String] as? NSDictionary,
    let rect = CGRect(dictionaryRepresentation: bounds)
  else { return nil }
  // The window server's origin is the primary display's top left; Cocoa's is its bottom left.
  let primaryHeight = NSScreen.screens.first?.frame.height ?? 0
  return NSRect(x: rect.minX, y: primaryHeight - rect.maxY, width: rect.width, height: rect.height)
}

/// Every on-screen window, front to back, for OverlayOrder.raisesToFront.
func overlayListedWindows() -> [OverlayListedWindow] {
  guard
    let list = CGWindowListCopyWindowInfo(
      [.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]]
  else { return [] }
  return list.compactMap { entry in
    guard let id = entry[kCGWindowNumber as String] as? Int,
      let pid = entry[kCGWindowOwnerPID as String] as? Int,
      let layer = entry[kCGWindowLayer as String] as? Int,
      let bounds = entry[kCGWindowBounds as String] as? NSDictionary,
      let rect = CGRect(dictionaryRepresentation: bounds)
    else { return nil }
    return OverlayListedWindow(
      windowId: CGWindowID(id), pid: pid, layer: layer, width: rect.width, height: rect.height)
  }
}

final class AgentOverlay {
  /// Room around the window for the glow and a cursor at its edge (v1 Overlay.swift:85).
  private let margin: CGFloat = OverlayCursorLayout.margin
  private let panel: NSPanel
  private let view = AgentOverlayView(frame: .zero)
  private let cursorLayer = CAShapeLayer()
  private let thinkLayer = CAShapeLayer()
  private let cursorLabelLayer = CALayer()
  private let cursorLabelText = CATextLayer()
  private var reducer = OverlayCommandReducer()
  private var currentPlan: OverlayShowPlan?
  private var settledPoint: CGPoint?
  private var clickRingGate = OverlayClickRingGate()
  /// Click rings still animating; a hide removes them at once so no capture contains one.
  private var clickRings: [CAShapeLayer] = []
  private var reducedMotion = NSWorkspace.shared.accessibilityDisplayShouldReduceMotion
  private var motionObserver: NSObjectProtocol?
  /// Set before the panel is first ordered on screen; from then on a null panel window id in
  /// confirmHidden fails closed as visible.
  private var everOrderedOnScreen = false
  private lazy var follow = OverlayFollowController(
    restDelay: OverlayRestDelay.resolve(arguments: Array(CommandLine.arguments.dropFirst())),
    scheduler: OverlayTimerScheduler(),
    frame: { overlayWindowFrame($0) },
    onFrame: { [weak self] frame in
      self?.place(animate: false, frame: frame)
    },
    onSteady: { [weak self] in
      self?.keepStacked()
    },
    onBorder: { [weak self] visible in
      guard let self else { return }
      self.view.showsBorder = visible && (self.currentPlan?.showBorder ?? false)
    },
    onIdle: { [weak self] in
      self?.hideCursorOnIdle()
    })
  private let axSync = OverlayAXWindowSync()
  private var cancelBanner: OverlayCancelBannerState = .idle
  var escapeAvailable = false {
    didSet {
      if escapeAvailable != oldValue { refreshStatusText() }
    }
  }

  init() {
    panel = NSPanel(
      contentRect: .zero, styleMask: [.borderless, .nonactivatingPanel], backing: .buffered,
      defer: true)
    panel.isOpaque = false
    panel.backgroundColor = .clear
    panel.hasShadow = false
    // Never takes a click, a key or focus from the window the agent or the person uses.
    panel.ignoresMouseEvents = true
    panel.hidesOnDeactivate = false
    panel.isReleasedWhenClosed = false
    // Screen captures (ScreenCaptureKit / CGWindowListCreateImage) must never capture GOAT's own
    // overlay panel, even if a capture races with a hide.
    panel.sharingType = .none
    // No fade: a hide must be off screen before its ack so captures taken immediately after
    // never contain the cursor or border.
    panel.animationBehavior = .none
    // Normal level, ordered just above the target window in place(): a window that covers the
    // target also covers its cursor and border, instead of floating above unrelated apps.
    panel.level = .normal
    panel.collectionBehavior = [.canJoinAllSpaces, .stationary, .fullScreenAuxiliary, .ignoresCycle]
    panel.contentView = view
    view.wantsLayer = true

    // v1 cursor arrow (Overlay.swift:132-147 @ 916b5ccc1b2).
    let arrow = CGMutablePath()
    arrow.move(to: .zero)
    arrow.addLine(to: CGPoint(x: 0, y: -22))
    arrow.addLine(to: CGPoint(x: 6, y: -16))
    arrow.addLine(to: CGPoint(x: 15, y: -17))
    arrow.closeSubpath()
    cursorLayer.path = arrow
    cursorLayer.fillColor = NSColor(
      srgbRed: CGFloat(OverlayBorderStyle.accentRed),
      green: CGFloat(OverlayBorderStyle.accentGreen),
      blue: CGFloat(OverlayBorderStyle.accentBlue),
      alpha: 1).cgColor
    cursorLayer.strokeColor = NSColor.white.cgColor
    cursorLayer.lineWidth = 2
    cursorLayer.shadowColor = NSColor.black.cgColor
    cursorLayer.shadowOpacity = 0.3
    cursorLayer.shadowRadius = 2
    cursorLayer.shadowPath = arrow
    cursorLayer.isHidden = true
    view.layer?.addSublayer(cursorLayer)

    // Optional name label pill attached to cursorLayer so it glides in lockstep with the arrow.
    cursorLabelLayer.cornerRadius = 7
    cursorLabelLayer.borderWidth = 1
    cursorLabelLayer.borderColor = NSColor.white.withAlphaComponent(0.24).cgColor
    cursorLabelLayer.backgroundColor = NSColor.black.withAlphaComponent(0.82).cgColor
    cursorLabelLayer.shadowColor = NSColor.black.cgColor
    cursorLabelLayer.shadowOpacity = 0.25
    cursorLabelLayer.shadowRadius = 2
    cursorLabelLayer.shadowOffset = CGSize(width: 0, height: -1)
    cursorLabelLayer.isHidden = true

    cursorLabelText.font = NSFont.systemFont(ofSize: 11, weight: .semibold)
    cursorLabelText.fontSize = 11
    cursorLabelText.foregroundColor = NSColor.white.cgColor
    cursorLabelText.alignmentMode = .center
    cursorLabelText.truncationMode = .end
    cursorLabelText.contentsScale = NSScreen.main?.backingScaleFactor ?? 2.0
    cursorLabelLayer.addSublayer(cursorLabelText)
    cursorLayer.addSublayer(cursorLabelLayer)

    // v1 thinking halo (Overlay.swift:148-154 @ 916b5ccc1b2).
    thinkLayer.path = CGPath(
      ellipseIn: CGRect(x: -12, y: -12, width: 24, height: 24), transform: nil)
    thinkLayer.fillColor = NSColor.clear.cgColor
    thinkLayer.strokeColor = NSColor(
      srgbRed: CGFloat(OverlayBorderStyle.accentRed),
      green: CGFloat(OverlayBorderStyle.accentGreen),
      blue: CGFloat(OverlayBorderStyle.accentBlue),
      alpha: 0.55).cgColor
    thinkLayer.lineWidth = 2
    thinkLayer.opacity = 0.15
    thinkLayer.isHidden = true
    view.layer?.addSublayer(thinkLayer)

    // v1 reduced-motion observer (Overlay.swift:155-166 @ 916b5ccc1b2).
    motionObserver = NSWorkspace.shared.notificationCenter.addObserver(
      forName: NSWorkspace.accessibilityDisplayOptionsDidChangeNotification,
      object: nil,
      queue: .main
    ) { [weak self] _ in
      guard let self else { return }
      self.reducedMotion = NSWorkspace.shared.accessibilityDisplayShouldReduceMotion
      self.cursorLayer.removeAllAnimations()
      self.thinkLayer.removeAllAnimations()
      if self.reducedMotion { self.removeClickRings() }
      let showThink = self.currentPlan?.thinkVisible(reducedMotion: self.reducedMotion) ?? false
      self.thinkLayer.isHidden = !showThink
      self.place(animate: false)
    }
  }

  deinit {
    if let motionObserver { NSWorkspace.shared.notificationCenter.removeObserver(motionObserver) }
  }

  /// One command from the host:
  /// - {op:"show", windowId, identity?, point?:{fx,fy}, phase, showCursor?, showBorder?,
  ///    showNameLabel?, cursorLabel?, needsYou?, pid?, escEnabled?, statusText?, overlayOnly?}
  /// - {op:"status", message}
  /// - {op:"hide", identity?, phase?, reason?, overlayOnly?}
  /// Returns `.hidden` when the command hid the overlay (requiring window-server sync before ack),
  /// `.shown` when it transitioned to showing a plan (running `beforeShow` before ordering on
  /// screen), or `.unchanged` on ignored/status commands.
  @discardableResult
  func apply(_ command: [String: Any], beforeShow: () -> Void = {}) -> OverlayApplyOutcome {
    switch reducer.apply(command) {
    case .ignore:
      return .unchanged
    case let .status(message):
      if panel.isVisible && (currentPlan?.showBorder ?? false) {
        view.statusText = message
      }
      return .unchanged
    case .hide:
      hideVisuals()
      return .hidden
    case let .show(plan):
      beforeShow()
      applyShow(plan)
      return .shown
    }
  }

  func hide() {
    reducer.reset()
    hideVisuals()
  }

  func showStoppingBanner(reason: String = "person_panic_chord") {
    cancelBanner = .stopping(reason: reason)
    refreshStatusText()
    if panel.isVisible {
      view.needsDisplay = true
      panel.displayIfNeeded()
    }
  }

  private func refreshStatusText() {
    guard let plan = currentPlan else { return }
    let app =
      plan.pid.flatMap { NSRunningApplication(processIdentifier: pid_t($0))?.localizedName }
      ?? "an app"
    view.statusText = OverlayStatusCopy.format(
      app: app,
      customStatus: plan.customStatus,
      needsYou: plan.needsYou,
      showBorder: plan.showBorder,
      escEnabled: plan.escEnabled,
      escapeAvailable: escapeAvailable,
      cancelBanner: cancelBanner)
  }

  private func hideVisuals() {
    axSync.detach()
    follow.hide()
    currentPlan = nil
    cancelBanner = .idle
    view.showsBorder = false
    view.statusText = ""
    hideCursorLayers()
    panel.orderOut(nil)
  }

  private func hideCursorOnIdle() {
    reducer.markIdleHidden()
    currentPlan = nil
    view.showsBorder = false
    view.statusText = ""
    hideCursorLayers()
    panel.orderOut(nil)
  }

  private func hideCursorLayers() {
    cursorLayer.removeAllAnimations()
    thinkLayer.removeAllAnimations()
    removeClickRings()
    cursorLayer.isHidden = true
    cursorLabelLayer.isHidden = true
    thinkLayer.isHidden = true
    settledPoint = nil
  }

  private func removeClickRings() {
    CATransaction.begin()
    CATransaction.setDisableActions(true)
    for ring in clickRings {
      ring.removeAllAnimations()
      ring.removeFromSuperlayer()
    }
    CATransaction.commit()
    clickRings.removeAll()
  }

  /// v1 recording click ring (recordingCompositor.ts:157-183 @ 916b5ccc1b2), drawn at the tip
  /// just under the arrow in the arrow's current colour; removed when its animation ends.
  private func addClickRing(at tip: CGPoint, color: NSColor) {
    let radius = OverlayClickRingGate.radius
    let ring = CAShapeLayer()
    ring.path = CGPath(
      ellipseIn: CGRect(x: -radius, y: -radius, width: radius * 2, height: radius * 2),
      transform: nil)
    ring.lineWidth = OverlayClickRingGate.lineWidth
    ring.strokeColor = color.cgColor
    ring.fillColor = color.withAlphaComponent(OverlayClickRingGate.fillAlpha).cgColor
    CATransaction.begin()
    CATransaction.setDisableActions(true)
    ring.position = tip
    // The model value is the end state, so nothing shows once the animation is removed.
    ring.opacity = 0
    view.layer?.insertSublayer(ring, below: cursorLayer)
    CATransaction.commit()
    let scale = CABasicAnimation(keyPath: "transform.scale")
    scale.fromValue = 1
    scale.toValue = OverlayClickRingGate.endScale
    let fade = CABasicAnimation(keyPath: "opacity")
    fade.fromValue = OverlayClickRingGate.startOpacity
    fade.toValue = 0
    let group = CAAnimationGroup()
    group.animations = [scale, fade]
    group.duration = OverlayClickRingGate.duration
    group.timingFunction = CAMediaTimingFunction(name: .linear)
    CATransaction.begin()
    CATransaction.setCompletionBlock { [weak self, weak ring] in
      guard let ring else { return }
      ring.removeFromSuperlayer()
      self?.clickRings.removeAll { $0 === ring }
    }
    ring.add(group, forKey: "clickRing")
    CATransaction.commit()
    clickRings.append(ring)
  }

  private func applyShow(_ plan: OverlayShowPlan) {
    let previousWindowId = currentPlan?.windowId
    currentPlan = plan
    cancelBanner = .idle

    view.borderStyle = plan.borderStyle
    view.showsBorder = plan.borderStyle.visible

    let accentColor =
      plan.needsYou
      ? NSColor(
        srgbRed: CGFloat(OverlayBorderStyle.needsYouRed),
        green: CGFloat(OverlayBorderStyle.needsYouGreen),
        blue: CGFloat(OverlayBorderStyle.needsYouBlue),
        alpha: 1)
      : NSColor(
        srgbRed: CGFloat(OverlayBorderStyle.accentRed),
        green: CGFloat(OverlayBorderStyle.accentGreen),
        blue: CGFloat(OverlayBorderStyle.accentBlue),
        alpha: 1)
    CATransaction.begin()
    CATransaction.setDisableActions(true)
    cursorLayer.fillColor = accentColor.cgColor
    // 0.35 while resting, full opacity otherwise, like the TS preview, app picture and recording
    // cursors (v1 agentBrowserCursorLogic.ts:3-6); no fade between them.
    cursorLayer.opacity = plan.cursorOpacity
    thinkLayer.strokeColor = accentColor.withAlphaComponent(0.55).cgColor
    cursorLabelLayer.backgroundColor =
      plan.needsYou
      ? accentColor.withAlphaComponent(0.94).cgColor
      : NSColor.black.withAlphaComponent(0.82).cgColor
    CATransaction.commit()

    refreshStatusText()

    follow.show(windowId: plan.windowId, phase: plan.followPhase)
    if let targetPid = plan.pid {
      let targetWindowId = plan.windowId
      axSync.attach(pid: targetPid) { [weak self] notification in
        DispatchQueue.main.async {
          guard let self, self.currentPlan?.windowId == targetWindowId else { return }
          if notification == (kAXUIElementDestroyedNotification as String) {
            if overlayWindowFrame(targetWindowId) == nil {
              self.panel.orderOut(nil)
            }
          } else {
            self.place(animate: false)
          }
        }
      }
    } else {
      axSync.detach()
    }
    if previousWindowId != plan.windowId {
      // A ring belongs to the window it was drawn on; never carry it over to another target.
      removeClickRings()
    }
    if let frame = overlayWindowFrame(plan.windowId) {
      place(animate: plan.animateMovement, frame: frame)
    } else if previousWindowId != plan.windowId {
      // Nothing of the new window shows; the old one's overlay must not stay. For the same
      // window, one empty read is left to the follow controller's miss count.
      panel.orderOut(nil)
    }

    if clickRingGate.shouldRing(plan, reducedMotion: reducedMotion), !cursorLayer.isHidden,
      let tip = settledPoint
    {
      addClickRing(at: tip, color: accentColor)
    }

    thinkLayer.removeAllAnimations()
    thinkLayer.isHidden = !plan.thinkVisible(reducedMotion: reducedMotion)
    if !thinkLayer.isHidden {
      let pulse = CABasicAnimation(keyPath: "opacity")
      pulse.fromValue = 0.15
      pulse.toValue = 0.55
      pulse.duration = 0.6
      pulse.autoreverses = true
      pulse.repeatCount = 4
      thinkLayer.opacity = 0.15
      thinkLayer.add(pulse, forKey: "boundedThink")
    }
  }

  /// Flushes AppKit / CoreAnimation transactions on the main thread, then confirms window-server
  /// removal asynchronously on `queue` (never blocking or sleeping on the main thread).
  /// Calls `completion(true)` only when both AppKit and the window server confirm the panel is
  /// off screen and no newer overlay command superseded this hide; calls `completion(false)` if
  /// it remains visible, visibility is unknown, or a newer command superseded the hide.
  func confirmHidden(
    on queue: DispatchQueue,
    isCancelled: @escaping () -> Bool = { false },
    isSuperseded: @escaping () -> Bool = { false },
    completion: @escaping (Bool) -> Void
  ) {
    CATransaction.flush()
    NSApplication.shared.updateWindows()
    let appKitVisible = panel.isVisible
    let panelWindowId = panel.windowNumber > 0 ? CGWindowID(panel.windowNumber) : kCGNullWindowID
    let wasShown = everOrderedOnScreen
    queue.async {
      guard !isCancelled() else { return }
      if appKitVisible || isSuperseded() {
        completion(false)
        return
      }
      let confirmed = OverlayHideSync.waitUntilHidden(
        isStillVisible: {
          // A deferred NSPanel that was never ordered on screen has no WindowServer window yet;
          // once it has ever been shown, a null window id fails closed as visible.
          if panelWindowId == kCGNullWindowID { return wasShown }
          return overlayWindowIsOnScreen(panelWindowId) ?? true
        },
        shouldCancel: { isCancelled() || isSuperseded() },
        sleep: { Thread.sleep(forTimeInterval: $0) })
      guard !isCancelled() else { return }
      completion(confirmed && !isSuperseded())
    }
  }

  private func place(animate: Bool) {
    guard let plan = currentPlan else {
      removeClickRings()
      panel.orderOut(nil)
      return
    }
    if let frame = overlayWindowFrame(plan.windowId) {
      place(animate: animate, frame: frame)
    }
  }

  private func place(animate: Bool, frame: NSRect?) {
    guard let plan = currentPlan, let frame else {
      removeClickRings()
      panel.orderOut(nil)
      return
    }
    let panelFrame = frame.insetBy(dx: -margin, dy: -margin)
    if panel.frame != panelFrame {
      panel.setFrame(panelFrame, display: false)
      view.frame = NSRect(origin: .zero, size: panel.frame.size)
    }
    let windowRect = NSRect(x: margin, y: margin, width: frame.width, height: frame.height)
    view.windowRect = windowRect

    // Place the cursor arrow, optional name label pill, and thinking halo (v1 Overlay.swift:256-313).
    if plan.showCursor, let point = plan.point {
      let nextPoint = point.viewPoint(windowRect: windowRect)
      updateCursorLabel(plan: plan, cursorPoint: nextPoint, panelSize: panel.frame.size)
      if !animate, !cursorLayer.isHidden, settledPoint == nextPoint {
        // Frame follow leaves the current position animation and opacity untouched.
      } else {
        let wasVisible = !cursorLayer.isHidden
        let oldPoint = wasVisible ? (cursorLayer.presentation()?.position ?? settledPoint) : nil
        let retargeting = cursorLayer.animation(forKey: "position") != nil
        cursorLayer.removeAnimation(forKey: "position")
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        cursorLayer.position = nextPoint
        thinkLayer.position = nextPoint
        cursorLayer.isHidden = false
        CATransaction.commit()
        if animate && !reducedMotion, let oldPoint {
          let distance = hypot(nextPoint.x - oldPoint.x, nextPoint.y - oldPoint.y)
          if distance >= 4 {
            if retargeting {
              let spring = CASpringAnimation(keyPath: "position")
              spring.fromValue = NSValue(point: oldPoint)
              spring.toValue = NSValue(point: nextPoint)
              spring.mass = 1
              spring.stiffness = 324
              spring.damping = 36
              spring.duration = 0.6
              cursorLayer.add(spring, forKey: "position")
            } else {
              let duration = OverlayCursorLayout.glideDuration(distance: distance)
              let path = CAKeyframeAnimation(keyPath: "position")
              path.values = (0...20).map { index -> NSValue in
                let t = Double(index) / 20.0
                let progress = OverlayCursorLayout.minimumJerkProgress(t)
                return NSValue(
                  point: NSPoint(
                    x: oldPoint.x + (nextPoint.x - oldPoint.x) * progress,
                    y: oldPoint.y + (nextPoint.y - oldPoint.y) * progress))
              }
              path.duration = duration
              path.calculationMode = .linear
              cursorLayer.add(path, forKey: "position")
            }
          }
        } else if reducedMotion && (!wasVisible || settledPoint != nextPoint) {
          let fade = CABasicAnimation(keyPath: "opacity")
          fade.fromValue = 0.3
          fade.toValue = cursorLayer.opacity
          fade.duration = 0.1
          cursorLayer.add(fade, forKey: "reducedFade")
        }
        settledPoint = nextPoint
      }
    } else {
      hideCursorLayers()
    }

    keepStacked()
    panel.displayIfNeeded()
  }

  private func updateCursorLabel(plan: OverlayShowPlan, cursorPoint: CGPoint, panelSize: CGSize) {
    guard plan.showNameLabel, !plan.cursorLabel.isEmpty else {
      cursorLabelLayer.isHidden = true
      return
    }
    let font = NSFont.systemFont(ofSize: 11, weight: .semibold)
    let textSize = (plan.cursorLabel as NSString).size(withAttributes: [.font: font])
    let pillWidth = min(180, max(36, ceil(textSize.width) + 14))
    let pillHeight = max(18, ceil(textSize.height) + 4)
    let pillSize = CGSize(width: pillWidth, height: pillHeight)
    let origin = OverlayCursorLayout.labelOrigin(
      cursorPoint: cursorPoint, labelSize: pillSize, panelSize: panelSize)
    let scale = panel.backingScaleFactor > 0 ? panel.backingScaleFactor : (NSScreen.main?.backingScaleFactor ?? 2.0)

    CATransaction.begin()
    CATransaction.setDisableActions(true)
    cursorLabelText.contentsScale = scale
    cursorLabelText.string = plan.cursorLabel
    cursorLabelLayer.frame = CGRect(
      x: origin.x - cursorPoint.x,
      y: origin.y - cursorPoint.y,
      width: pillWidth,
      height: pillHeight)
    cursorLabelText.frame = CGRect(
      x: 6,
      y: max(1, (pillHeight - ceil(textSize.height)) / 2),
      width: pillWidth - 12,
      height: ceil(textSize.height))
    cursorLabelLayer.isHidden = false
    CATransaction.commit()
  }

  /// Orders the panel above the target only when it is not there already, so a steady window
  /// costs one window list read per tick and no reordering.
  private func keepStacked() {
    guard let plan = currentPlan else { return }
    let windows = overlayListedWindows()
    let ownPid = Int(getpid())
    if panel.isVisible,
      OverlayOrder.isStacked(
        overlay: CGWindowID(panel.windowNumber), target: plan.windowId, ownPid: ownPid,
        windows: windows)
    {
      return
    }
    // Ordered relative to another app's window number: the window server accepts any window
    // number here, whatever process owns it.
    everOrderedOnScreen = true
    panel.order(.above, relativeTo: Int(plan.windowId))
    if OverlayOrder.raisesToFront(
      target: plan.windowId,
      frontmostPid: NSWorkspace.shared.frontmostApplication.map { Int($0.processIdentifier) },
      ownPid: ownPid,
      windows: windows)
    {
      panel.orderFrontRegardless()
    }
  }
}

/// One overlay channel: commands in, acks and a person's input out, for one agent connection.
/// Every write goes through one serial queue off the main thread, so a peer that stops reading
/// stalls only its own channel, and the descriptor closes on that queue after the last write.
final class OverlayChannel: SessionOverlay {
  private let channel: Int32
  private let closesChannel: Bool
  private let writes = DispatchQueue(label: "si.goat.goat2.computer-use.overlay-writes")
  private let hideConfirm = DispatchQueue(label: "si.goat.goat2.computer-use.overlay-hide-confirm")
  private var closed = false
  /// Guards closed, ended and showGeneration across the reader, the writer queue, hideConfirm, main and end().
  private let state = NSLock()
  private var ended = false
  private var showGeneration = OverlayShowGeneration()
  private let overlay: AgentOverlay
  private var input: InputActivity?

  private var isEnded: Bool { state.lock(); defer { state.unlock() }; return ended }
  private var isClosedOrEnded: Bool { state.lock(); defer { state.unlock() }; return closed || ended }
  private var currentShowGeneration: UInt64 {
    state.lock()
    defer { state.unlock() }
    return showGeneration.value
  }
  private func recordShowTransition() -> UInt64 {
    state.lock()
    defer { state.unlock() }
    return showGeneration.record(.shown)
  }

  /// Call on the main thread. native names the session whose work a pausing hide interrupts.
  init(
    channel: Int32,
    closesChannel: Bool,
    isDriverPid: @escaping (Int64) -> Bool = { _ in false },
    native: @escaping () -> McpNativeSession?
  ) {
    self.channel = channel
    self.closesChannel = closesChannel
    overlay = AgentOverlay()
    // A write to a peer that is gone must not kill this process.
    var on: Int32 = 1
    setsockopt(channel, SOL_SOCKET, SO_NOSIGPIPE, &on, socklen_t(MemoryLayout<Int32>.size))
    // A person's input is dated as it is written: time spent queued must not make it look newer.
    let input = InputActivity(report: { [weak self] source, at in
      self?.write {
        let ageMs = max(0, Int(((InputActivity.now() - at) * 1000).rounded()))
        return "{\"humanInput\":{\"source\":\"\(source)\",\"ageMs\":\(ageMs)}}\n"
      }
    }, isActive: { [weak self] in
      self.map { !$0.isEnded } ?? false
    }, isDriverPid: isDriverPid, onEscape: { [weak self] in
      // Emit emergency stop immediately with 0 ms delay, then reflect Stopping… on the overlay.
      self?.write { "{\"personStop\":\"person_panic_chord\"}\n" }
      DispatchQueue.main.async { [weak self] in
        self?.overlay.showStoppingBanner(reason: "person_panic_chord")
      }
    }, onEscapeAvailability: { [weak self] live in
      self?.reportEscapeTap()
      DispatchQueue.main.async { [weak self] in self?.overlay.escapeAvailable = live }
    })
    self.input = input
    input.start()
    overlay.escapeAvailable = input.escapeAvailable
    // The host trusts the tap only from this line, never from the hello's Input Monitoring
    // preflight: tapCreate can still fail, and the desktop drops its own Escape on true.
    reportEscapeTap()
    let overlay = self.overlay
    Thread.detachNewThread { [self] in
      var buffer = OverlayLineBuffer()
      var chunk = [UInt8](repeating: 0, count: 4096)
      while true {
        let count = read(channel, &chunk, chunk.count)
        if count < 0 && errno == EINTR { continue }
        if count <= 0 { break }
        guard let lines = buffer.append(chunk[0..<count]) else { break }
        for line in lines {
          guard let message = try? JSONSerialization.jsonObject(with: line) as? [String: Any],
            let seq = message["seq"] as? Int, let command = message["command"] as? [String: Any]
          else { continue }
          if command["op"] as? String == "cancelNotice" {
            let reason = command["reason"] as? String ?? "person_panic_chord"
            DispatchQueue.main.async {
              guard !self.isEnded else { return }
              overlay.showStoppingBanner(reason: reason)
              CATransaction.flush()
              self.write { OverlayHideSync.ackLine(seq: seq, hiddenConfirmed: true) }
            }
            continue
          }
          interruptNativeMcp(command, session: native())
          if isEnded { continue }
          DispatchQueue.main.async {
            guard !self.isEnded else { return }
            let gen = self.currentShowGeneration
            let outcome = overlay.apply(command, beforeShow: {
              _ = self.recordShowTransition()
            })
            switch outcome {
            case .hidden:
              overlay.confirmHidden(
                on: self.hideConfirm,
                isCancelled: { self.isEnded },
                isSuperseded: { self.currentShowGeneration != gen },
                completion: { confirmed in
                  self.write { OverlayHideSync.ackLine(seq: seq, hiddenConfirmed: confirmed) }
                })
            case .shown, .unchanged:
              CATransaction.flush()
              self.write { OverlayHideSync.ackLine(seq: seq, hiddenConfirmed: true) }
            }
          }
        }
      }
      end()
      // Only this reader closes the descriptor, after its last read and the queued writes, and
      // under the lock end() shuts it down with, so no shutdown reaches a reused number.
      if closesChannel {
        writes.async { [self] in
          state.lock(); closed = true; close(channel); state.unlock()
        }
      }
    }
  }

  /// Writes the tap's state as it is when the line goes out, so the last line the host reads is
  /// the current state whatever order a change and the first report were queued in.
  private func reportEscapeTap() {
    write { [weak self] in EscapeTapReport.line(live: self?.input?.escapeAvailable ?? false) }
  }

  private func write(_ line: @escaping () -> String) {
    writes.async { [self] in
      guard !isClosedOrEnded else { return }
      _ = writeAllToFileDescriptor(channel, data: Data(line().utf8))
    }
  }

  /// Hides the overlay, stops reporting input and ends the channel's reads; idempotent. The
  /// shutdown happens here, never behind a write blocked on a peer that stopped reading, and
  /// it unblocks that write.
  func end() {
    state.lock()
    let first = !ended
    ended = true
    if first && closesChannel && !closed { shutdown(channel, SHUT_RDWR) }
    state.unlock()
    guard first else { return }
    input?.stop()
    DispatchQueue.main.async { [overlay] in overlay.hide() }
  }
}

/// Runs the overlay when the host opened a connected socket on `--overlay-fd <n>` (or legacy
/// fd 3 when the flag is absent), and never returns then: AppKit needs the main run loop, which
/// also serves the main dispatch queue. Returns when there is no channel, so the caller keeps
/// its plain dispatchMain().
func runOverlayIfConnected(native: McpNativeSession, driverPid: pid_t = 0) {
  let arguments = Array(CommandLine.arguments.dropFirst())
  guard let channel = OverlayChannelFd.resolve(arguments: arguments) else { return }
  var info = stat()
  guard fstat(channel, &info) == 0, (info.st_mode & S_IFMT) == S_IFSOCK else { return }
  // Keep the inherited overlay socket private to this service (never inherited by future children).
  let flags = fcntl(channel, F_GETFD)
  if flags >= 0 {
    _ = fcntl(channel, F_SETFD, flags | FD_CLOEXEC)
  }
  // Initialize AppKit before creating the NSPanel inside OverlayChannel so window-server
  // ordering and drawing never run against an uninitialized NSApplication singleton.
  let app = NSApplication.shared
  app.setActivationPolicy(.accessory)
  let expectedDriverPid = Int64(driverPid)
  retained.append(
    OverlayChannel(
      channel: channel,
      closesChannel: false,
      isDriverPid: { expectedDriverPid > 0 && $0 == expectedDriverPid },
      native: { native }
    ))
  app.run()
}
