import Foundation

struct SettleRequest {
  let pid: Int32
  let windowID: UInt32
  let quietMs: Int64
  let timeoutMs: Int64
  /// How long a window that keeps changing is waited for, from its first change.
  let noisyCeilingMs: Int64
  /// How long a loading browser tab holds back the final read, from the start of the wait.
  let pageLoadTimeoutMs: Int64
  let session: String?

  static let defaultNoisyCeilingMs: Int64 = 600
  static let defaultPageLoadTimeoutMs: Int64 = 3000
  /// Time the default page-load bound leaves for the final read once the quiet period has passed.
  private static let finalReadReserveMs: Int64 = 300

  init(pid: Int32, windowID: UInt32, quietMs: Int64, timeoutMs: Int64,
    noisyCeilingMs: Int64? = nil, pageLoadTimeoutMs: Int64? = nil, session: String?)
  {
    self.pid = pid
    self.windowID = windowID
    self.quietMs = quietMs
    self.timeoutMs = timeoutMs
    self.session = session
    // A caller that asks for a longer quiet period than the default ceiling gets all of it.
    let ceiling = noisyCeilingMs ?? max(Self.defaultNoisyCeilingMs, quietMs)
    self.noisyCeilingMs = min(max(ceiling, 100), timeoutMs)
    let pageLoad = pageLoadTimeoutMs
      ?? min(Self.defaultPageLoadTimeoutMs, timeoutMs - quietMs - Self.finalReadReserveMs)
    self.pageLoadTimeoutMs = min(max(pageLoad, 0), timeoutMs)
  }
}

struct SettleSnapshot {
  let result: Data
  let invalidated: [String]
  let degraded: Bool
}

enum SettleSampleResult {
  case success(SettleSnapshot)
  case missing
  case failure(code: String?, message: String)
}

enum SettleEvent {
  case ready(coverage: [String])
  case received
  case changed
  /// The window itself changed size: its content lays out again after the notification.
  case resized
  case ignored
  case destroyed
  case unsupported(String)
  case quiet(Int)
  case pageLoad(loading: Bool)
  case deadline
  case sampled(SettleSampleResult)
  case sampleStarted
  case cancel
}

enum SettleEffect {
  case observe
  case detach
  case scheduleQuiet(epoch: Int, at: Int64)
  case scheduleDeadline(at: Int64)
  case cancelQuiet
  case cancelDeadline
  /// Ask whether a browser tab in the window is loading; answered with .pageLoad.
  case probePageLoad
  case sample(final: Bool, timeoutMs: Int)
  case cancelSample
  case finish(SettleCompletion)
}

struct SettleCompletion {
  let outcome: String
  let reason: String
  let sample: SettleSnapshot?
  let sampleStartedAt: Int64?
  let sampleCompletedAt: Int64?
  let invalidated: [String]
  let coverage: [String]
  let observedQuietMs: Int64
  /// The tab was still loading when it was last asked, and the page-load bound let the read through.
  let pageLoading: Bool
  let driverCode: String?
  let message: String?
}

struct WindowSettleState {
  private struct PendingSample {
    let final: Bool
    var startedAt: Int64
    let epoch: Int
  }

  private struct CompletedSample {
    let snapshot: SettleSnapshot
    let startedAt: Int64
    let completedAt: Int64
  }

  /// Quiet needed after a window resize, whatever quiet period or ceiling the caller asked for.
  static let resizeQuietMs: Int64 = 120
  static let pageLoadPollMs: Int64 = 80

  private let request: SettleRequest
  private let startedAt: Int64
  private let deadlineAt: Int64
  private var begun = false
  private var subscribed = false
  private var coverage: [String] = []
  private var quietEpoch = 0
  private var lastChangeAt: Int64?
  private var firstChangeAt: Int64?
  private var resizedAt: Int64?
  private var probingPageLoad = false
  private var pageLoading = false
  private var pageLoadRecheckAt: Int64?
  private var pendingSample: PendingSample?
  private var latestSample: CompletedSample?
  // AX callbacks are serial, so at most one received notification awaits attribution. While it
  // does, quiet cannot start the final read and a final sample waits for the verdict.
  private var attributing = false
  private var heldFinal: (sample: CompletedSample, epoch: Int)?
  private var invalidated: [String] = []
  private var invalidatedSet: Set<String> = []
  private(set) var isFinished = false

  var inFlight: Bool { pendingSample != nil }

  init(request: SettleRequest, now: Int64) {
    self.request = request
    startedAt = now
    deadlineAt = now + request.timeoutMs
  }

  mutating func begin() -> [SettleEffect] {
    guard !begun && !isFinished else { return [] }
    begun = true
    return [.scheduleDeadline(at: deadlineAt), .observe]
  }

  mutating func receive(_ event: SettleEvent, now: Int64) -> [SettleEffect] {
    guard !isFinished else { return [] }
    if case .cancel = event {
      return finish("cancelled", reason: "cancelled", now: now)
    }
    guard begun else { return [] }

    // A reply delivered at the deadline still invalidates tokens even though it cannot
    // establish freshness. Replies after terminal belong to the bridge's drain fence.
    if case .sampled(.success(let snapshot)) = event, inFlight {
      mergeInvalidations(snapshot.invalidated)
    }
    if now >= deadlineAt {
      return finish("pending", reason: "deadline", now: now,
        sample: inFlight ? nil : latestSample)
    }

    switch event {
    case .sampleStarted:
      guard pendingSample != nil else { return [] }
      pendingSample?.startedAt = now
      return []
    case .ready(let readyCoverage):
      guard !subscribed else { return [] }
      subscribed = true
      coverage = readyCoverage
      let effects = resetQuiet(now: now)
      return effects + dispatchSample(final: false, now: now)
    case .received:
      guard subscribed else { return [] }
      attributing = true
      return []
    case .ignored:
      guard attributing else { return [] }
      attributing = false
      if let held = heldFinal {
        heldFinal = nil
        if let reason = settledReason(held.sample, epoch: held.epoch, now: now) {
          return finish("settled", reason: reason, now: now, sample: held.sample)
        }
      }
      return sampleWhenDue(now: now)
    case .changed, .resized:
      attributing = false
      let held = heldFinal
      heldFinal = nil
      guard subscribed else { return [] }
      if firstChangeAt == nil { firstChangeAt = now }
      if case .resized = event { resizedAt = now }
      let schedule = resetQuiet(now: now)
      // This change is attributed, so nothing unresolved is left to outrank the ceiling.
      if let held, let reason = settledReason(held.sample, epoch: held.epoch, now: now) {
        return finish("settled", reason: reason, now: now, sample: held.sample)
      }
      let final = sampleWhenDue(now: now)
      return final.isEmpty ? [.cancelQuiet] + schedule : final
    case .destroyed:
      return finish("destroyed", reason: "window_destroyed", now: now)
    case .unsupported(let reason):
      return finish("unsupported", reason: reason, now: now)
    case .quiet(let epoch):
      guard subscribed && epoch == quietEpoch else { return [] }
      return sampleWhenDue(now: now)
    case .pageLoad(let loading):
      guard probingPageLoad else { return [] }
      probingPageLoad = false
      pageLoading = loading
      if loading {
        pageLoadRecheckAt = now + Self.pageLoadPollMs
        return [.cancelQuiet] + resetQuiet(now: now)
      }
      guard isFinalDue(now: now) else { return [] }
      return finalSample(now: now)
    case .sampled(let result):
      guard let pending = pendingSample else { return [] }
      pendingSample = nil
      switch result {
      case .missing:
        return finish("destroyed", reason: "window_id_not_found", now: now)
      case .failure(let code, let message):
        if pending.final {
          return finish("sample_failed", reason: "final_sample_failed", now: now,
            driverCode: code, message: message)
        }
      case .success(let snapshot):
        let completed = CompletedSample(snapshot: snapshot,
          startedAt: pending.startedAt, completedAt: now)
        latestSample = completed
        if pending.final {
          if snapshot.degraded {
            return finish("unsupported", reason: "degraded_final_sample", now: now)
          }
          if let reason = settledReason(completed, epoch: pending.epoch, now: now) {
            if attributing {
              heldFinal = (completed, pending.epoch)
              return []
            }
            return finish("settled", reason: reason, now: now, sample: completed)
          }
        }
      }
      return sampleWhenDue(now: now)
    case .deadline, .cancel:
      return []
    }
  }

  /// Restarts the quiet period. The one timer fires when the final read is next due; when it is
  /// due already, whatever still holds it back (a read, a probe, a receipt) starts it on its end.
  private mutating func resetQuiet(now: Int64) -> [SettleEffect] {
    quietEpoch += 1
    lastChangeAt = now
    guard let due = finalDueAt, due > now else { return [] }
    return [.scheduleQuiet(epoch: quietEpoch, at: due)]
  }

  private var resizeQuietAt: Int64 { resizedAt.map { $0 + Self.resizeQuietMs } ?? Int64.min }
  private var quietAt: Int64? { lastChangeAt.map { max($0 + request.quietMs, resizeQuietAt) } }
  private var ceilingAt: Int64? {
    firstChangeAt.map { max($0 + request.noisyCeilingMs, resizeQuietAt) }
  }
  private var finalDueAt: Int64? {
    guard let quietAt else { return nil }
    return max(min(quietAt, ceilingAt ?? Int64.max), pageLoadRecheckAt ?? Int64.min)
  }

  /// Why a final read settles the wait now, or nil when it does not. Below the ceiling nothing may
  /// have changed since the read began. No read that began while a resize was settling counts.
  private func settledReason(_ sample: CompletedSample, epoch: Int, now: Int64) -> String? {
    guard sample.startedAt >= resizeQuietAt else { return nil }
    if epoch == quietEpoch, let quietAt, now >= quietAt { return "quiet_window" }
    if let ceilingAt, now >= ceilingAt { return "noisy_ceiling" }
    return nil
  }

  private func observedQuiet(now: Int64) -> Int64 {
    guard let changedAt = lastChangeAt else { return 0 }
    return max(0, now - changedAt)
  }

  private func isFinalDue(now: Int64) -> Bool {
    guard subscribed, !attributing, !probingPageLoad, !inFlight, let due = finalDueAt else { return false }
    return now >= due && deadlineAt - now >= 100
  }

  private mutating func sampleWhenDue(now: Int64) -> [SettleEffect] {
    guard isFinalDue(now: now) else { return [] }
    guard now < startedAt + request.pageLoadTimeoutMs else { return finalSample(now: now) }
    probingPageLoad = true
    return [.cancelQuiet, .probePageLoad]
  }

  private mutating func finalSample(now: Int64) -> [SettleEffect] {
    [.cancelQuiet] + dispatchSample(final: true, now: now)
  }

  private mutating func dispatchSample(final: Bool, now: Int64) -> [SettleEffect] {
    let remaining = deadlineAt - now
    guard !inFlight && remaining >= 100 else { return [] }
    pendingSample = PendingSample(final: final, startedAt: now, epoch: quietEpoch)
    return [.sample(final: final, timeoutMs: Int(remaining))]
  }

  private mutating func mergeInvalidations(_ tokens: [String]) {
    for token in tokens where invalidatedSet.insert(token).inserted {
      invalidated.append(token)
    }
  }

  private mutating func finish(
    _ outcome: String, reason: String, now: Int64, sample: CompletedSample? = nil,
    driverCode: String? = nil, message: String? = nil
  ) -> [SettleEffect] {
    let cancelSample = inFlight
    isFinished = true
    pendingSample = nil
    let completion = SettleCompletion(
      outcome: outcome, reason: reason, sample: sample?.snapshot,
      sampleStartedAt: sample?.startedAt, sampleCompletedAt: sample?.completedAt,
      invalidated: invalidated, coverage: coverage, observedQuietMs: observedQuiet(now: now),
      pageLoading: pageLoading, driverCode: driverCode, message: message)
    var effects: [SettleEffect] = [.cancelQuiet, .cancelDeadline, .detach]
    if cancelSample { effects.append(.cancelSample) }
    effects.append(.finish(completion))
    return effects
  }
}
