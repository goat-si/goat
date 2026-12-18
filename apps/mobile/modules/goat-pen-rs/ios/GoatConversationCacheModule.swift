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
    guard value >= 0, value <= 9_007_199_254_740_991, value.rounded() == value else {
      throw NSError(domain: "GoatConversationCache", code: 1, userInfo: [NSLocalizedDescriptionKey: "invalid seq"])
    }
    return UInt64(value)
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
  }
}
