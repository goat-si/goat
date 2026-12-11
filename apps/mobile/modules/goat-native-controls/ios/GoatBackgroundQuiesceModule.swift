import ExpoModulesCore
import Foundation
import UIKit

/// Emits native background quiesce marks (10s peer release, 30s direct close) and observes iOS Low Power Mode.
/// Mirrors Android's BackgroundQuiesce policy so background socket and polling budgets stay aligned across OSes.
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
      self?.quiesceQueue.async {
        self?.scheduleMarksLocked()
      }
    }
    let willEnterFg = center.addObserver(
      forName: UIApplication.willEnterForegroundNotification,
      object: nil,
      queue: nil
    ) { [weak self] _ in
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
