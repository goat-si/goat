import Foundation

/// Action the host view should take on each display-link tick while converging a resize.
enum TerminalResizeConvergenceAction: Equatable {
  /// Re-sync the IOSurface layer bounds and issue a coalesced draw; keep the display link active.
  case redrawAndContinue
  /// Issue one final coalesced draw at the settled size and stop the display link.
  case redrawAndStop
  /// Stop the display link without drawing (not active or already finished).
  case stop
  /// Pause the display link immediately because the surface is occluded or backgrounded.
  case pause
}

/// Bounded display-link convergence state machine for iOS `libghostty` resizes.
///
/// During iOS keyboard show/hide animations, split-view drags, or orientation transitions,
/// `libghostty` can drop a rendered frame if the `IOSurface` pixel size differs from the
/// `CALayer` pixel size at present time. This tracker keeps requesting coalesced draws until
/// the observed layer pixel size matches the target continuously for `minSettleSeconds` (0.35s)
/// or until `maxDeadlineSeconds` (1.0s) has elapsed after the last size change. When occluded
/// or backgrounded, ticking pauses immediately so idle/background Metal work stays strictly 0.
struct TerminalResizeConvergenceTracker: Equatable {
  static let defaultMinSettleSeconds: TimeInterval = 0.35
  static let defaultMaxDeadlineSeconds: TimeInterval = 1.0
  /// Absolute upper bound even if layout churn repeats continuously.
  static let defaultHardCeilingMultiplier: TimeInterval = 2.5

  let minSettleSeconds: TimeInterval
  let maxDeadlineSeconds: TimeInterval

  private(set) var isActive = false
  private(set) var isPausedForOcclusion = false
  private(set) var targetPixelWidth = 0
  private(set) var targetPixelHeight = 0
  private var startedAt: TimeInterval = 0
  private var lastChangeAt: TimeInterval = 0
  private var matchedAt: TimeInterval?

  init(
    minSettleSeconds: TimeInterval = Self.defaultMinSettleSeconds,
    maxDeadlineSeconds: TimeInterval = Self.defaultMaxDeadlineSeconds
  ) {
    self.minSettleSeconds = max(0, minSettleSeconds)
    self.maxDeadlineSeconds = max(self.minSettleSeconds, maxDeadlineSeconds)
  }

  /// Arms or extends resize convergence for the given pixel target.
  /// Returns `true` when the display link should be running (caller still gates on visibility).
  @discardableResult
  mutating func beginResize(pixelWidth: Int, pixelHeight: Int, now: TimeInterval) -> Bool {
    guard pixelWidth > 0, pixelHeight > 0 else { return false }

    if isActive {
      let sizeChanged = targetPixelWidth != pixelWidth || targetPixelHeight != pixelHeight
      targetPixelWidth = pixelWidth
      targetPixelHeight = pixelHeight
      if sizeChanged {
        lastChangeAt = now
        matchedAt = nil
      }
      isPausedForOcclusion = false
      return true
    }

    isActive = true
    isPausedForOcclusion = false
    targetPixelWidth = pixelWidth
    targetPixelHeight = pixelHeight
    startedAt = now
    lastChangeAt = now
    matchedAt = nil
    return true
  }

  /// Evaluates one display-link tick at timestamp `now`.
  mutating func tick(
    now: TimeInterval,
    visible: Bool,
    layerPixelWidth: Int,
    layerPixelHeight: Int
  ) -> TerminalResizeConvergenceAction {
    guard isActive else { return .stop }

    if !visible {
      isPausedForOcclusion = true
      matchedAt = nil
      return .pause
    }

    isPausedForOcclusion = false

    let sizeMatches = layerPixelWidth == targetPixelWidth && layerPixelHeight == targetPixelHeight
    if sizeMatches {
      if matchedAt == nil {
        matchedAt = now
      }
      if let settledSince = matchedAt, (now - settledSince) >= minSettleSeconds {
        isActive = false
        matchedAt = nil
        return .redrawAndStop
      }
    } else {
      matchedAt = nil
    }

    let totalElapsed = now - startedAt
    if totalElapsed >= maxDeadlineSeconds {
      isActive = false
      matchedAt = nil
      return .redrawAndStop
    }

    return .redrawAndContinue
  }

  /// Pauses convergence when the view leaves the window, hides, or enters background.
  mutating func pauseForOcclusion() {
    guard isActive else { return }
    isPausedForOcclusion = true
    matchedAt = nil
  }

  /// Resumes a paused convergence window once the view becomes visible again.
  /// Returns `true` if the display link should be restarted.
  @discardableResult
  mutating func resumeAfterOcclusion(now: TimeInterval) -> Bool {
    guard isActive else { return false }
    isPausedForOcclusion = false
    startedAt = now
    lastChangeAt = now
    matchedAt = nil
    return true
  }

  /// Cancels any active convergence (e.g. on surface teardown or terminal switch).
  mutating func cancel() {
    isActive = false
    isPausedForOcclusion = false
    matchedAt = nil
    targetPixelWidth = 0
    targetPixelHeight = 0
  }
}
