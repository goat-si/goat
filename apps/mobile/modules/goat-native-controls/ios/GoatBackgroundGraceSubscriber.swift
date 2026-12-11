import ExpoModulesCore
import UIKit

public final class GoatBackgroundGraceSubscriber: ExpoAppDelegateSubscriber {
  private var task = UIBackgroundTaskIdentifier.invalid
  private var graceTimeout: DispatchWorkItem?

  public func applicationWillResignActive(_ application: UIApplication) {
    guard task == .invalid else { return }
    task = application.beginBackgroundTask(withName: "GOAT connection grace") { [weak self] in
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
