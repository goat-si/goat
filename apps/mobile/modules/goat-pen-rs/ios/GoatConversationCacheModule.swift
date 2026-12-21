import ExpoModulesCore
import UIKit
#if canImport(GoatNativeControls)
import GoatNativeControls
#endif

/// Expo entrypoint of the conversation cache (PRD Part 12 P12-15). On first use, JS calls
/// start, which builds the host (no file is opened yet) and registers it with
/// NativeSuspension, so the app lifecycle closes the cache before every suspension. Every call runs on the module's own
/// serial queue: never the JS thread, the main thread or Expo's shared queue. Linked only into builds whose Rust
/// artifacts match the sources (plugins/withGoatPenRs.cjs).
public final class GoatConversationCacheModule: Module {
  private let queue = DispatchQueue(label: "si.goat.conversation-cache", qos: .userInitiated)
  /// Touched only on queue.
  private var host: GoatConversationCacheHost?
  /// The memory-warning observer (registered in OnCreate, removed in OnDestroy).
  private var memoryWarning: NSObjectProtocol?

  private func startedHost() throws -> GoatConversationCacheHost {
    if let host { return host }
    let started = try GoatConversationCacheHost(directory: GoatConversationCacheHost.defaultDirectory())
    NativeSuspension.shared.register(started)
    host = started
    return started
  }

  private static func seq(_ value: Double) throws -> UInt64 {
    guard value.isFinite, value >= 0, value <= 9_007_199_254_740_991, value.rounded() == value else {
      throw NSError(domain: "GoatConversationCache", code: 1, userInfo: [NSLocalizedDescriptionKey: "invalid seq"])
    }
    return UInt64(value)
  }

  private static func signedTimestamp(_ value: Double) throws -> Int64 {
    guard value.isFinite, value >= -9_007_199_254_740_991, value <= 9_007_199_254_740_991, value.rounded() == value else {
      throw NSError(domain: "GoatConversationCache", code: 5, userInfo: [NSLocalizedDescriptionKey: "invalid timestamp"])
    }
    return Int64(value)
  }

  private static func optionalTimestamp(_ value: Double?) throws -> Int64? {
    guard let value else { return nil }
    return try signedTimestamp(value)
  }

  private static func boundedLimit(_ value: Int, max maxValue: Int) throws -> UInt32 {
    guard value >= 1 else {
      throw NSError(domain: "GoatConversationCache", code: 6, userInfo: [NSLocalizedDescriptionKey: "invalid limit"])
    }
    return UInt32(min(value, maxValue))
  }

  public func definition() -> ModuleDefinition {
    Name("GoatConversationCache")

    OnCreate {
      // Straight to Rust on the work queue, behind any queued write: idle readers close, the -wal is emptied. A host
      // not started yet (no thread persistence this launch) has nothing to trim and nothing is created for it.
      self.memoryWarning = NotificationCenter.default.addObserver(
        forName: UIApplication.didReceiveMemoryWarningNotification, object: nil, queue: nil
      ) { [weak self] _ in
        guard let self else { return }
        self.queue.async { [weak self] in self?.host?.trimMemory() }
      }
    }

    OnDestroy {
      if let memoryWarning = self.memoryWarning {
        NotificationCenter.default.removeObserver(memoryWarning)
        self.memoryWarning = nil
      }
      self.queue.async {
        guard let host = self.host else { return }
        // Closed first: until it unregisters, a background task waits for it, so it never ends with this cache open.
        _ = host.cache.shutdown()
        NativeSuspension.shared.unregister(host)
        self.host = nil
      }
    }

    // Builds the host (directory and protection class; no SQLite file yet) and joins the lifecycle.
    AsyncFunction("start") { () throws -> [String: Any] in
      try self.startedHost().status()
    }.runOnQueue(queue)

    // One read transaction; a lifecycle refusal resolves as a miss.
    AsyncFunction("loadBaseline") { (scope: String) throws -> [String: Any]? in
      do {
        guard let loaded = try self.startedHost().loadBaseline(scope: scope) else { return nil }
        return ["seq": Double(loaded.seq), "payload": loaded.payload]
      } catch let error as ConversationCacheError where GoatConversationCacheHost.deferral(error) != nil {
        return nil
      }
    }.runOnQueue(queue)

    // One bounded write transaction (crate limits: 8 MiB, p99 <= 20 ms).
    AsyncFunction("saveBaseline") { (scope: String, seq: Double, payload: String, essential: Bool) throws -> [String: Any] in
      switch try self.startedHost().saveBaseline(scope: scope, seq: try Self.seq(seq), payload: payload, essential: essential) {
      case .saved:
        return ["status": "saved"]
      case let .deferred(reason):
        return ["status": "deferred", "reason": reason]
      }
    }.runOnQueue(queue)

    AsyncFunction("removeScopes") { (scopes: [String]) throws in
      try self.startedHost().removeScopes(scopes)
    }.runOnQueue(queue)

    AsyncFunction("listScopes") { () throws -> [String] in
      try self.startedHost().scopes()
    }.runOnQueue(queue)

    // Started this launch: one transaction per 512 scopes. Not started: nothing in this process
    // holds the files, so an earlier launch's files are deleted without opening SQLite.
    AsyncFunction("clear") { () throws in
      if let host = self.host {
        try host.clear()
        return
      }
      let directory = try GoatConversationCacheHost.defaultDirectory()
      for file in GoatConversationCacheHost.databaseFiles(in: directory)
      where FileManager.default.fileExists(atPath: file.path) {
        try FileManager.default.removeItem(at: file)
      }
    }.runOnQueue(queue)

    AsyncFunction("status") { () -> [String: Any]? in
      self.host?.status()
    }.runOnQueue(queue)

    AsyncFunction("trimMemory") { () -> [String: Any] in
      guard let report = self.host?.trimMemory() else {
        return ["ran": false, "closedReaders": 0, "vacuumedPages": 0, "walBytesBefore": 0, "walBytesAfter": 0]
      }
      return [
        "ran": report.ran,
        "closedReaders": Double(report.closedReaders),
        "vacuumedPages": Double(report.vacuumedPages),
        "walBytesBefore": Double(report.walBytesBefore),
        "walBytesAfter": Double(report.walBytesAfter),
      ]
    }.runOnQueue(queue)

    AsyncFunction("getKv") { (key: String, nowMs: Double?) throws -> [String: Any]? in
      let validatedNow = try Self.optionalTimestamp(nowMs)
      do {
        return try self.startedHost().getKv(key: key, nowMs: validatedNow)
      } catch let error as ConversationCacheError where GoatConversationCacheHost.deferral(error) != nil {
        return nil
      }
    }.runOnQueue(queue)

    AsyncFunction("getKvBatch") { (keys: [String], nowMs: Double?) throws -> [[String: Any]] in
      let validatedNow = try Self.optionalTimestamp(nowMs)
      do {
        return try self.startedHost().getKvBatch(keys: keys, nowMs: validatedNow)
      } catch let error as ConversationCacheError where GoatConversationCacheHost.deferral(error) != nil {
        return []
      }
    }.runOnQueue(queue)

    AsyncFunction("listKvPrefix") { (prefix: String, afterKey: String?, nowMs: Double?, limit: Int) throws -> [[String: Any]] in
      let validatedNow = try Self.optionalTimestamp(nowMs)
      let validatedLimit = try Self.boundedLimit(limit, max: 1_024)
      do {
        return try self.startedHost().listKvPrefix(
          prefix: prefix, afterKey: afterKey, nowMs: validatedNow, limit: validatedLimit
        )
      } catch let error as ConversationCacheError where GoatConversationCacheHost.deferral(error) != nil {
        return []
      }
    }.runOnQueue(queue)

    AsyncFunction("putKv") { (key: String, value: String, version: Double, updatedAtMs: Double, expiresAtMs: Double?, essential: Bool) throws -> [String: Any] in
      let outcome = try self.startedHost().putKv(
        key: key,
        value: value,
        version: try Self.seq(version),
        updatedAtMs: try Self.signedTimestamp(updatedAtMs),
        expiresAtMs: try Self.optionalTimestamp(expiresAtMs),
        essential: essential
      )
      return Self.encodeOutcome(outcome)
    }.runOnQueue(queue)

    AsyncFunction("deleteKv") { (key: String, essential: Bool) throws -> [String: Any] in
      Self.encodeOutcome(try self.startedHost().deleteKv(key: key, essential: essential))
    }.runOnQueue(queue)

    AsyncFunction("pruneExpiredKv") { (nowMs: Double, essential: Bool) throws -> [String: Any] in
      Self.encodeOutcome(try self.startedHost().pruneExpiredKv(nowMs: try Self.signedTimestamp(nowMs), essential: essential))
    }.runOnQueue(queue)

    AsyncFunction("clearKvPrefix") { (prefix: String, essential: Bool) throws -> [String: Any] in
      Self.encodeOutcome(try self.startedHost().clearKvPrefix(prefix: prefix, essential: essential))
    }.runOnQueue(queue)

    AsyncFunction("clearAllKv") { (essential: Bool) throws -> [String: Any] in
      Self.encodeOutcome(try self.startedHost().clearAllKv(essential: essential))
    }.runOnQueue(queue)

    AsyncFunction("upsertShellCards") { (cards: [[String: Any]], essential: Bool) throws -> [String: Any] in
      let decoded = try cards.map(Self.decodeCard)
      return Self.encodeOutcome(try self.startedHost().upsertShellCards(decoded, essential: essential))
    }.runOnQueue(queue)

    AsyncFunction("deleteShellCards") { (keys: [[String: Any]], essential: Bool) throws -> [String: Any] in
      let decoded = try keys.map(Self.decodeCardKey)
      return Self.encodeOutcome(try self.startedHost().deleteShellCards(decoded, essential: essential))
    }.runOnQueue(queue)

    AsyncFunction("syncShellDelta") { (upserts: [[String: Any]], deletes: [[String: Any]], kvPuts: [[String: Any]], kvDeletes: [String], essential: Bool) throws -> [String: Any] in
      let decodedUpserts = try upserts.map(Self.decodeCard)
      let decodedDeletes = try deletes.map(Self.decodeCardKey)
      let decodedKv = try kvPuts.map(Self.decodeKvEntry)
      return Self.encodeOutcome(
        try self.startedHost().syncShellDelta(
          upserts: decodedUpserts,
          deletes: decodedDeletes,
          kvPuts: decodedKv,
          kvDeletes: kvDeletes,
          essential: essential
        )
      )
    }.runOnQueue(queue)

    AsyncFunction("clearShellMachine") { (machineId: String, essential: Bool) throws -> [String: Any] in
      Self.encodeOutcome(try self.startedHost().clearShellMachine(machineId: machineId, essential: essential))
    }.runOnQueue(queue)

    AsyncFunction("clearAllShellCards") { (essential: Bool) throws -> [String: Any] in
      Self.encodeOutcome(try self.startedHost().clearAllShellCards(essential: essential))
    }.runOnQueue(queue)

    AsyncFunction("queryShellCards") { (filter: [String: Any], cursor: [String: Any]?, limit: Int) throws -> [String: Any] in
      let decodedFilter = Self.decodeFilter(filter)
      let decodedCursor = try cursor.flatMap(Self.decodeCursor)
      let validatedLimit = try Self.boundedLimit(limit, max: 256)
      return try self.startedHost().queryShellCards(
        filter: decodedFilter, cursor: decodedCursor, limit: validatedLimit
      )
    }.runOnQueue(queue)

    AsyncFunction("getShellCards") { (keys: [[String: Any]]) throws -> [[String: Any]] in
      let decoded = try keys.map(Self.decodeCardKey)
      return try self.startedHost().getShellCards(decoded)
    }.runOnQueue(queue)

    AsyncFunction("shellSummary") { () throws -> [String: Any] in
      try self.startedHost().shellSummary()
    }.runOnQueue(queue)
  }

  private static func encodeOutcome(_ outcome: GoatConversationCacheHost.SaveOutcome) -> [String: Any] {
    switch outcome {
    case .saved:
      return ["status": "saved"]
    case let .deferred(reason):
      return ["status": "deferred", "reason": reason]
    }
  }

  private static func optionalUInt32(_ raw: Any?) -> UInt32 {
    if let intVal = raw as? Int, intVal >= 0, intVal <= Int(UInt32.max) {
      return UInt32(intVal)
    }
    if let dblVal = raw as? Double, dblVal.isFinite, dblVal >= 0, dblVal <= Double(UInt32.max) {
      return UInt32(dblVal)
    }
    return 0
  }

  private static func optionalUInt8(_ raw: Any?) -> UInt8? {
    if let intVal = raw as? Int, intVal >= 0, intVal <= Int(UInt8.max) {
      return UInt8(intVal)
    }
    if let dblVal = raw as? Double, dblVal.isFinite, dblVal >= 0, dblVal <= Double(UInt8.max) {
      return UInt8(dblVal)
    }
    return nil
  }

  private static func decodeCard(_ raw: [String: Any]) throws -> FfiShellCardRecord {
    guard let machineId = raw["machineId"] as? String,
          let threadId = raw["threadId"] as? String,
          let projectId = raw["projectId"] as? String,
          let title = raw["title"] as? String,
          let status = raw["status"] as? String
    else {
      throw NSError(domain: "GoatConversationCache", code: 2, userInfo: [NSLocalizedDescriptionKey: "invalid shell card"])
    }
    let updatedAtMs = try Self.signedTimestamp((raw["updatedAtMs"] as? Double) ?? Double((raw["updatedAtMs"] as? Int) ?? 0))
    let cardSeq = try Self.seq((raw["cardSeq"] as? Double) ?? Double((raw["cardSeq"] as? Int) ?? 0))
    let payloadStr = (raw["payload"] as? String) ?? ""
    return FfiShellCardRecord(
      machineId: machineId,
      threadId: threadId,
      projectId: projectId,
      parentThreadId: raw["parentThreadId"] as? String,
      title: title,
      status: status,
      running: (raw["running"] as? Bool) ?? false,
      needsYou: (raw["needsYou"] as? Bool) ?? false,
      archived: (raw["archived"] as? Bool) ?? false,
      updatedAtMs: updatedAtMs,
      cardSeq: cardSeq,
      payload: Data(payloadStr.utf8),
      launcherKey: raw["launcherKey"] as? String,
      isRoot: (raw["isRoot"] as? Bool) ?? true,
      priorityFlags: Self.optionalUInt32(raw["priorityFlags"])
    )
  }

  private static func decodeCardKey(_ raw: [String: Any]) throws -> FfiCacheShellCardKey {
    guard let machineId = raw["machineId"] as? String, let threadId = raw["threadId"] as? String else {
      throw NSError(domain: "GoatConversationCache", code: 3, userInfo: [NSLocalizedDescriptionKey: "invalid shell card key"])
    }
    return FfiCacheShellCardKey(machineId: machineId, threadId: threadId)
  }

  private static func decodeKvEntry(_ raw: [String: Any]) throws -> FfiCacheKvEntry {
    guard let key = raw["key"] as? String, let value = raw["value"] as? String else {
      throw NSError(domain: "GoatConversationCache", code: 4, userInfo: [NSLocalizedDescriptionKey: "invalid kv entry"])
    }
    let version = try Self.seq((raw["version"] as? Double) ?? Double((raw["version"] as? Int) ?? 1))
    let updatedAtMs = try Self.signedTimestamp((raw["updatedAtMs"] as? Double) ?? Double((raw["updatedAtMs"] as? Int) ?? 0))
    let expiresAtMs = try Self.optionalTimestamp(raw["expiresAtMs"] as? Double)
    return FfiCacheKvEntry(
      key: key,
      value: Data(value.utf8),
      version: version,
      updatedAtMs: updatedAtMs,
      expiresAtMs: expiresAtMs
    )
  }

  private static func decodeFilter(_ raw: [String: Any]) -> FfiCardQueryFilter {
    FfiCardQueryFilter(
      machineId: raw["machineId"] as? String,
      projectId: raw["projectId"] as? String,
      parentThreadId: raw["parentThreadId"] as? String,
      needsYou: raw["needsYou"] as? Bool,
      running: raw["running"] as? Bool,
      searchQuery: raw["searchQuery"] as? String,
      archived: raw["archived"] as? Bool,
      rootOnly: raw["rootOnly"] as? Bool,
      priorityOnly: raw["priorityOnly"] as? Bool,
      launcherKey: raw["launcherKey"] as? String
    )
  }

  private static func decodeCursor(_ raw: [String: Any]) throws -> FfiCardQueryCursor? {
    guard let threadId = raw["threadId"] as? String, let machineId = raw["machineId"] as? String else { return nil }
    let updatedAtMs = try Self.signedTimestamp((raw["updatedAtMs"] as? Double) ?? Double((raw["updatedAtMs"] as? Int) ?? 0))
    return FfiCardQueryCursor(
      updatedAtMs: updatedAtMs,
      threadId: threadId,
      machineId: machineId,
      sortRank: Self.optionalUInt8(raw["sortRank"])
    )
  }
}
