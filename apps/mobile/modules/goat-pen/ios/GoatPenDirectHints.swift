import Foundation
import GoatPen

/// The phone's direct-address cache (the candidates and relays paired nodes told this phone; pen/mobile
/// DirectAddrCache, owned by Go): the one place its file is named, used by GoatPen's OnCreate and by the Rust Pen
/// transport's hint store (goat-pen-rs GoatPenDirectHintStore). Every call may touch storage: never call it on the main
/// thread. The Rust transport calls it only from its blocking worker threads.
public enum GoatPenDirectHints {
  /// Caches is not backed up and may be purged by the system: the entries are only hints.
  public static func cacheFilePath() -> String? {
    FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask).first?
      .appendingPathComponent("goat-pen-direct-addrs.json").path
  }

  /// Points Go's cache at the file; Go reads it in the background and keeps the cache when the path is unchanged.
  public static func useCacheFile() {
    if let path = cacheFilePath() { PenbridgeSetDirectAddrCacheFile(path) }
  }

  /// The node's generation as a Rust dial starts (penbridge RustDirectDialToken).
  public static func dialToken(nodeId: String) -> String {
    useCacheFile()
    return PenbridgeRustDirectDialToken(nodeId)
  }

  /// The node's cached hints for a Rust dial, as JSON (penbridge RustDirectHints).
  public static func hints(token: String, nodeId: String, noisePub: String) -> String {
    PenbridgeRustDirectHints(token, nodeId, noisePub)
  }

  /// How a Rust dial with phone key phonePub ended; a refresh reservation or "" (penbridge RustObserveDirectDial).
  public static func observe(token: String, nodeId: String, noisePub: String, phonePub: String, winner: String, raced: String, refused: Bool) -> String {
    PenbridgeRustObserveDirectDial(token, nodeId, noisePub, phonePub, winner, raced, refused)
  }

  /// Ends a reservation with the node's answer (penbridge RustCompleteDirectAsk).
  public static func complete(reservation: String, token: String, nodeId: String, noisePub: String, phonePub: String, answered: Bool, direct: String, relays: String) {
    PenbridgeRustCompleteDirectAsk(reservation, token, nodeId, noisePub, phonePub, answered, direct, relays)
  }

  /// The sign-out forget (penbridge ForgetDirectAddrsStoredBefore): what the node told this phone up to atMs.
  public static func forgetStoredBefore(nodeId: String, atMs: Int64) {
    useCacheFile()
    PenbridgeForgetDirectAddrsStoredBefore(nodeId, atMs)
  }
}
