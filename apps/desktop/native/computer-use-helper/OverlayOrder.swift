// Window-server ordering, cursor owner ordering, border/cursor layout, hide synchronization, and
// follow-controller logic for GOAT 2's native agent cursor and window overlay. Kept pure so
// tests/OverlayOrderTests.swift and tests/OverlayFollowTests.swift can verify every rule without
// AppKit or a live window server.
//
// Lifted from GOAT v1 @ 916b5ccc1b2:
// - apps/desktop/native/computer-use-helper/OverlayOrder.swift (z-ordering, follow controller)
// - apps/desktop/native/computer-use-helper/Overlay.swift:24-31,85,182-187,255-299 (v1 accent blue
//   glow, nested fx/fy point mapping, 24pt margin, minimum-jerk glide curve)
// - apps/desktop/src/preview/CursorStateOrdering.ts:16-45 (AgentCursorOwner monotonic ordering)
// - packages/contracts/src/computerUseOverlay.ts:20-83 (point, owner, phases, hide reasons)
//
// The overlay is a normal-level window ordered directly above the agent's target window, so any
// window covering the target also covers its cursor and border. Pattern from Cua Driver's cursor
// overlay (trycua/cua, MIT: platform-macos/src/cursor/overlay.rs, dispatch_pin_above).

import CoreGraphics
import Darwin
import Foundation

/// One on-screen window as CGWindowListCopyWindowInfo reports it, front to back.
struct OverlayListedWindow: Equatable {
  let windowId: CGWindowID
  let pid: Int
  let layer: Int
  let width: CGFloat
  let height: CGFloat
}

private func parseJsonFiniteDouble(_ raw: Any?) -> Double? {
  guard let num = raw as? NSNumber else { return nil }
  if CFGetTypeID(num) == CFBooleanGetTypeID() { return nil }
  let value = num.doubleValue
  return value.isFinite ? value : nil
}

private func parseJsonNonNegativeInt64(_ raw: Any?) -> Int64? {
  guard let num = raw as? NSNumber else { return nil }
  if CFGetTypeID(num) == CFBooleanGetTypeID() { return nil }
  let d = num.doubleValue
  guard d.isFinite, d >= 0, d.rounded(.towardZero) == d, d < Double(Int64.max) else {
    return nil
  }
  return Int64(d)
}

/// Nested `{fx, fy}` cursor point as a fraction (0...1) of the target window/screenshot.
/// Lifted from GOAT v1 `packages/contracts/src/computerUseOverlay.ts:20-26` and
/// `apps/desktop/native/computer-use-helper/Overlay.swift:182-187,255-258` @ 916b5ccc1b2.
struct OverlayCursorPoint: Equatable {
  let fx: Double
  let fy: Double

  static func parse(_ raw: Any?) -> OverlayCursorPoint? {
    guard let dict = raw as? [String: Any],
      let fx = parseJsonFiniteDouble(dict["fx"]),
      let fy = parseJsonFiniteDouble(dict["fy"]),
      fx >= 0.0, fx <= 1.0, fy >= 0.0, fy <= 1.0
    else { return nil }
    return OverlayCursorPoint(fx: fx, fy: fy)
  }

  /// Maps screenshot-top-down `(fx, fy)` onto Cocoa bottom-up view coordinates inside `windowRect`.
  func viewPoint(windowRect: CGRect) -> CGPoint {
    CGPoint(
      x: windowRect.minX + CGFloat(fx) * windowRect.width,
      y: windowRect.minY + CGFloat(1.0 - fy) * windowRect.height)
  }
}

/// Key uniquely identifying one cursor owner stream `(environmentId, runId, turnId, targetId)`.
struct OverlayCursorOwnerKey: Hashable {
  let environmentId: String
  let runId: String
  let turnId: String
  let targetId: String
}

/// Key uniquely identifying one turn `(environmentId, runId, turnId)` across target switches.
struct OverlayCursorTurnKey: Hashable {
  let environmentId: String
  let runId: String
  let turnId: String
}

/// Host-owned cursor identity with monotonic `generation` and `sequence`.
/// Lifted from GOAT v1 `packages/contracts/src/computerUseOverlay.ts:51-59` @ 916b5ccc1b2.
struct OverlayCursorOwner: Equatable {
  let environmentId: String
  let runId: String
  let turnId: String
  let targetId: String
  let generation: Int64
  let sequence: Int64

  var ownerKey: OverlayCursorOwnerKey {
    OverlayCursorOwnerKey(
      environmentId: environmentId, runId: runId, turnId: turnId, targetId: targetId)
  }

  var turnKey: OverlayCursorTurnKey {
    OverlayCursorTurnKey(environmentId: environmentId, runId: runId, turnId: turnId)
  }

  static func parse(_ raw: Any?) -> OverlayCursorOwner? {
    guard let dict = raw as? [String: Any],
      let environmentId = (dict["environmentId"] as? String)?.trimmingCharacters(
        in: .whitespacesAndNewlines), !environmentId.isEmpty,
      let runId = (dict["runId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
      !runId.isEmpty,
      let turnId = (dict["turnId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
      !turnId.isEmpty,
      let targetId = (dict["targetId"] as? String)?.trimmingCharacters(
        in: .whitespacesAndNewlines), !targetId.isEmpty,
      let generation = parseJsonNonNegativeInt64(dict["generation"]),
      let sequence = parseJsonNonNegativeInt64(dict["sequence"])
    else { return nil }
    return OverlayCursorOwner(
      environmentId: environmentId,
      runId: runId,
      turnId: turnId,
      targetId: targetId,
      generation: generation,
      sequence: sequence)
  }

  func sameOwner(_ other: OverlayCursorOwner) -> Bool {
    environmentId == other.environmentId
      && runId == other.runId
      && turnId == other.turnId
      && targetId == other.targetId
  }
}

/// Monotonic surface ordering for scoped cursor updates.
/// Lifted from GOAT v1 `apps/desktop/src/preview/CursorStateOrdering.ts:16-45` @ 916b5ccc1b2.
enum OverlayCursorOrdering {
  struct AcceptedState: Equatable {
    let identity: OverlayCursorOwner
    let hidden: Bool
  }

  static func isDownPhase(_ phase: String) -> Bool {
    phase == "hidden" || phase == "yielded"
  }

  static func accepts(
    previous: AcceptedState?,
    identity: OverlayCursorOwner,
    phase: String,
    allowSameSequence: Bool = false
  ) -> Bool {
    guard let previous else { return true }
    if previous.identity.sameOwner(identity) {
      if identity.generation != previous.identity.generation {
        return identity.generation > previous.identity.generation
      }
      if previous.hidden {
        // v1 CursorStateOrdering.ts:29-33: never revive a hidden/yielded cursor in the same
        // generation, but still accept a newer-sequence terminal hide/yield.
        return isDownPhase(phase) && identity.sequence > previous.identity.sequence
      }
      return allowSameSequence
        ? identity.sequence >= previous.identity.sequence
        : identity.sequence > previous.identity.sequence
    }
    return previous.hidden || identity.generation > previous.identity.generation
  }
}

/// Pure cancel-banner state for the Esc panic-chord overlay.
enum OverlayCancelBannerState: Equatable {
  case idle
  case stopping(reason: String)
}

/// Pure status-pill copy formatter honoring `plan.escEnabled`, live `escapeAvailable` panic-chord
/// liveness, and `OverlayCancelBannerState`. Never advertises bare `Esc` (the tap only triggers on
/// `Cmd+Shift+Esc` / `Ctrl+Shift+Esc`).
enum OverlayStatusCopy {
  static let panicChordHint = "press ⌘⇧Esc to stop"
  static let fallbackStopHint = "use Stop in GOAT"

  static func stopHint(escEnabled: Bool, escapeAvailable: Bool) -> String {
    (escEnabled && escapeAvailable) ? panicChordHint : fallbackStopHint
  }

  static func format(
    app: String,
    customStatus: String?,
    needsYou: Bool,
    showBorder: Bool,
    escEnabled: Bool,
    escapeAvailable: Bool,
    cancelBanner: OverlayCancelBannerState = .idle
  ) -> String {
    if !showBorder { return "" }
    if case .stopping = cancelBanner {
      return "Stopping… (\(app))"
    }
    let hint = stopHint(escEnabled: escEnabled, escapeAvailable: escapeAvailable)
    if let customStatus, !customStatus.isEmpty {
      return needsYou ? customStatus : "\(customStatus) · \(hint)"
    }
    if needsYou {
      return "Waiting for you · \(app)"
    }
    return "GOAT is using \(app) — \(hint)"
  }
}

/// Pure layout and animation math lifted from GOAT v1
/// `apps/desktop/native/computer-use-helper/Overlay.swift:85,286-295` @ 916b5ccc1b2.
enum OverlayCursorLayout {
  /// Room around the target window for the glow/border and a cursor at its edge.
  static let margin: CGFloat = 24

  static func glideDuration(distance: CGFloat) -> Double {
    min(0.45, max(0.15, 0.15 + 0.075 * log2(1.0 + Double(max(0, distance)) / 16.0)))
  }

  static func minimumJerkProgress(_ t: Double) -> Double {
    let clamped = min(1.0, max(0.0, t))
    return 10.0 * pow(clamped, 3) - 15.0 * pow(clamped, 4) + 6.0 * pow(clamped, 5)
  }

  /// Positions the optional cursor name pill cleanly below-right of the cursor arrow tip `(0,0)`,
  /// clamping inside the overlay panel bounds when near the right or bottom edge.
  static func labelOrigin(
    cursorPoint: CGPoint,
    labelSize: CGSize,
    panelSize: CGSize
  ) -> CGPoint {
    let pad: CGFloat = 2
    let defaultX = cursorPoint.x + 14
    let defaultY = cursorPoint.y - 20 - labelSize.height
    var x = defaultX
    if x + labelSize.width + pad > panelSize.width {
      x = max(pad, cursorPoint.x - labelSize.width - 8)
    }
    var y = defaultY
    if y < pad {
      y = min(panelSize.height - labelSize.height - pad, cursorPoint.y + 8)
    }
    return CGPoint(
      x: max(pad, min(x, max(pad, panelSize.width - labelSize.width - pad))),
      y: max(pad, min(y, max(pad, panelSize.height - labelSize.height - pad))))
  }
}

/// Visual tokens for GOAT 1's native window glow border + needsYou highlight.
/// Lifted from GOAT v1 `apps/desktop/native/computer-use-helper/Overlay.swift:24-31` @ 916b5ccc1b2:
/// - Accent blue glow: sRGB (0.27, 0.52, 1.0), 4px at 0.90 opacity when acting/moving,
///   2px at 0.45 opacity when thinking/resting
/// - Waiting for user (`needsYou`): #0169CC, 4px at 0.90 opacity
enum OverlayBorderStyle {
  static let activeWidthPx: CGFloat = 4
  static let idleWidthPx: CGFloat = 2
  static let activeOpacity: Double = 0.9
  static let idleOpacity: Double = 0.45
  static let accentRed: Double = 0.27
  static let accentGreen: Double = 0.52
  static let accentBlue: Double = 1.0
  static let needsYouRed: Double = 1.0 / 255.0
  static let needsYouGreen: Double = 105.0 / 255.0
  static let needsYouBlue: Double = 204.0 / 255.0

  struct Resolved: Equatable {
    let visible: Bool
    let widthPx: CGFloat
    let red: Double
    let green: Double
    let blue: Double
    let opacity: Double
    let needsYou: Bool
  }

  static func isHiddenPhase(_ phase: String) -> Bool {
    phase == "hidden" || phase == "yielded"
  }

  static func isWaitingPhase(_ phase: String) -> Bool {
    phase == "waiting" || phase == "needs_you"
  }

  static func isActingPhase(_ phase: String) -> Bool {
    phase == "moving" || phase == "acting" || isWaitingPhase(phase)
  }

  static func resolve(phase: String, needsYou: Bool, showBorder: Bool) -> Resolved {
    if !showBorder || isHiddenPhase(phase) {
      return Resolved(
        visible: false,
        widthPx: idleWidthPx,
        red: accentRed,
        green: accentGreen,
        blue: accentBlue,
        opacity: 0,
        needsYou: false)
    }
    let waiting = needsYou || isWaitingPhase(phase)
    let acting = waiting || isActingPhase(phase)
    return Resolved(
      visible: true,
      widthPx: acting ? activeWidthPx : idleWidthPx,
      red: waiting ? needsYouRed : accentRed,
      green: waiting ? needsYouGreen : accentGreen,
      blue: waiting ? needsYouBlue : accentBlue,
      opacity: acting ? activeOpacity : idleOpacity,
      needsYou: waiting)
  }
}

/// Resolved rendering plan produced by `OverlayCommandReducer` for a single fd 3 `show` command.
struct OverlayShowPlan: Equatable {
  let windowId: CGWindowID
  let pid: Int?
  let phase: String
  let point: OverlayCursorPoint?
  let showCursor: Bool
  let showBorder: Bool
  let showNameLabel: Bool
  let cursorLabel: String
  let needsYou: Bool
  let escEnabled: Bool
  /// The window is staged beside GOAT: its border stays while the agent thinks.
  let hold: Bool
  let customStatus: String?
  let borderStyle: OverlayBorderStyle.Resolved
  /// The scoped owner that sent this show (nil for an unscoped show).
  let owner: OverlayCursorOwner?

  var cursorVisible: Bool { showCursor && point != nil }
  var animateMovement: Bool { phase == "moving" || phase == "acting" }
  var followPhase: OverlayFollowPhase { (phase == "resting" && !needsYou && !hold) ? .resting : .active }
  /// v1 agentBrowserCursorOpacity (`apps/web/src/components/preview/agentBrowserCursorLogic.ts:3-6`
  /// @ `916b5ccc1b2`): a resting agent cursor is dimmed to 0.35, every other visible phase draws at
  /// full opacity, the same as the TS preview, app picture and recording cursors.
  var cursorOpacity: Float { (phase == "resting" && !needsYou) ? 0.35 : 1.0 }

  func thinkVisible(reducedMotion: Bool) -> Bool {
    phase == "thinking" && !reducedMotion && cursorVisible
  }
}

/// When an acting show plays the click ring (v1 `apps/web/src/browser/recordingCompositor.ts:157-183`
/// @ `916b5ccc1b2`: a 20 pt ring at the tip that grows to 1.5x and fades from 0.9 over 600 ms): once per
/// new owner identity or sequence, with a visible cursor, never under reduced motion. A redraw of the
/// same owner, generation and sequence (overlay-only or after a capture hide) does not ring again.
struct OverlayClickRingGate {
  static let radius: CGFloat = 20
  static let lineWidth: CGFloat = 2
  static let fillAlpha: CGFloat = 0.15
  static let startOpacity: Float = 0.9
  static let endScale: CGFloat = 1.5
  static let duration: Double = 0.6

  private var last: OverlayCursorOwner?

  mutating func shouldRing(_ plan: OverlayShowPlan, reducedMotion: Bool) -> Bool {
    guard plan.phase == "acting", plan.cursorVisible, !reducedMotion, let owner = plan.owner
    else { return false }
    if last == owner { return false }
    last = owner
    return true
  }
}

enum OverlayApplyOutcome: Equatable {
  case hidden
  case shown
  case unchanged
}

enum OverlayApplyPlan: Equatable {
  case ignore
  case status(message: String)
  case hide(reason: String?)
  case show(OverlayShowPlan)

  var outcome: OverlayApplyOutcome {
    switch self {
    case .ignore, .status:
      return .unchanged
    case .hide:
      return .hidden
    case .show:
      return .shown
    }
  }
}

/// Monotonic show generation used by `OverlayChannel` to detect whether an in-flight `confirmHidden`
/// was superseded by a newer `.shown` transition. Increments ONLY on `.shown` (never on `.hidden`
/// or `.unchanged` no-ops/status updates).
struct OverlayShowGeneration: Equatable {
  private(set) var value: UInt64 = 0

  @discardableResult
  mutating func record(_ outcome: OverlayApplyOutcome) -> UInt64 {
    if outcome == .shown {
      value &+= 1
    }
    return value
  }
}

/// Pure command reducer for fd 3 overlay JSON messages: enforces per-owner and per-turn
/// `AgentCursorOwner` monotonic ordering (with preserved tombstones across concurrent runs),
/// capture-hide preservation, overlay-only redraws, and independent `showCursor`,
/// `showNameLabel`, and `showBorder` settings.
struct OverlayCommandReducer {
  private static let maxTrackedOwners = 64

  private struct TurnRecord: Equatable {
    let targetId: String
    let generation: Int64
    let hidden: Bool
  }

  private var owners: [OverlayCursorOwnerKey: OverlayCursorOrdering.AcceptedState] = [:]
  private var ownerOrder: [OverlayCursorOwnerKey] = []
  private var turnActive: [OverlayCursorTurnKey: TurnRecord] = [:]
  private var turnOrder: [OverlayCursorTurnKey] = []
  private var activeOwner: OverlayCursorOwnerKey?
  private var allowRestoreSameSequence = false

  /// Most recently active scoped owner's state (nil if no scoped owner is currently active).
  var accepted: OverlayCursorOrdering.AcceptedState? {
    activeOwner.flatMap { owners[$0] }
  }

  mutating func reset() {
    owners.removeAll()
    ownerOrder.removeAll()
    turnActive.removeAll()
    turnOrder.removeAll()
    activeOwner = nil
    allowRestoreSameSequence = false
  }

  /// Called when the resting idle timer (OverlayRestDelay) hides the overlay so a subsequent show at the same
  /// sequence can redraw cleanly without appearing stale.
  mutating func markIdleHidden() {
    allowRestoreSameSequence = true
  }

  private func acceptsScoped(
    identity: OverlayCursorOwner,
    phase: String,
    allowSameSequence: Bool
  ) -> Bool {
    let ownerKey = identity.ownerKey
    if let prevOwner = owners[ownerKey] {
      guard
        OverlayCursorOrdering.accepts(
          previous: prevOwner, identity: identity, phase: phase,
          allowSameSequence: allowSameSequence)
      else {
        return false
      }
    }
    let turnKey = identity.turnKey
    if let turn = turnActive[turnKey], turn.targetId != identity.targetId {
      // Different target within the SAME turn (A -> B -> A): any strictly older generation
      // (< turn.generation) is always stale even after the newer target ends (e.g. a replayed
      // overlayOnly event for A after B is evicted). Equal generation cannot overtake a live target.
      guard
        identity.generation > turn.generation
          || (identity.generation == turn.generation && turn.hidden)
      else {
        return false
      }
    }
    return true
  }

  private mutating func recordOwner(
    _ identity: OverlayCursorOwner,
    hidden: Bool,
    setActiveOnScreen: Bool
  ) {
    let ownerKey = identity.ownerKey
    owners[ownerKey] = OverlayCursorOrdering.AcceptedState(identity: identity, hidden: hidden)
    if let idx = ownerOrder.firstIndex(of: ownerKey) {
      ownerOrder.remove(at: idx)
    }
    ownerOrder.append(ownerKey)

    if setActiveOnScreen {
      activeOwner = ownerKey
    } else if activeOwner == ownerKey {
      activeOwner = nil
    }

    while ownerOrder.count > Self.maxTrackedOwners {
      if let idx = ownerOrder.firstIndex(where: { $0 != activeOwner }) {
        let evicted = ownerOrder.remove(at: idx)
        owners.removeValue(forKey: evicted)
      } else {
        break
      }
    }

    let turnKey = identity.turnKey
    let prevTurn = turnActive[turnKey]
    if prevTurn == nil
      || prevTurn!.targetId == identity.targetId
      || identity.generation > prevTurn!.generation
      || (identity.generation == prevTurn!.generation && prevTurn!.hidden)
    {
      turnActive[turnKey] = TurnRecord(
        targetId: identity.targetId, generation: identity.generation, hidden: hidden)
      if let idx = turnOrder.firstIndex(of: turnKey) {
        turnOrder.remove(at: idx)
      }
      turnOrder.append(turnKey)
      let activeTurnKey = activeOwner.flatMap { owners[$0]?.identity.turnKey }
      while turnOrder.count > Self.maxTrackedOwners {
        if let idx = turnOrder.firstIndex(where: { $0 != activeTurnKey }) {
          let evicted = turnOrder.remove(at: idx)
          turnActive.removeValue(forKey: evicted)
        } else {
          break
        }
      }
    }
  }

  mutating func apply(_ command: [String: Any]) -> OverlayApplyPlan {
    let op = command["op"] as? String
    if op == "status", let message = command["message"] as? String {
      return .status(message: message)
    }

    let rawIdentity = command["identity"] ?? command["owner"]
    let identity: OverlayCursorOwner?
    if let rawIdentity {
      guard let parsed = OverlayCursorOwner.parse(rawIdentity) else {
        // Present-but-malformed identity is rejected rather than treated as unscoped.
        return .ignore
      }
      identity = parsed
    } else {
      identity = nil
    }
    let overlayOnly = (command["overlayOnly"] as? Bool) == true

    if op == "hide" {
      let reason = command["reason"] as? String
      let phase = command["phase"] as? String
      return applyHide(
        identity: identity, phase: phase, reason: reason, overlayOnly: overlayOnly)
    }

    guard op == "show", let rawWindowId = parseJsonNonNegativeInt64(command["windowId"]) else {
      return applyHide(
        identity: identity, phase: command["phase"] as? String,
        reason: command["reason"] as? String, overlayOnly: false)
    }

    let phase = (command["phase"] as? String) ?? "resting"
    if OverlayBorderStyle.isHiddenPhase(phase) {
      let reason = (command["reason"] as? String) ?? "idle"
      return applyHide(
        identity: identity, phase: phase, reason: reason, overlayOnly: overlayOnly)
    }

    if let identity {
      let allowSame = overlayOnly || allowRestoreSameSequence
      guard acceptsScoped(identity: identity, phase: phase, allowSameSequence: allowSame) else {
        return .ignore
      }
      let showCursor = (command["showCursor"] as? Bool) ?? true
      let showBorder =
        (command["showBorder"] as? Bool) ?? (command["showsBorder"] as? Bool) ?? true
      if !showCursor && !showBorder {
        recordOwner(identity, hidden: false, setActiveOnScreen: false)
        allowRestoreSameSequence = true
        return .hide(reason: "idle")
      }
      recordOwner(identity, hidden: false, setActiveOnScreen: true)
      allowRestoreSameSequence = false
    } else {
      if let activeOwner, let state = owners[activeOwner], !state.hidden {
        // v1 CursorStateOrdering.ts:60-70 (`acceptsLegacyPointer`): an unscoped show must never
        // overwrite or clobber an active scoped owner.
        return .ignore
      }
      let showCursor = (command["showCursor"] as? Bool) ?? true
      let showBorder =
        (command["showBorder"] as? Bool) ?? (command["showsBorder"] as? Bool) ?? true
      if !showCursor && !showBorder {
        allowRestoreSameSequence = true
        return .hide(reason: "idle")
      }
    }

    let showCursor = (command["showCursor"] as? Bool) ?? true
    let showBorder =
      (command["showBorder"] as? Bool) ?? (command["showsBorder"] as? Bool) ?? true
    let point = OverlayCursorPoint.parse(command["point"])
    let needsYou =
      (command["needsYou"] as? Bool == true) || OverlayBorderStyle.isWaitingPhase(phase)
    let rawLabel = (command["cursorLabel"] as? String)?
      .trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
    let cursorLabel = Self.truncateLabel(rawLabel, maxLength: 28)
    let showNameLabel =
      showCursor && (command["showNameLabel"] as? Bool == true) && !cursorLabel.isEmpty
    let pid = parseJsonNonNegativeInt64(command["pid"]).map { Int($0) }
    let escEnabled = (command["escEnabled"] as? Bool) == true
    let customStatus = (command["statusText"] as? String)?
      .trimmingCharacters(in: .whitespacesAndNewlines)
    let borderStyle = OverlayBorderStyle.resolve(
      phase: phase, needsYou: needsYou, showBorder: showBorder)

    return .show(
      OverlayShowPlan(
        windowId: CGWindowID(rawWindowId),
        pid: pid,
        phase: phase,
        point: point,
        showCursor: showCursor,
        showBorder: showBorder,
        showNameLabel: showNameLabel,
        cursorLabel: cursorLabel,
        needsYou: needsYou,
        escEnabled: escEnabled,
        hold: (command["hold"] as? Bool) == true,
        customStatus: customStatus.flatMap { $0.isEmpty ? nil : $0 },
        borderStyle: borderStyle,
        owner: identity))
  }

  private mutating func applyHide(
    identity: OverlayCursorOwner?,
    phase rawPhase: String?,
    reason: String?,
    overlayOnly: Bool
  ) -> OverlayApplyPlan {
    if reason == "capture" {
      allowRestoreSameSequence = true
      return .hide(reason: "capture")
    }
    if overlayOnly {
      if let identity {
        guard acceptsScoped(identity: identity, phase: "hidden", allowSameSequence: true) else {
          return .ignore
        }
        let isCurrentlyShown = activeOwner == nil || activeOwner == identity.ownerKey
        recordOwner(identity, hidden: false, setActiveOnScreen: false)
        allowRestoreSameSequence = true
        return isCurrentlyShown ? .hide(reason: reason ?? "idle") : .ignore
      }
      activeOwner = nil
      allowRestoreSameSequence = true
      return .hide(reason: reason ?? "idle")
    }
    if let identity {
      let phase: String
      if let rawPhase, OverlayCursorOrdering.isDownPhase(rawPhase) {
        phase = rawPhase
      } else {
        phase = reason == "takeover" ? "yielded" : "hidden"
      }
      guard acceptsScoped(identity: identity, phase: phase, allowSameSequence: false) else {
        return .ignore
      }
      let isCurrentlyShown = activeOwner == nil || activeOwner == identity.ownerKey
      recordOwner(identity, hidden: true, setActiveOnScreen: false)
      if isCurrentlyShown {
        allowRestoreSameSequence = false
        return .hide(reason: reason)
      }
      // Another live run owns the visible panel: record this owner's tombstone without hiding it.
      return .ignore
    }
    // Unscoped host hide:
    // - Safety hides (`human_input`, `screen_locked`, or `nil` emergency stop) reset turn gates
    //   so a resumed session draws cleanly while preserving per-owner tombstones.
    // - Bind-only/cleanup `idle` hides clear `activeOwner` without reopening superseded turn gates.
    if reason == nil || reason == "human_input" || reason == "screen_locked" {
      turnActive.removeAll()
      turnOrder.removeAll()
    }
    activeOwner = nil
    allowRestoreSameSequence = false
    return .hide(reason: reason)
  }

  private static func truncateLabel(_ value: String, maxLength: Int) -> String {
    guard value.count > maxLength else { return value }
    return String(value.prefix(max(1, maxLength - 1))) + "…"
  }
}

/// Bounded confirmation that a hidden overlay has left the window server before a screenshot
/// capture proceeds. Runs on a non-main queue and fails closed when visibility persists.
enum OverlayHideSync {
  static let defaultMaxPolls = 10
  static let defaultPollInterval: TimeInterval = 0.005

  static func waitUntilHidden(
    isStillVisible: () -> Bool,
    maxPolls: Int = defaultMaxPolls,
    pollInterval: TimeInterval = defaultPollInterval,
    shouldCancel: () -> Bool = { false },
    sleep: (TimeInterval) -> Void
  ) -> Bool {
    if shouldCancel() { return false }
    if !isStillVisible() { return true }
    let limit = max(0, maxPolls)
    for _ in 0..<limit {
      if shouldCancel() { return false }
      sleep(pollInterval)
      if shouldCancel() { return false }
      if !isStillVisible() { return true }
    }
    return !shouldCancel() && !isStillVisible()
  }

  /// Formats the JSONL overlay acknowledgement line. Fails closed with `hide_unconfirmed`
  /// when window-server absence could not be confirmed within the bounded deadline.
  static func ackLine(seq: Int, hiddenConfirmed: Bool) -> String {
    if hiddenConfirmed {
      return "{\"ack\":\(seq),\"ok\":true}\n"
    }
    return "{\"ack\":\(seq),\"ok\":false,\"reason\":\"hide_unconfirmed\"}\n"
  }
}

enum OverlayOrder {
  /// Whether the overlay must also be raised with orderFrontRegardless after ordering it above
  /// the target. macOS can leave a normal-level window from another process behind a target
  /// that is already frontmost even after `order(.above, relativeTo:)`. Raising is safe only
  /// then: for a target in the background it would put the overlay over the person's own app.
  ///
  /// `windows` is front to back. True only when the target is a normal-level (layer 0) window of
  /// the frontmost app and no other normal-level window of that app with a real size is in front
  /// of it. `ownPid` is skipped, so the overlay itself never counts as covering the target.
  static func raisesToFront(
    target: CGWindowID, frontmostPid: Int?, ownPid: Int, windows: [OverlayListedWindow]
  ) -> Bool {
    guard let frontmostPid,
      let found = windows.first(where: { $0.windowId == target }),
      found.layer == 0, found.pid == frontmostPid
    else { return false }
    for window in windows {
      if window.windowId == target { return true }
      if window.pid == ownPid || window.layer != 0 || window.pid != frontmostPid { continue }
      if window.width > 1 && window.height > 1 { return false }
    }
    return false
  }

  /// Whether the overlay already sits where place() would put it: in front of the target with no
  /// other app's normal-level window of a real size between them. Then ordering again would only
  /// repeat the same stacking, so place() skips it. `windows` is front to back.
  static func isStacked(
    overlay: CGWindowID, target: CGWindowID, ownPid: Int, windows: [OverlayListedWindow]
  ) -> Bool {
    guard let overlayIndex = windows.firstIndex(where: { $0.windowId == overlay }),
      let targetIndex = windows.firstIndex(where: { $0.windowId == target }),
      overlayIndex < targetIndex
    else { return false }
    return !windows[(overlayIndex + 1)..<targetIndex].contains {
      $0.pid != ownPid && $0.layer == 0 && $0.width > 1 && $0.height > 1
    }
  }
}

protocol OverlaySchedule: AnyObject {
  func cancel()
}

protocol OverlayScheduling {
  func schedule(every: TimeInterval, repeats: Bool, handler: @escaping () -> Void)
    -> OverlaySchedule
}

private final class OverlayTimerSchedule: OverlaySchedule {
  private var timer: Timer?

  init(timer: Timer) { self.timer = timer }

  func cancel() {
    timer?.invalidate()
    timer = nil
  }

  deinit { cancel() }
}

final class OverlayTimerScheduler: OverlayScheduling {
  func schedule(every: TimeInterval, repeats: Bool, handler: @escaping () -> Void)
    -> OverlaySchedule
  {
    OverlayTimerSchedule(
      timer: Timer.scheduledTimer(withTimeInterval: every, repeats: repeats) { _ in handler() })
  }
}

enum OverlayFollowPhase {
  case active
  case resting
}

final class OverlayFollowController {
  /// Follow ticks in a row without the target's frame before the border goes. One empty read
  /// happens while a window moves between Spaces or the list is rebuilt, and must not blink it.
  static let missLimit = 3

  private let scheduler: OverlayScheduling
  private let frame: (CGWindowID) -> CGRect?
  private let onFrame: (CGRect?) -> Void
  private let onSteady: () -> Void
  private let onBorder: (Bool) -> Void
  private let onIdle: () -> Void
  private let restDelay: TimeInterval
  private var generation = 0
  private var idleGeneration = 0
  private var target: CGWindowID?
  private var follow: OverlaySchedule?
  private var idle: OverlaySchedule?
  private var lastFrame: CGRect?
  private var misses = 0
  private var borderVisible = false

  /// `onFrame` gets a frame only when it changed, and nil once the target has been missing for
  /// `missLimit` ticks. `onSteady` runs on a tick whose frame did not change, so the caller can
  /// repair stacking without placing the panel again.
  init(
    restDelay: TimeInterval = OverlayRestDelay.standard,
    scheduler: OverlayScheduling,
    frame: @escaping (CGWindowID) -> CGRect?,
    onFrame: @escaping (CGRect?) -> Void,
    onSteady: @escaping () -> Void = {},
    onBorder: @escaping (Bool) -> Void,
    onIdle: @escaping () -> Void = {}
  ) {
    self.restDelay = restDelay
    self.scheduler = scheduler
    self.frame = frame
    self.onFrame = onFrame
    self.onSteady = onSteady
    self.onBorder = onBorder
    self.onIdle = onIdle
  }

  /// A show for the window already followed keeps its follow timer and frame, so a phase change
  /// neither restarts following nor hides the border.
  func show(windowId: CGWindowID, phase: OverlayFollowPhase) {
    if target != windowId || follow == nil {
      generation += 1
      cancelSchedules()
      target = windowId
      lastFrame = nil
      misses = 0
      let owner = generation
      follow = scheduler.schedule(every: 0.25, repeats: true) { [weak self] in
        guard let self, self.generation == owner, self.target == windowId else { return }
        self.tick(windowId)
      }
    } else {
      idle?.cancel()
      idle = nil
    }
    setBorder(true)
    idleGeneration += 1
    if phase == .resting {
      let owner = generation
      let idleOwner = idleGeneration
      idle = scheduler.schedule(every: restDelay, repeats: false) { [weak self] in
        guard let self, self.generation == owner, self.idleGeneration == idleOwner,
          self.target == windowId
        else { return }
        self.target = nil
        self.setBorder(false)
        self.onIdle()
        self.cancelSchedules()
      }
    }
  }

  func hide() {
    generation += 1
    cancelSchedules()
    target = nil
    lastFrame = nil
    misses = 0
    setBorder(false)
  }

  private func tick(_ windowId: CGWindowID) {
    guard let next = frame(windowId) else {
      misses += 1
      if misses == Self.missLimit {
        lastFrame = nil
        onFrame(nil)
      }
      return
    }
    misses = 0
    if next == lastFrame {
      onSteady()
    } else {
      lastFrame = next
      onFrame(next)
    }
  }

  private func setBorder(_ visible: Bool) {
    guard borderVisible != visible else { return }
    borderVisible = visible
    onBorder(visible)
  }

  private func cancelSchedules() {
    follow?.cancel()
    follow = nil
    idle?.cancel()
    idle = nil
  }

  deinit { cancelSchedules() }
}

struct OverlayLineBuffer {
  static let maxBytes = 1_048_576

  let limit: Int
  private(set) var bytes: [UInt8] = []

  init(limit: Int = OverlayLineBuffer.maxBytes) {
    self.limit = limit
  }

  mutating func append(_ chunk: ArraySlice<UInt8>) -> [Data]? {
    bytes.append(contentsOf: chunk)
    var lines: [Data] = []
    while let end = bytes.firstIndex(of: 0x0A) {
      if end > limit {
        bytes.removeAll(keepingCapacity: false)
        return nil
      }
      lines.append(Data(bytes[0..<end]))
      bytes.removeSubrange(0...end)
    }
    if bytes.count > limit {
      bytes.removeAll(keepingCapacity: false)
      return nil
    }
    return lines
  }
}

@discardableResult
func writeAllBytes(
  _ data: Data,
  writeChunk: (UnsafeRawPointer, Int) -> Int,
  lastError: () -> Int32
) -> (ok: Bool, errorCode: Int32) {
  guard !data.isEmpty else { return (true, 0) }
  return data.withUnsafeBytes { bytes in
    guard let base = bytes.baseAddress else { return (true, 0) }
    var offset = 0
    while offset < bytes.count {
      let written = writeChunk(base.advanced(by: offset), bytes.count - offset)
      if written < 0 {
        let code = lastError()
        if code == EINTR { continue }
        return (false, code)
      }
      if written == 0 { return (false, EPIPE) }
      offset += written
    }
    return (true, 0)
  }
}

@discardableResult
func writeAllToFileDescriptor(_ fd: Int32, data: Data) -> (ok: Bool, errorCode: Int32) {
  writeAllBytes(
    data,
    writeChunk: { Darwin.write(fd, $0, $1) },
    lastError: { errno })
}

/// How long a resting cursor stays parked where the agent last acted before it hides (`--rest-ms <n>` or `--rest-ms=<n>`,
/// passed by a host whose operator set one). The value is cosmetic, so an absent, malformed, repeated or out-of-range flag
/// means the standard delay.
enum OverlayRestDelay {
  static let flag = "--rest-ms"
  static let standard: TimeInterval = 2
  static let rangeMs = 250...10_000

  static func resolve(arguments: [String]) -> TimeInterval {
    var values: [String] = []
    var rest = arguments.prefix { $0 != "--" }
    while let argument = rest.popFirst() {
      if argument == flag {
        values.append(rest.popFirst() ?? "")
      } else if argument.hasPrefix(flag + "=") {
        values.append(String(argument.dropFirst(flag.count + 1)))
      }
    }
    guard values.count == 1, let raw = values.first, let ms = Int(raw), String(ms) == raw, rangeMs.contains(ms) else {
      return standard
    }
    return TimeInterval(ms) / 1000
  }
}

/// Resolves the overlay/safety Unix socket descriptor passed by the host (`--overlay-fd <n>` or
/// `--overlay-fd=<n>`), allowing `posix_spawn` without `pre_exec` on macOS.
///
/// - Absent flag: returns `legacyFd` (3) so older hosts keep working.
/// - Present flag: accepts only a single canonical base-10 `Int32 >= 3`; fails closed (`nil`) on
///   missing, malformed, stdio (`0..2`), overflow, or duplicate flags.
enum OverlayChannelFd {
  static let flag = "--overlay-fd"
  static let legacyFd: Int32 = 3

  static func resolve(arguments: [String]) -> Int32? {
    var parsed: Int32?
    var sawFlag = false
    var index = 0
    while index < arguments.count {
      let arg = arguments[index]
      if arg == "--" { break }
      let rawValue: String?
      if arg == flag {
        guard !sawFlag else { return nil }
        sawFlag = true
        guard index + 1 < arguments.count else { return nil }
        rawValue = arguments[index + 1]
        index += 2
      } else if arg.hasPrefix(flag + "=") {
        guard !sawFlag else { return nil }
        sawFlag = true
        rawValue = String(arg.dropFirst(flag.count + 1))
        index += 1
      } else {
        rawValue = nil
        index += 1
      }
      if let rawValue {
        guard let fd = parseStrictFd(rawValue) else { return nil }
        parsed = fd
      }
    }
    return sawFlag ? parsed : legacyFd
  }

  private static func parseStrictFd(_ raw: String) -> Int32? {
    guard !raw.isEmpty else { return nil }
    if raw.count > 1 && raw.first == "0" { return nil }
    guard raw.utf8.allSatisfy({ $0 >= 0x30 && $0 <= 0x39 }) else { return nil }
    guard let value = Int32(raw), value >= legacyFd else { return nil }
    return value
  }
}
