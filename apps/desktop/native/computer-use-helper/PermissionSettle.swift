import Foundation

/// A helper started right after a person turns a grant on can still read it as off for a
/// moment. Before reporting a grant missing, the helper reads it again on a short,
/// bounded window. Only the first read may prompt; every later read is a silent preflight, so
/// a real denial still ends as missing, just up to one window later.
enum GrantSettle {
  /// Time between reads, in seconds.
  static let step = 0.1
  /// How long a "no" is read again before it counts, per grant, in seconds.
  static let accessibilityWindow = 1.5
  static let screenRecordingWindow = 2.0

  struct Observation: Equatable {
    let accessibility: Bool
    let screenRecording: Bool
    let accessibilityReads: Int
    let screenRecordingReads: Int
    let waitedMs: Int
    let settled: Bool
  }

  /// The MCP hello and picker have no permission to ask. Retry only the silent preflight.
  static func silentScreenRecording(
    preflight: () -> Bool, wait: (Double) -> Void
  ) -> Bool {
    for _ in 0..<Int((screenRecordingWindow / step).rounded()) {
      if preflight() { return true }
      wait(step)
    }
    return preflight()
  }

  /// Reads both grants and returns structured diagnostics so the host can distinguish a
  /// helper that answered with missing grants from a helper that failed to respond.
  static func readWithDiagnostics(
    prompt: Bool,
    accessibility: (Bool) -> Bool,
    screenRecording: (Bool) -> Bool,
    wait: (Double) -> Void
  ) -> Observation {
    var accGranted = accessibility(prompt)
    var scrGranted = screenRecording(prompt)
    var accReads = 1
    var scrReads = 1
    var waited = 0.0
    while true {
      let readAccessibility = !accGranted && waited < accessibilityWindow - 1e-9
      let readScreen = !scrGranted && waited < screenRecordingWindow - 1e-9
      guard readAccessibility || readScreen else {
        return Observation(
          accessibility: accGranted,
          screenRecording: scrGranted,
          accessibilityReads: accReads,
          screenRecordingReads: scrReads,
          waitedMs: Int((waited * 1000).rounded()),
          settled: accGranted && scrGranted)
      }
      wait(step)
      waited += step
      if readAccessibility {
        accReads += 1
        accGranted = accessibility(false)
      }
      if readScreen {
        scrReads += 1
        scrGranted = screenRecording(false)
      }
    }
  }

  /// Reads both grants. `read` answers one grant; its second argument is whether that read may
  /// prompt. `wait` sleeps for the given seconds between rounds.
  static func read(
    prompt: Bool,
    accessibility: (Bool) -> Bool,
    screenRecording: (Bool) -> Bool,
    wait: (Double) -> Void
  ) -> (accessibility: Bool, screenRecording: Bool) {
    let observation = readWithDiagnostics(
      prompt: prompt,
      accessibility: accessibility,
      screenRecording: screenRecording,
      wait: wait)
    return (accessibility: observation.accessibility, screenRecording: observation.screenRecording)
  }
}
