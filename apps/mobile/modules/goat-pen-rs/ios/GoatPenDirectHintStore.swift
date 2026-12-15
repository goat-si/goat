import Foundation
#if canImport(GoatPenNative)
import GoatPenNative
#endif

/// Rust's `PenDirectHintStore` over the Go-owned direct-address cache (GoatPenNative's GoatPenDirectHints). The Rust
/// transport calls it only from its blocking worker threads, each call bounded on the Rust side; it holds no state.
final class GoatPenDirectHintStore: PenDirectHintStore {
  func dialToken(nodeId: String) throws -> String {
    GoatPenDirectHints.dialToken(nodeId: nodeId)
  }

  func hints(token: String, nodeId: String, noisePubB64: String) throws -> String {
    GoatPenDirectHints.hints(token: token, nodeId: nodeId, noisePub: noisePubB64)
  }

  func observe(token: String, nodeId: String, noisePubB64: String, phonePubB64: String, winner: String, raced: String, refused: Bool) throws -> String {
    GoatPenDirectHints.observe(
      token: token, nodeId: nodeId, noisePub: noisePubB64, phonePub: phonePubB64, winner: winner, raced: raced, refused: refused)
  }

  func complete(
    reservation: String, token: String, nodeId: String, noisePubB64: String, phonePubB64: String, answered: Bool, direct: String,
    relays: String
  ) throws {
    GoatPenDirectHints.complete(
      reservation: reservation, token: token, nodeId: nodeId, noisePub: noisePubB64, phonePub: phonePubB64, answered: answered,
      direct: direct, relays: relays)
  }
}
