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

/// The phone's conversation cache (PRD Part 12 P12-15): the Rust ConversationCache (crates/goat2-client-ffi,
/// goat2-client-cache) in one SQLite file, driven by NativeSuspension so no connection or file lock survives into a
/// suspended app (0xdead10cc), and serving the JS thread persistence (src/connection/conversation-cache.ts).
///
/// Until JS requests thread persistence, no host or file exists and NativeSuspension has no participant.
/// No Expo import: the smoke test compiles it with the
/// generated bindings. Call the work methods on one serial queue (GoatConversationCacheModule's), never the main thread;
/// NativeSuspension calls the lifecycle methods on its own queue.
public final class GoatConversationCacheHost: SuspensionParticipant, @unchecked Sendable {
  public static let directoryName = "goat-conversation-cache"
  public static let fileName = "conversations.sqlite"
  /// Never .complete: SQLite maps -shm, and with .complete the mapping faults (SIGBUS) once the phone locks.
  public static let protection = FileProtectionType.completeUntilFirstUserAuthentication

  /// What a save did. Lifecycle refusals are deferred: the caller keeps the baseline and saves it again later.
  public enum SaveOutcome: Equatable, Sendable {
    case saved
    case deferred(reason: String)
  }

  public let directory: URL
  public let cache: ConversationCache

  /// Prepares the directory (protection class, backup exclusion) before any file exists in it; opens no file.
  public init(directory: URL, config: ConversationCacheConfig = defaultConversationCacheConfig()) throws {
    try Self.prepare(directory: directory)
    self.directory = directory
    cache = try ConversationCache(path: directory.appendingPathComponent(Self.fileName).path, config: config)
  }

  /// Application Support/goat-conversation-cache: the app's own container, never the App Group one.
  public static func defaultDirectory() throws -> URL {
    try FileManager.default
      .url(for: .applicationSupportDirectory, in: .userDomainMask, appropriateFor: nil, create: true)
      .appendingPathComponent(directoryName, isDirectory: true)
  }

  public static func databaseFiles(in directory: URL) -> [URL] {
    ["", "-wal", "-shm"].map { directory.appendingPathComponent(fileName + $0) }
  }

  /// The directory gets completeUntilFirstUserAuthentication (files SQLite creates in it inherit the class), and so does
  /// every database file already there; the directory is excluded from backups (it is a cache).
  public static func prepare(directory: URL) throws {
    let files = FileManager.default
    let attributes: [FileAttributeKey: Any] = [.protectionKey: protection]
    try files.createDirectory(at: directory, withIntermediateDirectories: true, attributes: attributes)
    try files.setAttributes(attributes, ofItemAtPath: directory.path)
    try protectDatabaseFiles(in: directory)
    var values = URLResourceValues()
    values.isExcludedFromBackup = true
    var excluded = directory
    try excluded.setResourceValues(values)
  }

  /// Sets the class on db, -wal and -shm where they exist (also after an earlier build or a restore left another), and
  /// excludes each from backups: the exclusion is a per-item flag, not inherited from the directory.
  public static func protectDatabaseFiles(in directory: URL) throws {
    for file in databaseFiles(in: directory) where FileManager.default.fileExists(atPath: file.path) {
      try FileManager.default.setAttributes([.protectionKey: protection], ofItemAtPath: file.path)
      var values = URLResourceValues()
      values.isExcludedFromBackup = true
      var excluded = file
      try excluded.setResourceValues(values)
    }
  }

  // MARK: SuspensionParticipant (NativeSuspension's lifecycle queue)

  public func willResignActive() { _ = cache.willResignActive() }
  public func didEnterBackground() {
    Self.check(cache.didEnterBackground())
    // The files SQLite created since the last return are closed now: mark them before the app can be suspended.
    try? Self.protectDatabaseFiles(in: directory)
  }
  public func backgroundTimeExpiring() { Self.check(cache.backgroundTimeExpiring()) }

  /// A close that failed leaves a handle and its locks for the life of the process: the one way this cache can still
  /// get a suspended app killed. It cannot be repaired here; it is logged so a crash report can be matched to it.
  static func check(_ report: CacheQuiesceReport) {
    guard report.outcome == .closeFailed || report.openConnectionsAfter > 0 else { return }
    NSLog("%@", "GOAT conversation cache: \(report.outcome) left \(report.openConnectionsAfter) connection(s) open")
  }

  public func willEnterForeground() {
    _ = cache.willEnterForeground()
    // The files exist by now; keep their class explicit, whatever created them.
    try? Self.protectDatabaseFiles(in: directory)
  }

  public func didBecomeActive() { _ = cache.didBecomeActive() }

  public var isQuiescent: Bool {
    cache.openConnectionCount() == 0 && cache.activeTransactionCount() == 0
  }

  // MARK: Work (the module's serial queue)

  /// Lifecycle refusals: the work is kept and submitted again under a later generation.
  public static func deferral(_ error: ConversationCacheError) -> String? {
    switch error {
    case .Paused: return "paused"
    case .Suspended: return "suspended"
    case .StaleGeneration: return "stale-generation"
    case .Interrupted: return "interrupted"
    case .Busy: return "busy"
    default: return nil
    }
  }

  /// The scope's baseline (seq and UTF-8 text), or nil when not stored. Throws a lifecycle refusal too: a load that
  /// cannot run now is a miss to the caller.
  public func loadBaseline(scope: String) throws -> (seq: UInt64, payload: String)? {
    guard let snap = try cache.loadScope(generation: cache.generation(), kind: .required, scope: scope) else {
      return nil
    }
    return (snap.cursorSeq, String(decoding: snap.baseline, as: UTF8.self))
  }

  /// Replaces the scope's baseline. Essential while the app is leaving the foreground (the background flush).
  public func saveBaseline(scope: String, seq: UInt64, payload: String, essential: Bool) throws -> SaveOutcome {
    do {
      _ = try cache.write(
        generation: cache.generation(),
        kind: essential ? .essential : .optional,
        op: .replaceBaseline(scope: scope, seq: seq, payload: Data(payload.utf8))
      )
      return .saved
    } catch let error as ConversationCacheError {
      guard let reason = Self.deferral(error) else { throw error }
      return .deferred(reason: reason)
    }
  }

  /// Removes scopes in transactions of at most 512.
  public func removeScopes(_ scopes: [String]) throws {
    var start = 0
    while start < scopes.count {
      let end = min(start + 512, scopes.count)
      let ops = scopes[start..<end].map { CacheWriteOp.removeScope(scope: $0) }
      _ = try cache.writeBatch(generation: cache.generation(), kind: .essential, ops: ops)
      start = end
    }
  }

  public func scopes() throws -> [String] {
    try cache.listScopes(generation: cache.generation(), kind: .required)
  }

  /// Removes every stored scope.
  public func clear() throws {
    try removeScopes(try scopes())
  }

  public func status() -> [String: Any] {
    let stats = cache.stats()
    return [
      "phase": String(describing: stats.phase),
      "generation": Double(stats.generation),
      "opened": stats.opened,
      "openConnections": Double(stats.openConnections),
      "activeTransactions": Double(stats.activeTransactions),
      "committedWrites": Double(stats.committedWrites),
      "txP99Micros": Double(stats.txP99Micros),
      "closeFailures": Double(stats.closeFailures),
      "walBytes": Double(stats.walBytes),
      "incompleteCheckpoints": Double(stats.incompleteCheckpoints),
      "walTruncations": Double(stats.walTruncations),
    ]
  }

  /// Memory pressure: closes idle readers, empties the `-wal` and releases SQLite's spare heap. Never opens the file
  /// (a cache not open, or in the background, is left alone). Call it on the module's work queue.
  @discardableResult
  public func trimMemory() -> CacheTrimReport {
    cache.trimMemory()
  }
}
#endif
