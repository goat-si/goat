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
  public static let shellStoreFileName = "shell-store.sqlite"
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
    [fileName, shellStoreFileName].flatMap { base in
      ["", "-wal", "-shm"].map { directory.appendingPathComponent(base + $0) }
    }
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

  /// Removes every stored scope, KV entry, and shell card.
  public func clear() throws {
    try removeScopes(try scopes())
    _ = try cache.clearAllKv(generation: cache.generation(), kind: .essential)
    _ = try cache.clearAllShellCards(generation: cache.generation(), kind: .essential)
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

  // MARK: Unified Shell Store (kv_entries + indexed shell_cards + O(machines) shell_summary)

  public func getKv(key: String, nowMs: Int64?) throws -> [String: Any]? {
    guard let entry = try cache.getKv(generation: cache.generation(), kind: .required, key: key, nowMs: nowMs) else {
      return nil
    }
    return Self.encodeKv(entry)
  }

  public func getKvBatch(keys: [String], nowMs: Int64?) throws -> [[String: Any]] {
    let entries = try cache.getKvBatch(generation: cache.generation(), kind: .required, keys: keys, nowMs: nowMs)
    return entries.map(Self.encodeKv)
  }

  public func listKvPrefix(prefix: String, afterKey: String?, nowMs: Int64?, limit: UInt32) throws -> [[String: Any]] {
    let entries = try cache.listKvPrefix(
      generation: cache.generation(),
      kind: .required,
      prefix: prefix,
      afterKey: afterKey,
      nowMs: nowMs,
      limit: limit
    )
    return entries.map(Self.encodeKv)
  }

  public func clearKvPrefix(prefix: String, essential: Bool) throws -> SaveOutcome {
    do {
      _ = try cache.clearKvPrefix(
        generation: cache.generation(), kind: essential ? .essential : .optional, prefix: prefix
      )
      return .saved
    } catch let error as ConversationCacheError {
      guard let reason = Self.deferral(error) else { throw error }
      return .deferred(reason: reason)
    }
  }

  public func clearAllKv(essential: Bool) throws -> SaveOutcome {
    do {
      _ = try cache.clearAllKv(generation: cache.generation(), kind: essential ? .essential : .optional)
      return .saved
    } catch let error as ConversationCacheError {
      guard let reason = Self.deferral(error) else { throw error }
      return .deferred(reason: reason)
    }
  }

  public func putKv(
    key: String, value: String, version: UInt64, updatedAtMs: Int64, expiresAtMs: Int64?, essential: Bool
  ) throws -> SaveOutcome {
    let entry = FfiCacheKvEntry(
      key: key,
      value: Data(value.utf8),
      version: version,
      updatedAtMs: updatedAtMs,
      expiresAtMs: expiresAtMs
    )
    do {
      _ = try cache.putKv(generation: cache.generation(), kind: essential ? .essential : .optional, entry: entry)
      return .saved
    } catch let error as ConversationCacheError {
      guard let reason = Self.deferral(error) else { throw error }
      return .deferred(reason: reason)
    }
  }

  public func deleteKv(key: String, essential: Bool) throws -> SaveOutcome {
    do {
      _ = try cache.deleteKv(generation: cache.generation(), kind: essential ? .essential : .optional, key: key)
      return .saved
    } catch let error as ConversationCacheError {
      guard let reason = Self.deferral(error) else { throw error }
      return .deferred(reason: reason)
    }
  }

  public func pruneExpiredKv(nowMs: Int64, essential: Bool) throws -> SaveOutcome {
    do {
      _ = try cache.pruneExpiredKv(generation: cache.generation(), kind: essential ? .essential : .optional, nowMs: nowMs)
      return .saved
    } catch let error as ConversationCacheError {
      guard let reason = Self.deferral(error) else { throw error }
      return .deferred(reason: reason)
    }
  }

  public func upsertShellCards(_ cards: [FfiShellCardRecord], essential: Bool) throws -> SaveOutcome {
    do {
      var start = 0
      while start < cards.count {
        let end = min(start + 512, cards.count)
        _ = try cache.upsertShellCards(
          generation: cache.generation(),
          kind: essential ? .essential : .optional,
          cards: Array(cards[start..<end])
        )
        start = end
      }
      return .saved
    } catch let error as ConversationCacheError {
      guard let reason = Self.deferral(error) else { throw error }
      return .deferred(reason: reason)
    }
  }

  public func deleteShellCards(_ keys: [FfiCacheShellCardKey], essential: Bool) throws -> SaveOutcome {
    do {
      var start = 0
      while start < keys.count {
        let end = min(start + 512, keys.count)
        _ = try cache.deleteShellCards(
          generation: cache.generation(),
          kind: essential ? .essential : .optional,
          keys: Array(keys[start..<end])
        )
        start = end
      }
      return .saved
    } catch let error as ConversationCacheError {
      guard let reason = Self.deferral(error) else { throw error }
      return .deferred(reason: reason)
    }
  }

  public func syncShellDelta(
    upserts: [FfiShellCardRecord],
    deletes: [FfiCacheShellCardKey],
    kvPuts: [FfiCacheKvEntry],
    kvDeletes: [String],
    essential: Bool
  ) throws -> SaveOutcome {
    do {
      _ = try cache.syncShellDelta(
        generation: cache.generation(),
        kind: essential ? .essential : .optional,
        upserts: upserts,
        deletes: deletes,
        kvPuts: kvPuts,
        kvDeletes: kvDeletes
      )
      return .saved
    } catch let error as ConversationCacheError {
      guard let reason = Self.deferral(error) else { throw error }
      return .deferred(reason: reason)
    }
  }

  public func clearShellMachine(machineId: String, essential: Bool) throws -> SaveOutcome {
    do {
      _ = try cache.clearShellMachine(
        generation: cache.generation(), kind: essential ? .essential : .optional, machineId: machineId
      )
      return .saved
    } catch let error as ConversationCacheError {
      guard let reason = Self.deferral(error) else { throw error }
      return .deferred(reason: reason)
    }
  }

  public func clearAllShellCards(essential: Bool) throws -> SaveOutcome {
    do {
      _ = try cache.clearAllShellCards(generation: cache.generation(), kind: essential ? .essential : .optional)
      return .saved
    } catch let error as ConversationCacheError {
      guard let reason = Self.deferral(error) else { throw error }
      return .deferred(reason: reason)
    }
  }

  public func queryShellCards(
    filter: FfiCardQueryFilter, cursor: FfiCardQueryCursor?, limit: UInt32
  ) throws -> [String: Any] {
    let page = try cache.queryCards(
      generation: cache.generation(), kind: .required, filter: filter, cursor: cursor, limit: limit
    )
    var out: [String: Any] = [
      "cards": page.cards.map(Self.encodeCard),
      "hasMore": page.hasMore,
    ]
    if let next = page.nextCursor {
      var cursorDict: [String: Any] = [
        "updatedAtMs": Double(next.updatedAtMs),
        "threadId": next.threadId,
        "machineId": next.machineId,
      ]
      if let sortRank = next.sortRank {
        cursorDict["sortRank"] = Double(sortRank)
      }
      out["nextCursor"] = cursorDict
    }
    return out
  }

  public func getShellCards(_ keys: [FfiCacheShellCardKey]) throws -> [[String: Any]] {
    if keys.isEmpty { return [] }
    var seen = Set<FfiCacheShellCardKey>()
    seen.reserveCapacity(keys.count)
    var unique: [FfiCacheShellCardKey] = []
    unique.reserveCapacity(keys.count)
    for key in keys {
      if seen.insert(key).inserted {
        unique.append(key)
      }
    }
    var out: [[String: Any]] = []
    out.reserveCapacity(unique.count)
    var start = 0
    while start < unique.count {
      let end = min(start + 512, unique.count)
      let chunk = try cache.getShellCards(
        generation: cache.generation(),
        kind: .required,
        keys: Array(unique[start..<end])
      )
      out.append(contentsOf: chunk.map(Self.encodeCard))
      start = end
    }
    return out
  }

  public func shellSummary() throws -> [String: Any] {
    let summary = try cache.shellSummary(generation: cache.generation(), kind: .required)
    return [
      "totalCards": Double(summary.totalCards),
      "archivedCards": Double(summary.archivedCards),
      "totalRunning": Double(summary.totalRunning),
      "totalNeedsYou": Double(summary.totalNeedsYou),
      "totalRoots": Double(summary.totalRoots),
      "machines": summary.machines.map { m in
        [
          "machineId": m.machineId,
          "totalCards": Double(m.totalCards),
          "archivedCards": Double(m.archivedCards),
          "runningCards": Double(m.runningCards),
          "needsYouCards": Double(m.needsYouCards),
          "rootCards": Double(m.rootCards),
          "latestUpdatedAtMs": Double(m.latestUpdatedAtMs),
        ] as [String: Any]
      },
      "launchers": summary.launchers.map { l in
        [
          "launcherKey": l.launcherKey,
          "totalCards": Double(l.totalCards),
          "runningCards": Double(l.runningCards),
          "needsYouCards": Double(l.needsYouCards),
          "unreadCards": Double(l.unreadCards),
          "liftRunningCards": Double(l.liftRunningCards),
          "latestUpdatedAtMs": Double(l.latestUpdatedAtMs),
        ] as [String: Any]
      },
      "projects": summary.projects.map { p in
        [
          "machineId": p.machineId,
          "projectId": p.projectId,
          "rootCards": Double(p.rootCards),
        ] as [String: Any]
      },
    ]
  }

  private static func encodeKv(_ entry: FfiCacheKvEntry) -> [String: Any] {
    var out: [String: Any] = [
      "key": entry.key,
      "value": String(decoding: entry.value, as: UTF8.self),
      "version": Double(entry.version),
      "updatedAtMs": Double(entry.updatedAtMs),
    ]
    if let expires = entry.expiresAtMs {
      out["expiresAtMs"] = Double(expires)
    }
    return out
  }

  private static func encodeCard(_ card: FfiShellCardRecord) -> [String: Any] {
    var out: [String: Any] = [
      "machineId": card.machineId,
      "threadId": card.threadId,
      "projectId": card.projectId,
      "title": card.title,
      "status": card.status,
      "running": card.running,
      "needsYou": card.needsYou,
      "archived": card.archived,
      "updatedAtMs": Double(card.updatedAtMs),
      "cardSeq": Double(card.cardSeq),
      "isRoot": card.isRoot,
      "priorityFlags": Double(card.priorityFlags),
    ]
    if let parent = card.parentThreadId {
      out["parentThreadId"] = parent
    }
    if let launcherKey = card.launcherKey {
      out["launcherKey"] = launcherKey
    }
    if !card.payload.isEmpty {
      out["payload"] = String(decoding: card.payload, as: UTF8.self)
    }
    return out
  }
}
#endif
