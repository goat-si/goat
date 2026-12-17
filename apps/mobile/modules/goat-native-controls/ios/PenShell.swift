import Foundation

public struct PenShellPath: Sendable, Equatable {
  public let summary: String
  public let satisfied: Bool
}

/// The phone's network signals for Pen direct paths, once per process and without Go (mobile Pen L1-E): LAN discovery
/// (PenLANDiscovery), the network path (PenNetworkPath), whether an interface holds a Tailscale address (PenTailnet) and
/// the record of Go use (PenGoUse). GoatPenShellModule exposes them to JS; GoatPen (the Go-linked module) reads the same
/// discovery for its own dials and forwards the events under its legacy names, so there is one browser and one path
/// monitor per process. Module teardown removes that module's listeners and never stops these.
public final class PenShell: @unchecked Sendable {
  public static let shared = PenShell()

  public let pathEvents = PenShellListeners<PenShellPath>()
  public let lanEvents = PenShellListeners<String>()
  public let goUse = PenGoUse.shared

  private let lan = PenLANDiscovery()
  private let path = PenNetworkPath()
  private let lock = NSLock()
  private var started = false
  private var observers: [NSObjectProtocol] = []

  /// Starts LAN discovery (when an earlier launch browsed) and the path monitor, the first time any module asks.
  /// mDNS browsing keeps the Wi-Fi radio busy with multicast: never in the background; a return to the foreground opens
  /// a bounded window again (PenLANDiscovery.browseWindow).
  public func start(background: Notification.Name, foreground: Notification.Name) {
    let first = lock.withLock { () -> Bool in
      if started { return false }
      started = true
      return true
    }
    guard first else { return }
    lan.onCandidate = { [weak self] nodeId in self?.lanEvents.emit(nodeId) }
    lan.startIfUsedBefore()
    // Part 8 TS-4: VPN and Tailscale changes for the direct-versus-relay re-race (JS debounces and bounds it). LAN
    // discovery drops the old network's addresses and browses the new one.
    path.start { [weak self] summary, satisfied in
      self?.lan.networkChanged(summary: summary)
      self?.pathEvents.emit(PenShellPath(summary: summary, satisfied: satisfied))
    }
    let center = NotificationCenter.default
    let added = [
      center.addObserver(forName: background, object: nil, queue: nil) { [weak self] _ in self?.lan.pause() },
      center.addObserver(forName: foreground, object: nil, queue: nil) { [weak self] _ in self?.lan.startIfUsedBefore() },
    ]
    lock.withLock { observers = added }
  }

  /// LAN discovery's live candidates for a node, newline separated; the first call starts discovery.
  public func lanCandidates(for nodeId: String) -> String {
    lan.start()
    return lan.candidates(for: nodeId)
  }

  /// What LAN discovery knows of one node (Local Network permission, browse, resolution) for the Direct connection view.
  public func lanStatus(for nodeId: String) -> [String: Any] {
    lan.status(for: nodeId)
  }

  /// The latest path summary, or nil before the first path.
  public func pathSummary() -> String? {
    path.current()
  }

  public func localTailnet() -> Bool {
    PenTailnet.localTailnet()
  }
}
