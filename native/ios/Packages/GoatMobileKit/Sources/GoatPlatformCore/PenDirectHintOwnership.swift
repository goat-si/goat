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

  /// The direct addresses and relays a node told this phone on earlier sessions under this noise key (identity-bound),
  /// both from one snapshot of the Rust provider, read without claiming anything (it waits at most 300 ms for the file
  /// load a claim started): a pairing dial adds them, as GoatPen's did (NodeFromSharedHints; mobile Pen L3-A). The store
  /// keeps only relays on this build's allowlist. Hints only, so no provider or an unreadable answer gives none.
  public func cachedHints(nodeId: String, noisePubB64: String) -> (direct: [String], relays: [String]) {
    guard let provider = rustProvider else { return ([], []) }
    let json = provider.sharedHints(token: provider.dialToken(nodeId: nodeId), nodeId: nodeId, noisePubB64: noisePubB64)
    guard let object = try? JSONSerialization.jsonObject(with: Data(json.utf8)) as? [String: Any] else { return ([], []) }
    let list = { (key: String) in ((object[key] as? [Any]) ?? []).compactMap { $0 as? String }.filter { !$0.isEmpty } }
    return (list("direct"), list("relays"))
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

  /// Only a file or directory confirmed missing counts as deleted; any other failure to list, check or remove throws,
  /// so a sign-out never reports a forget it could not verify.
  static func removeHintFiles(at file: URL) throws {
    let files = FileManager.default
    let directory = file.deletingLastPathComponent()
    var targets = [file]
    do {
      targets += try files.contentsOfDirectory(atPath: directory.path)
        .filter { $0.hasPrefix(".direct-addrs-") }
        .map { directory.appendingPathComponent($0) }
    } catch let error where isMissing(error) {
      // No directory: nothing was written there.
    }
    for target in targets {
      do {
        try files.removeItem(at: target)
      } catch let error where isMissing(error) {
        // Already gone.
      }
    }
  }

  /// Whether a file operation failed only because the item does not exist (ENOENT), never for any other reason.
  static func isMissing(_ error: Error) -> Bool {
    let ns = error as NSError
    if let underlying = ns.userInfo[NSUnderlyingErrorKey] as? NSError, underlying.domain == NSPOSIXErrorDomain {
      return underlying.code == Int(ENOENT)
    }
    if ns.domain == NSPOSIXErrorDomain { return ns.code == Int(ENOENT) }
    return ns.domain == NSCocoaErrorDomain && (ns.code == NSFileNoSuchFileError || ns.code == NSFileReadNoSuchFileError)
  }
}
