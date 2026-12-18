import Foundation
#if canImport(CGoatHighlights)
import CGoatHighlights
#endif
#if canImport(UIKit)
import UIKit
#endif

/// Thread-safe Swift wrapper over the C `goat_highlights_tokenize` engine (`CGoatHighlights`).
///
/// The underlying C lexer keeps a single static wasm2c instance whose output pointer remains valid
/// only until the next call, so every invocation is serialized under `lock`.
public final class GoatHighlightsTokenizer: @unchecked Sendable {
  public static let shared = GoatHighlightsTokenizer()

  /// Process-global lock matching the single static `w2c_highlights` C instance in `goat_highlights.c`.
  private static let lock = NSLock()

  private init() {
    #if canImport(UIKit)
    NotificationCenter.default.addObserver(
      forName: UIApplication.didReceiveMemoryWarningNotification,
      object: nil,
      queue: nil
    ) { _ in
      GoatHighlightsTokenizer.shared.trimMemory()
    }
    #endif
  }

  /// Releases the cached wasm2c lexer instance and its linear memory; the next
  /// tokenization call re-instantiates it lazily.
  public func trimMemory() {
    Self.lock.withLock {
      goat_highlights_trim_memory()
    }
  }

  /// Tokenizes `source` using @pierre/highlights `language` id into `(endUtf16, tokenId)` pairs.
  /// Returns `nil` when `language` is out of `UInt8` range or the C lexer rejects the input.
  public func tokenize(_ source: String, language: Int) -> [UInt32]? {
    var copy = source
    return copy.withUTF8 { utf8 in
      tokenize(utf8: utf8, language: language)
    }
  }

  /// Tokenizes a UTF-8 buffer into owned `[UInt32]` records.
  public func tokenize(utf8: UnsafeBufferPointer<UInt8>, language: Int) -> [UInt32]? {
    withTokenizedRecords(utf8: utf8, language: language) { records in
      Array(records)
    }
  }

  /// Serializes access to the C lexer and borrows the raw `(endUtf16, tokenId)` record buffer
  /// without an intermediate Swift array copy. The buffer is only valid during `body`.
  public func withTokenizedRecords<T>(
    utf8: UnsafeBufferPointer<UInt8>,
    language: Int,
    _ body: (UnsafeBufferPointer<UInt32>) throws -> T
  ) rethrows -> T? {
    guard let languageId = UInt8(exactly: language) else { return nil }
    return try Self.lock.withLock {
      var records: UnsafePointer<UInt32>?
      let count = goat_highlights_tokenize(utf8.baseAddress, utf8.count, languageId, &records)
      guard count >= 0 else { return nil }
      let buffer = UnsafeBufferPointer(start: records, count: Int(count))
      return try body(buffer)
    }
  }
}
