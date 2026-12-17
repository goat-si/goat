import ExpoModulesCore
import GoatPen
import GoatNativeControls
import UIKit
import os

private let relayLog = OSLog(subsystem: "si.goat.mobile.pen", category: "startup")
let penRelayStartup = PenRelayStartup {
  let id = OSSignpostID(log: relayLog)
  os_signpost(.begin, log: relayLog, name: "PenRelayLoad", signpostID: id)
  defer { os_signpost(.end, log: relayLog, name: "PenRelayLoad", signpostID: id) }
  PenGoUse.shared.note("relayList", transport: false)
  return MobileAllowedRelays()
}

func peekPenRelays() -> [String]? {
  let list = penRelayStartup.peek()
  if list == nil {
    os_signpost(.event, log: relayLog, name: "PenRelayMiss")
  } else {
    os_signpost(.event, log: relayLog, name: "PenRelayHit")
  }
  return list
}

/// Expo forwards willFinish before React starts. A silent launch waits for foreground. A build that links the Rust
/// library preloads nothing here: Rust answers the compiled list itself (static data), so a Rust launch makes no Go call
/// at startup (mobile Pen L1-E; PenRelayStartup.shouldPreloadGoRelays reads the prebuild's link decision).
public final class GoatPenStartupSubscriber: ExpoAppDelegateSubscriber {
  public func application(
    _ application: UIApplication,
    willFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]? = nil
  ) -> Bool {
    if application.applicationState != .background { schedule() }
    return true
  }

  public func applicationWillEnterForeground(_ application: UIApplication) {
    schedule()
  }

  public func applicationDidBecomeActive(_ application: UIApplication) {
    schedule()
  }

  private func schedule() {
    guard PenRelayStartup.shouldPreloadGoRelays(Bundle.main.infoDictionary) else { return }
    penRelayStartup.schedule { work in
      os_signpost(.event, log: relayLog, name: "PenRelaySchedule")
      DispatchQueue.global(qos: .utility).async(execute: work)
    }
  }
}
