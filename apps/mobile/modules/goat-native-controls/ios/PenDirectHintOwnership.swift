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
}
