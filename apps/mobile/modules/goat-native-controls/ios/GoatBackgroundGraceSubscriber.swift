import ExpoModulesCore
import UIKit

/// A short background task after willResignActive so connections close cleanly, and the app-delegate half of the
/// suspension lifecycle (NativeSuspension, PRD Part 12 P12-15): launch state, willResignActive, didBecomeActive and
/// this task's expiration. GoatBackgroundQuiesceModule reports didEnterBackground and willEnterForeground.
public final class GoatBackgroundGraceSubscriber: ExpoAppDelegateSubscriber {
  private var task = UIBackgroundTaskIdentifier.invalid
  private var graceTimeout: DispatchWorkItem?

  public func application(
    _ application: UIApplication,
    didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]? = nil
  ) -> Bool {
    // A background launch (silent push, background fetch): a participant that registers now stays closed.
    NativeSuspension.shared.launched(inBackground: application.applicationState == .background)
    return true
  }

  public func applicationWillResignActive(_ application: UIApplication) {
    NativeSuspension.shared.willResignActive()
    guard task == .invalid else { return }
    task = application.beginBackgroundTask(withName: "GOAT connection grace") { [weak self] in
      // Background time is up for every task: participants close now (on NativeSuspension's queue).
      NativeSuspension.shared.backgroundTimeExpiring()
      self?.endTask(application)
    }
    guard task != .invalid else { return }
    let timeout = DispatchWorkItem { [weak self] in
      self?.endTask(application)
    }
    graceTimeout = timeout
    DispatchQueue.main.asyncAfter(deadline: .now() + 5, execute: timeout)
  }

  public func applicationDidBecomeActive(_ application: UIApplication) {
    NativeSuspension.shared.didBecomeActive()
    endTask(application)
  }

  private func endTask(_ application: UIApplication) {
    graceTimeout?.cancel()
    graceTimeout = nil
    guard task != .invalid else { return }
    application.endBackgroundTask(task)
    task = .invalid
  }
}
