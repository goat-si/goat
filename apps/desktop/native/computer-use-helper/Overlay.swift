// Native window border overlay for GOAT 2 computer use: a click-through panel ordered directly
// above the window an agent acts on. Draws the cursor, border and optional status badge,
// and confirms window-server removal before acking a hide.

import AppKit
import QuartzCore

/// Draws the native window border, optional status badge, and agent cursor.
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
  var cursorPoint: CGPoint? {
    didSet { if cursorPoint != oldValue { needsDisplay = true } }
  }

  override func draw(_ dirtyRect: NSRect) {
    if let cursorPoint {
      let point = OverlayCursorProtocol.location(cursorPoint, in: windowRect)
      NSGraphicsContext.saveGraphicsState()
      NSBezierPath(rect: windowRect).addClip()
      // Arrow geometry and colors lifted from GOAT 1's cursor layer (Overlay.swift @ 916b5ccc1b2).
      let arrow = NSBezierPath()
      arrow.move(to: point)
      arrow.line(to: NSPoint(x: point.x, y: point.y - 22))
      arrow.line(to: NSPoint(x: point.x + 6, y: point.y - 16))
      arrow.line(to: NSPoint(x: point.x + 15, y: point.y - 17))
      arrow.close()
      NSColor(srgbRed: 0.27, green: 0.52, blue: 1, alpha: 1).setFill()
      arrow.fill()
      NSColor.white.setStroke()
      arrow.lineWidth = 2
      arrow.stroke()
      NSGraphicsContext.restoreGraphicsState()
    }
    let strokeVisible = showsBorder && borderStyle.visible
    if strokeVisible {
      let borderColor = NSColor(
        srgbRed: CGFloat(borderStyle.red),
        green: CGFloat(borderStyle.green),
        blue: CGFloat(borderStyle.blue),
        alpha: CGFloat(borderStyle.opacity))
      let borderPath = NSBezierPath(
        roundedRect: windowRect.insetBy(dx: -1, dy: -1), xRadius: 10, yRadius: 10)
      borderPath.lineWidth = borderStyle.widthPx
      borderColor.setStroke()
      borderPath.stroke()
    }
    if !statusText.isEmpty && (strokeVisible || showsBorder) {
      let paragraph = NSMutableParagraphStyle()
      paragraph.lineBreakMode = .byTruncatingTail
      let attributes: [NSAttributedString.Key: Any] = [
        .font: NSFont.systemFont(ofSize: 11.5, weight: .medium),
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
        : NSColor(
          srgbRed: CGFloat(OverlayBorderStyle.neutralRed),
          green: CGFloat(OverlayBorderStyle.neutralGreen),
          blue: CGFloat(OverlayBorderStyle.neutralBlue),
          alpha: 0.88)
      let pillPath = NSBezierPath(roundedRect: box, xRadius: 8, yRadius: 8)
      badgeColor.setFill()
      pillPath.fill()
      NSColor.white.withAlphaComponent(0.22).setStroke()
      pillPath.lineWidth = 1
      pillPath.stroke()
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
    // the border (the panel joins every Space).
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
  /// Padding around the target window for the 2px native border.
  private let margin: CGFloat = 12
  private let panel: NSPanel
  private let view = AgentOverlayView(frame: .zero)
  private var targetWindowId: CGWindowID?
  private var borderRequested = true
  private var cursorRequested = false
  private var everOrderedOnScreen = false
  private lazy var follow = OverlayFollowController(
    scheduler: OverlayTimerScheduler(),
    frame: { overlayWindowFrame($0) },
    onFrame: { [weak self] frame in
      self?.place(frame: frame)
    },
    onSteady: { [weak self] in
      self?.keepStacked()
    },
    onBorder: { [weak self] visible in
      guard let self else { return }
      self.view.showsBorder = visible && self.borderRequested
    },
    onIdle: { [weak self] in
      self?.hideOnIdle()
    })
  var escapeAvailable = false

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
    // overlay panel (border or status badge), even if a capture races with a hide.
    panel.sharingType = .none
    // No fade: a hide must be off screen before its ack so captures taken immediately after
    // never contain the border.
    panel.animationBehavior = .none
    // Normal level, ordered just above the target window in place(): a window that covers the
    // target also covers its border, instead of the overlay floating above unrelated apps.
    panel.level = .normal
    panel.collectionBehavior = [.canJoinAllSpaces, .stationary, .fullScreenAuxiliary, .ignoresCycle]
    panel.contentView = view
    view.wantsLayer = true
  }

  /// One command from the host:
  /// - {op:"show", windowId, cursorEnabled?, point?:{x,y}|null, phase, showBorder?, showsBorder?, needsYou?, pid?, escEnabled?}
  /// - {op:"status", message}
  /// - {op:"hide"}
  /// Returns true when the command hid the overlay (requiring window-server sync before ack).
  @discardableResult
  func apply(_ command: [String: Any]) -> Bool {
    if command["op"] as? String == "status", let message = command["message"] as? String {
      if panel.isVisible { view.statusText = message }
      return false
    }
    guard command["op"] as? String == "show", let windowId = command["windowId"] as? Int else {
      hide()
      return true
    }
    if let point = command["point"], !(point is NSNull), OverlayCursorProtocol.point(point) == nil {
      hide()
      return true
    }
    let phase = command["phase"] as? String ?? "resting"
    if OverlayBorderStyle.isHiddenPhase(phase) {
      hide()
      return true
    }
    let showBorder =
      (command["showBorder"] as? Bool) ?? (command["showsBorder"] as? Bool) ?? true
    let needsYou =
      (command["needsYou"] as? Bool == true) || OverlayBorderStyle.isWaitingPhase(phase)
    borderRequested = showBorder
    cursorRequested = command["cursorEnabled"] as? Bool == true
    view.cursorPoint = cursorRequested ? OverlayCursorProtocol.point(command["point"]) : nil
    let resolved = OverlayBorderStyle.resolve(
      phase: phase, needsYou: needsYou, showBorder: showBorder)
    view.borderStyle = resolved
    view.showsBorder = resolved.visible

    let pid = command["pid"] as? Int
    let app =
      pid.flatMap { NSRunningApplication(processIdentifier: pid_t($0))?.localizedName } ?? "app"
    let stopHint =
      escapeAvailable && command["escEnabled"] as? Bool == true
      ? "Esc to stop" : "Stop in GOAT"
    let customStatus = (command["statusText"] as? String)?
      .trimmingCharacters(in: .whitespacesAndNewlines)
    if !showBorder {
      view.statusText = ""
    } else if let customStatus, !customStatus.isEmpty {
      view.statusText = needsYou ? customStatus : "\(customStatus) · \(stopHint)"
    } else if needsYou {
      view.statusText = "Waiting for you · \(app)"
    } else {
      view.statusText = "Agent controlling \(app) · \(stopHint)"
    }

    if !showBorder && view.cursorPoint == nil {
      hide()
      return true
    }

    let previous = targetWindowId
    let targetId = CGWindowID(windowId)
    targetWindowId = targetId
    let followPhase: OverlayFollowPhase =
      (phase == "resting" && !needsYou) ? .resting : .active
    follow.show(windowId: targetId, phase: followPhase)
    if let frame = overlayWindowFrame(targetId) {
      place(frame: frame)
    } else if previous != targetId {
      // Nothing of the new window shows; the old one's border must not stay. For the same
      // window, one empty read is left to the follow controller's miss count.
      panel.orderOut(nil)
    }
    return false
  }

  func hide() {
    follow.hide()
    targetWindowId = nil
    cursorRequested = false
    view.showsBorder = false
    view.cursorPoint = nil
    view.statusText = ""
    panel.orderOut(nil)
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

  private func hideOnIdle() {
    targetWindowId = nil
    view.showsBorder = false
    view.cursorPoint = nil
    panel.orderOut(nil)
  }

  private func place(frame: NSRect?) {
    guard targetWindowId != nil, (borderRequested || (cursorRequested && view.cursorPoint != nil)), let frame else {
      panel.orderOut(nil)
      return
    }
    let panelFrame = frame.insetBy(dx: -margin, dy: -margin)
    if panel.frame != panelFrame {
      panel.setFrame(panelFrame, display: false)
      view.frame = NSRect(origin: .zero, size: panel.frame.size)
    }
    view.windowRect = NSRect(x: margin, y: margin, width: frame.width, height: frame.height)
    view.needsDisplay = true
    keepStacked()
    panel.displayIfNeeded()
  }

  /// Orders the panel above the target only when it is not there already, so a steady window
  /// costs one window list read per tick and no reordering.
  private func keepStacked() {
    guard let targetId = targetWindowId, (borderRequested || (cursorRequested && view.cursorPoint != nil)) else { return }
    let windows = overlayListedWindows()
    let ownPid = Int(getpid())
    if panel.isVisible,
      OverlayOrder.isStacked(
        overlay: CGWindowID(panel.windowNumber), target: targetId, ownPid: ownPid,
        windows: windows)
    {
      return
    }
    // Ordered relative to another app's window number: the window server accepts any window
    // number here, whatever process owns it.
    everOrderedOnScreen = true
    panel.order(.above, relativeTo: Int(targetId))
    if OverlayOrder.raisesToFront(
      target: targetId,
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
  private var closed = false
  /// Guards closed, ended and showGeneration across the reader, the writer queue, main and end().
  private let state = NSLock()
  private var ended = false
  private var showGeneration: UInt64 = 0
  private let overlay: AgentOverlay
  private var input: InputActivity?

  private var isEnded: Bool { state.lock(); defer { state.unlock() }; return ended }
  private var currentShowGeneration: UInt64 {
    state.lock()
    defer { state.unlock() }
    return showGeneration
  }
  private func nextShowGeneration() -> UInt64 {
    state.lock()
    defer { state.unlock() }
    showGeneration &+= 1
    return showGeneration
  }

  /// Call on the main thread. native names the session whose work a pausing hide interrupts.
  init(channel: Int32, closesChannel: Bool, native: @escaping () -> McpNativeSession?) {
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
    }, onEscape: { [weak self] in
      self?.write { "{\"personStop\":\"person_esc\"}\n" }
    })
    self.input = input
    input.start()
    overlay.escapeAvailable = input.escapeAvailable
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
          interruptNativeMcp(command, session: native())
          if isEnded { continue }
          DispatchQueue.main.async {
            guard !self.isEnded else { return }
            let op = command["op"] as? String
            if op == "show" {
              _ = self.nextShowGeneration()
            }
            let gen = self.currentShowGeneration
            let didHide = overlay.apply(command)
            if !didHide {
              _ = self.nextShowGeneration()
            }
            if didHide {
              overlay.confirmHidden(
                on: self.writes,
                isCancelled: { self.isEnded },
                isSuperseded: { self.currentShowGeneration != gen },
                completion: { confirmed in
                  guard !self.closed, !self.isEnded else { return }
                  let line = OverlayHideSync.ackLine(seq: seq, hiddenConfirmed: confirmed)
                  _ = writeAllToFileDescriptor(self.channel, data: Data(line.utf8))
                })
            } else {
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

  private func write(_ line: @escaping () -> String) {
    writes.async { [self] in
      guard !closed, !isEnded else { return }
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
func runOverlayIfConnected(native: McpNativeSession) {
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
  retained.append(OverlayChannel(channel: channel, closesChannel: false, native: { native }))
  app.run()
}
