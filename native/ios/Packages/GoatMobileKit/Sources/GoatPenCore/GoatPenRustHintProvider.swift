#if !SWIFT_PACKAGE || canImport(GoatClientCore)
#if canImport(GoatClientCore)
import GoatClientCore
#endif
import Foundation
#if canImport(GoatNativeControls)
import GoatNativeControls
#elseif canImport(GoatPlatformCore)
import GoatPlatformCore
#endif

/// The cache and its serial maintenance queue survive module recreation. Dials call the cache directly.
final class GoatPenRustHintProvider: PenDirectHintProvider, @unchecked Sendable {
  static let queue = DispatchQueue(label: "si.goat.pen.direct-hints", qos: .utility)
  let cache: PenDirectHintCache

  init(channel: PenChannel) throws {
    guard let path = PenDirectHintOwnership.shared.cacheFilePath else { throw CocoaError(.fileNoSuchFile) }
    cache = try penDirectHintCacheOpen(path: path, channel: channel)
  }

  static func claimed() throws -> GoatPenRustHintProvider {
    guard let provider = PenDirectHintOwnership.shared.rustProvider as? GoatPenRustHintProvider else {
      throw NSError(domain: "GoatPenRs", code: 3, userInfo: [NSLocalizedDescriptionKey: "direct hint cache unclaimed"])
    }
    return provider
  }

  func dialToken(nodeId: String) -> String { cache.dialToken(nodeId: nodeId) }
  func sharedHints(token: String, nodeId: String, noisePubB64: String) -> String {
    cache.sharedHints(token: token, nodeId: nodeId, noisePubB64: noisePubB64)
  }
  func observeShared(token: String, nodeId: String, noisePubB64: String, phonePubB64: String, winner: String, raced: String, refused: Bool) -> String {
    cache.observeShared(token: token, nodeId: nodeId, noisePubB64: noisePubB64, phonePubB64: phonePubB64,
      winner: winner, raced: raced, refused: refused)
  }
  func completeShared(reservation: String, token: String, nodeId: String, noisePubB64: String, phonePubB64: String, answered: Bool, direct: String, relays: String) {
    cache.completeShared(reservation: reservation, token: token, nodeId: nodeId, noisePubB64: noisePubB64,
      phonePubB64: phonePubB64, answered: answered, direct: direct, relays: relays)
  }
  func forget(nodeId: String) throws { try cache.forget(nodeId: nodeId) }
  func forgetStoredBefore(nodeId: String, atMs: Int64) throws { try cache.forgetStoredBefore(nodeId: nodeId, atMs: atMs) }
  func clear() throws { try cache.clear() }
  func noteNetworkChanged() { cache.noteNetworkChanged() }
}
#endif
