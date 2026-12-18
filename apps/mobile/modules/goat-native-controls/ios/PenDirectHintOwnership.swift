import Foundation

/// Shared by the two transports. The provider handles calls from arbitrary dial worker threads.
public protocol PenDirectHintProvider: AnyObject, Sendable {
  func dialToken(nodeId: String) -> String
  func sharedHints(token: String, nodeId: String, noisePubB64: String) -> String
  func observeShared(token: String, nodeId: String, noisePubB64: String, phonePubB64: String, winner: String, raced: String, refused: Bool) -> String
  func completeShared(reservation: String, token: String, nodeId: String, noisePubB64: String, phonePubB64: String, answered: Bool, direct: String, relays: String)
  func forget(nodeId: String) throws
  func forgetStoredBefore(nodeId: String, atMs: Int64) throws
  func clear() throws
  func noteNetworkChanged()
}

/// A process has exactly one writer, including across Expo module recreation.
public final class PenDirectHintOwnership: @unchecked Sendable {
  public static let shared = PenDirectHintOwnership()
  public enum Owner { case undecided, go, rust }

  private let lock = NSLock()
  private var state = Owner.undecided
  private var provider: PenDirectHintProvider?

  public var owner: Owner { lock.withLock { state } }
  public var rustProvider: PenDirectHintProvider? { lock.withLock { provider } }
  public var cacheFilePath: String? {
    FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask).first?
      .appendingPathComponent("goat-pen-direct-addrs.json").path
  }

  public func claimRust(make: () throws -> PenDirectHintProvider) -> PenDirectHintProvider? {
    lock.withLock {
      guard state == .undecided else { return provider }
      guard let created = try? make() else { return nil }
      provider = created
      state = .rust
      return created
    }
  }

  public func resolveForGo() -> PenDirectHintProvider? {
    lock.withLock {
      if state == .undecided { state = .go }
      return provider
    }
  }

  /// Deletes the hint file at `path` and its `.direct-addrs-*` temporary siblings without loading them, only while no
  /// transport owns the file (mobile Pen L3-A: a JS runtime that did not claim it forgets this way). Holding the lock
  /// keeps a claim from interleaving. False, with nothing deleted, once a provider (or Go) owns the file.
  public func discardUnclaimed(path: String) throws -> Bool {
    try lock.withLock {
      guard state == .undecided else { return false }
      try Self.removeHintFiles(at: URL(fileURLWithPath: path))
      return true
    }
  }

  static func removeHintFiles(at file: URL) throws {
    let files = FileManager.default
    let directory = file.deletingLastPathComponent()
    var targets = [file]
    if files.fileExists(atPath: directory.path) {
      targets += try files.contentsOfDirectory(atPath: directory.path)
        .filter { $0.hasPrefix(".direct-addrs-") }
        .map { directory.appendingPathComponent($0) }
    }
    for target in targets where files.fileExists(atPath: target.path) {
      try files.removeItem(at: target)
    }
  }
}
