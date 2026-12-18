import ExpoModulesCore
import UIKit

/// GoatPenShell: the Go-free network signals the machine socket path uses (mobile Pen L1-E), from PenShell. Its event
/// names are its own: iOS delivers sendEvent to every module that declares a name, and GoatPen keeps declaring the
/// legacy onNetworkPathChanged / onLanCandidateResolved for older JS. Calls that can wait run on this module's queue,
/// never on Expo's shared AsyncFunction queue (native-queue.test.ts).
public final class GoatPenShellModule: Module {
  private let queue = DispatchQueue(label: "si.goat.pen.shell", qos: .utility)
  private let lock = NSLock()
  private var pathToken: Int?
  private var lanToken: Int?
  // A shell event already handed to this module's listener (PenShellListeners copies the listeners before it calls
  // them) may arrive after OnDestroy removed it: a destroyed module emits nothing.
  private var destroyed = false

  private func emit(_ name: String, _ payload: [String: Any]) {
    if lock.withLock({ destroyed }) { return }
    sendEvent(name, payload)
  }

  public func definition() -> ModuleDefinition {
    Name("GoatPenShell")
    Events("onPenShellNetworkPath", "onPenShellLanCandidate")

    OnCreate {
      let shell = PenShell.shared
      shell.start(
        background: UIApplication.didEnterBackgroundNotification,
        foreground: UIApplication.willEnterForegroundNotification
      )
      let path = shell.pathEvents.add { [weak self] event in
        self?.emit("onPenShellNetworkPath", ["summary": event.summary, "satisfied": event.satisfied])
      }
      let lan = shell.lanEvents.add { [weak self] nodeId in
        self?.emit("onPenShellLanCandidate", ["nodeId": nodeId])
      }
      self.lock.withLock {
        self.pathToken = path
        self.lanToken = lan
      }
    }

    OnDestroy {
      let (path, lan) = self.lock.withLock { () -> (Int?, Int?) in
        defer { self.pathToken = nil; self.lanToken = nil; self.destroyed = true }
        return (self.pathToken, self.lanToken)
      }
      if let path { PenShell.shared.pathEvents.remove(path) }
      if let lan { PenShell.shared.lanEvents.remove(lan) }
    }

    Function("lanCandidates") { (nodeId: String) -> String in
      PenShell.shared.lanCandidates(for: nodeId)
    }
    AsyncFunction("lanDiscoveryStatus") { (nodeId: String) -> [String: Any] in
      PenShell.shared.lanStatus(for: nodeId)
    }.runOnQueue(queue)
    AsyncFunction("networkPathSummary") { () -> String? in
      PenShell.shared.pathSummary()
    }.runOnQueue(queue)
    AsyncFunction("localTailnet") { () -> Bool in
      PenShell.shared.localTailnet()
    }.runOnQueue(queue)
    Function("goTransportUsed") { () -> Bool in
      PenGoUse.shared.transportUsed
    }
    Function("goNativeEntries") { () -> [String] in
      PenGoUse.shared.entries
    }
    // A pairing dial's identity-bound direct addresses and relays from the Rust store (mobile Pen L3-A); read only.
    AsyncFunction("cachedNodeHints") { (nodeId: String, noisePub: String) -> [String: [String]] in
      let hints = PenDirectHintOwnership.shared.cachedHints(nodeId: nodeId, noisePubB64: noisePub)
      return ["direct": hints.direct, "relays": hints.relays]
    }.runOnQueue(queue)
  }
}
