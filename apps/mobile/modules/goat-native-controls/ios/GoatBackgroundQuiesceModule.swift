import ExpoModulesCore
import Foundation
import UIKit

/// Emits native background quiesce marks (10s peer release, 30s direct close) and observes iOS Low Power Mode.
/// Mirrors Android's BackgroundQuiesce policy so background socket and polling budgets stay aligned across OSes.
/// Also reports didEnterBackground (with the background task that covers the close) and willEnterForeground to
/// NativeSuspension (PRD Part 12 P12-15); with no participant registered that is a state update only.
public final class GoatBackgroundQuiesceModule: Module {
  public static let peerReleaseMs = 10_000
  public static let directCloseMs = 30_000

  private let quiesceQueue = DispatchQueue(label: "si.goat.background-quiesce", qos: .utility)
  private var observers: [NSObjectProtocol] = []
  private var scheduledItems: [DispatchWorkItem] = []
  private var generation: UInt64 = 0
  private var isBackgrounded = false

  public func definition() -> ModuleDefinition {
    Name("GoatBackgroundQuiesce")

    Events("onBackgroundQuiesce", "onLowPowerModeChanged")

    Function("isLowPowerModeEnabled") { () -> Bool in
      return ProcessInfo.processInfo.isLowPowerModeEnabled
    }

    Function("getQuiesceMarksMs") { () -> [Int] in
      return [Self.peerReleaseMs, Self.directCloseMs]
    }

    OnCreate {
      self.registerObservers()
    }

    OnDestroy {
      self.unregisterObservers()
      self.quiesceQueue.async { [weak self] in
        self?.cancelMarksLocked()
      }
    }
  }

  private func registerObservers() {
    let center = NotificationCenter.default
    let didEnterBg = center.addObserver(
      forName: UIApplication.didEnterBackgroundNotification,
      object: nil,
      queue: nil
    ) { [weak self] _ in
      NativeSuspension.shared.didEnterBackground(tasks: UIKitBackgroundTasks.shared)
      self?.quiesceQueue.async {
        self?.scheduleMarksLocked()
      }
    }
    let willEnterFg = center.addObserver(
      forName: UIApplication.willEnterForegroundNotification,
      object: nil,
      queue: nil
    ) { [weak self] _ in
      NativeSuspension.shared.willEnterForeground()
      self?.quiesceQueue.async {
        self?.cancelMarksLocked()
      }
    }
    let powerState = center.addObserver(
      forName: Notification.Name.NSProcessInfoPowerStateDidChange,
      object: nil,
      queue: nil
    ) { [weak self] _ in
      let lowPower = ProcessInfo.processInfo.isLowPowerModeEnabled
      self?.sendEvent("onLowPowerModeChanged", ["lowPowerMode": lowPower])
    }
    observers = [didEnterBg, willEnterFg, powerState]
  }

  private func unregisterObservers() {
    let center = NotificationCenter.default
    for observer in observers {
      center.removeObserver(observer)
    }
    observers.removeAll()
  }

  private func scheduleMarksLocked() {
    guard !isBackgrounded else { return }
    isBackgrounded = true
    generation &+= 1
    let currentGeneration = generation
    for markMs in [Self.peerReleaseMs, Self.directCloseMs] {
      let item = DispatchWorkItem { [weak self] in
        guard let self else { return }
        guard self.isBackgrounded && self.generation == currentGeneration else { return }
        self.sendEvent(
          "onBackgroundQuiesce",
          [
            "markMs": markMs,
            "lowPowerMode": ProcessInfo.processInfo.isLowPowerModeEnabled,
          ]
        )
      }
      scheduledItems.append(item)
      quiesceQueue.asyncAfter(deadline: .now() + .milliseconds(markMs), execute: item)
    }
  }

  private func cancelMarksLocked() {
    isBackgrounded = false
    generation &+= 1
    for item in scheduledItems {
      item.cancel()
    }
    scheduledItems.removeAll()
  }
}

/// UIApplication's background tasks for NativeSuspension. NativeSuspension begins a task from the didEnterBackground
/// observer and ends it on the main queue, so both calls run on main.
final class UIKitBackgroundTasks: BackgroundTaskRunner, @unchecked Sendable {
  static let shared = UIKitBackgroundTasks()

  func begin(name: String, expiration: @escaping @Sendable () -> Void) -> Int? {
    MainActor.assumeIsolated {
      let task = UIApplication.shared.beginBackgroundTask(withName: name, expirationHandler: expiration)
      return task == .invalid ? nil : task.rawValue
    }
  }

  func end(_ task: Int) {
    MainActor.assumeIsolated {
      UIApplication.shared.endBackgroundTask(UIBackgroundTaskIdentifier(rawValue: task))
    }
  }
}
