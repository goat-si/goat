import ExpoModulesCore
import Foundation
import UIKit
#if canImport(GoatNativeControls)
import GoatNativeControls
#endif
#if canImport(GoatThreadFeedNative)
import GoatThreadFeedNative
#endif

/// Forwards bridge callbacks (any thread) to the module's JS events.
private final class EventSink: @unchecked Sendable {
  weak var module: GoatPenRsModule?

  func send(_ name: String, _ body: [String: Any]) {
    module?.sendEvent(name, body)
  }
}

/// Expo entrypoint of the Rust client core (PRD Part 12). One engine per attached Pen socket
/// (`GoatClientCoreSockets`), fed by the socket's reader thread through GoatNativeControls' `NativeFrameIngress`; every
/// `onTransportActivity` event names the socket it counts, so JS touches only that socket's watchdog and lease. Linked
/// only into builds whose Rust artifacts match the sources (plugins/withGoatPenRs.cjs).
public final class GoatPenRsModule: Module {
  private let events = EventSink()
  private let lock = NSLock()
  /// Built on the first attachSocket.
  /// Guarded by lock.
  private var sockets: GoatClientCoreSockets?
  /// Pairing, idle launches and recovery launches do not construct a transport.
  /// Guarded by lock.
  private var transport: GoatPenTransportBridge?
  private var board: GoatBoardBridge?
  private var destroyed = false
  /// The memory-warning observer (registered in OnCreate, removed in OnDestroy).
  private var memoryWarning: NSObjectProtocol?
  private let trimQueue = DispatchQueue(label: "goat.client-core.trim", qos: .utility)

  private func boardBridge() -> GoatBoardBridge? {
    lock.lock()
    defer { lock.unlock() }
    guard !destroyed else { return nil }
    if let board { return board }
    let created = GoatBoardBridge()
    board = created
    return created
  }

  private func existingSockets() -> GoatClientCoreSockets? {
    lock.lock()
    defer { lock.unlock() }
    return sockets
  }

  private func existingTransport() -> GoatPenTransportBridge? {
    lock.lock()
    defer { lock.unlock() }
    return transport
  }

  private var channel: PenChannel {
    Bundle.main.bundleIdentifier?.hasPrefix("si.goat.goat2.mobile.dev") == true ? .dev : .release
  }

  private func fenceDirectHints(_ nodeId: String) {
    let bridge = existingTransport()
    bridge?.forgetDirectAddrs(nodeId: nodeId)
    bridge?.forgetNodeRelayWinner(nodeId: nodeId)
  }

  private func ensureTransport() throws -> GoatPenTransportBridge {
    lock.lock()
    defer { lock.unlock() }
    if destroyed {
      throw NSError(domain: "GoatPenRs", code: 2, userInfo: [NSLocalizedDescriptionKey: "module destroyed"])
    }
    if let transport { return transport }
    let events = self.events
    let isDevBuild = channel == .dev
    var cfg = defaultPenTransportConfig()
    cfg.channel = channel
    cfg.enforceRelayAllowlist = true
    let created = GoatPenTransportBridge(config: cfg, emit: { name, body in
      if isDevBuild && name == "onPenSocketOpen" {
        NSLog("GoatPenRs machine socket opened")
      }
      events.send(name, body)
    })
    transport = created
    return created
  }

  /// Attaches under the module lock, so an attach either finishes before OnDestroy takes the table (which then detaches
  /// it) or sees the module destroyed and attaches nothing.
  private func attach(socketId: String) throws -> Bool {
    lock.lock()
    defer { lock.unlock() }
    if destroyed { return false }
    if let sockets { return try sockets.attach(socketId: socketId) }
    let events = self.events
    let created = GoatClientCoreSockets(
      onActivity: { socketId, activity in
        events.send("onTransportActivity", [
          "socketId": socketId,
          "sequence": Double(activity.sequence),
          "frames": Double(activity.frames),
          "bytes": Double(activity.bytes),
        ])
      },
      onError: { socketId, error in
        events.send("onCoreError", ["socketId": socketId, "message": String(describing: error)])
      }
    )
    sockets = created
    return try created.attach(socketId: socketId)
  }

  public func definition() -> ModuleDefinition {
    Name("GoatPenRs")
    // One declaration for the module and every service group (GoatPenRsServiceGroups.events).
    Events(GoatPenRsServiceGroups.events(core: [
      "onTransportActivity",
      "onCoreError",
      "onPenSocketOpen",
      "onPenSocketMessage",
      "onPenSocketMessages",
      "onPenSocketBinary",
      "onPenSocketClose",
    ]))

    // goat.mobile.pen_services.v1 groups, one class each (GoatPenRs+<Group>.swift). Group lanes edit only their file.
    pairingDefinition()
    httpMediaDefinition()
    sleepDefinition()
    outboxDefinition()

    OnCreate {
      self.events.module = self
      self.sleepModuleCreated()
      FeedReducerRegistry.shared.register(GoatFeedReducerBridge.make)
      // The memory warning goes straight to Rust, whatever JavaScript is doing (a busy or collecting Hermes runtime
      // would deliver a JS-side event late): every attached engine gives back its spare memory on a background queue.
      self.memoryWarning = NotificationCenter.default.addObserver(
        forName: UIApplication.didReceiveMemoryWarningNotification, object: nil, queue: nil
      ) { [weak self] _ in
        guard let self else { return }
        let sockets = self.existingSockets()
        self.trimQueue.async { sockets?.trimMemory() }
      }
    }

    OnDestroy {
      if let memoryWarning = self.memoryWarning {
        NotificationCenter.default.removeObserver(memoryWarning)
        self.memoryWarning = nil
      }
      self.sleepModuleDestroyed()
      self.lock.lock()
      self.destroyed = true
      let sockets = self.sockets
      self.sockets = nil
      let transport = self.transport
      self.transport = nil
      self.board = nil
      self.lock.unlock()
      self.pairingTeardown()
      transport?.destroy()
      sockets?.detachAll()
    }

    Function("claimDirectHints") { () -> Bool in
      PenDirectHintOwnership.shared.claimRust { try GoatPenRustHintProvider(channel: self.channel) } != nil
    }

    // Whether this process already has the Rust provider (a JS reload inherits it): read only, opens nothing.
    Function("directHintsClaimed") { () -> Bool in
      PenDirectHintOwnership.shared.rustProvider is GoatPenRustHintProvider
    }

    // A JS runtime that did not claim the file forgets by deleting it, never loading it; false once a provider owns it
    // (mobile Pen L3-A). On the hint queue, behind any forget already queued. Without a cache path the forget cannot be
    // verified, so it rejects.
    AsyncFunction("discardDirectHints") { () throws -> Bool in
      guard let path = PenDirectHintOwnership.shared.cacheFilePath else {
        throw NSError(domain: "GoatPenRs", code: 5, userInfo: [NSLocalizedDescriptionKey: "the direct hint cache path is unavailable"])
      }
      return try PenDirectHintOwnership.shared.discardUnclaimed(path: path)
    }.runOnQueue(GoatPenRustHintProvider.queue)

    AsyncFunction("directHintsReady") { (timeoutMs: Int) throws -> Bool in
      try GoatPenRustHintProvider.claimed().cache.waitLoaded(timeoutMs: UInt32(clamping: timeoutMs))
    }.runOnQueue(GoatPenRustHintProvider.queue)

    AsyncFunction("directHintsForget") { (nodeIds: [String]) throws in
      for nodeId in nodeIds { self.fenceDirectHints(nodeId) }
      try GoatPenRustHintProvider.claimed().cache.forgetNodes(nodeIds: nodeIds)
    }.runOnQueue(GoatPenRustHintProvider.queue)

    AsyncFunction("directHintsForgetStoredBefore") { (nodeIds: [String], atMs: Double) throws in
      guard atMs.isFinite, atMs >= 0, atMs < Double(Int64.max) else {
        throw NSError(domain: "GoatPenRs", code: 4, userInfo: [NSLocalizedDescriptionKey: "invalid direct hint cutoff"])
      }
      for nodeId in nodeIds { self.fenceDirectHints(nodeId) }
      try GoatPenRustHintProvider.claimed().cache.forgetNodesStoredBefore(nodeIds: nodeIds, atMs: Int64(atMs))
    }.runOnQueue(GoatPenRustHintProvider.queue)

    AsyncFunction("directHintsClear") { () throws in
      let bridge = self.existingTransport()
      bridge?.clearDirectAddrs()
      bridge?.forgetRelayWinners()
      try GoatPenRustHintProvider.claimed().clear()
    }.runOnQueue(GoatPenRustHintProvider.queue)

    AsyncFunction("directHintsNetworkChanged") { () throws in
      self.existingTransport()?.forgetRelayWinners()
      // Every Rust dialer and the MagicDNS names (process-wide), with or without a transport this launch.
      penForgetPaths()
      try GoatPenRustHintProvider.claimed().noteNetworkChanged()
    }.runOnQueue(GoatPenRustHintProvider.queue)

    // Direct WebSocket codec only. The Go Pen reader cannot deliver raw Z1 messages.
    Function("offerClientWsZstd") { (reqId: String) -> String in
      clientWsZstdOffer(reqId: reqId)
    }

    Function("decodeClientWsZstd") { (bytes: Data, mode: String) throws -> String in
      try decodeClientWsZstd(bytes: bytes, mode: mode)
    }

    // Each call takes one lock and one short engine call; none waits on I/O.
    Function("attachBoard") { (scope: [String: Any], json: String) -> [String: Any] in
      self.boardBridge()?.attachBoard(scope: scope, snapshotJson: json) ?? ["ok": false, "rejection": ["code": "scope_not_attached", "message": "module destroyed"]]
    }
    Function("applyBoard") { (scope: [String: Any], json: String) -> [String: Any] in
      self.boardBridge()?.applyBoard(scope: scope, updateJson: json) ?? ["ok": false, "rejection": ["code": "scope_not_attached", "message": "module destroyed"]]
    }
    Function("drainBoard") { (scope: [String: Any], revision: Double) -> [String: Any] in
      self.boardBridge()?.drainBoard(scope: scope, fromRevision: revision) ?? ["ok": false, "rejection": ["code": "scope_not_attached", "message": "module destroyed"]]
    }
    Function("markBoardRead") { (scope: [String: Any], seq: Double) -> [String: Any] in
      self.boardBridge()?.markRead(scope: scope, seq: seq) ?? ["ok": false, "rejection": ["code": "scope_not_attached", "message": "module destroyed"]]
    }
    Function("detachBoard") { (scope: [String: Any]) -> [String: Any] in
      self.boardBridge()?.detachBoard(scope: scope) ?? ["ok": false, "rejection": ["code": "scope_not_attached", "message": "module destroyed"]]
    }
    Function("attachSocket") { (socketId: String) throws -> Bool in
      try self.attach(socketId: socketId)
    }

    Function("detachSocket") { (socketId: String) -> Bool in
      self.existingSockets()?.detach(socketId: socketId) ?? false
    }

    Function("routeSubscription") { (socketId: String, subId: String, scope: [String: Any]) throws -> Bool in
      guard let scope = GoatClientCoreSockets.scope(from: scope) else {
        throw NSError(domain: "GoatPenRs", code: 1, userInfo: [NSLocalizedDescriptionKey: "invalid scope"])
      }
      return try self.existingSockets()?.route(socketId: socketId, subId: subId, scope: scope) ?? false
    }

    Function("unrouteSubscription") { (socketId: String, subId: String) throws -> Bool in
      try self.existingSockets()?.unroute(socketId: socketId, subId: subId) ?? false
    }

    Function("stats") { (socketId: String) -> [String: Double]? in
      guard let stats = try? self.existingSockets()?.engine(socketId: socketId)?.stats() else { return nil }
      return [
        "revision": Double(stats.revision),
        "pendingChanges": Double(stats.pendingChanges),
        "scopes": Double(stats.scopes),
        "routes": Double(stats.routes),
        "jsItems": Double(stats.jsItems),
        "rawConsumed": Double(stats.rawConsumed),
        "rawRejected": Double(stats.rawRejected),
        "activityListeners": Double(stats.activityListeners),
        "listenerFailures": Double(stats.listenerFailures),
      ]
    }

    // Default transport for machine WebSockets on linked builds.
    Function("penTransportAvailable") { () -> Bool in
      return true
    }

    // The relays compiled into this build's channel (pen_compiled_relays): the machine socket path's list, read without
    // the Go module (mobile Pen L1-E). Static data in this library; no I/O.
    Function("penCompiledRelays") { () -> [String] in
      penCompiledRelays(channel: self.channel)
    }

    Function("penNewIdentity") { () throws -> [String: String] in
      let keys = try penNewIdentity()
      return [
        "nodeId": keys.nodeId,
        "noisePub": keys.noisePubB64,
        "noiseKey": keys.noiseKeyB64,
        "signPub": keys.signPubB64,
        "signKey": keys.signKeyB64,
      ]
    }

    Function("penOpenSocket") { (raw: [String: Any]) throws -> Bool in
      guard
        let socketId = raw["socketId"] as? String,
        let nodeId = raw["nodeId"] as? String,
        let remoteNoisePub = raw["remoteNoisePub"] as? String,
        let localNoiseKey = raw["localNoiseKey"] as? String,
        let service = raw["service"] as? String,
        let wsPath = raw["wsPath"] as? String
      else {
        throw NSError(domain: "GoatPenRs", code: 3, userInfo: [NSLocalizedDescriptionKey: "invalid penOpenSocket options"])
      }
      let localSignKey = (raw["localSignKey"] as? String) ?? ""
      let generation = UInt64((raw["generation"] as? Double) ?? 0)
      let timeoutMs = UInt64((raw["timeoutMs"] as? Double) ?? 15_000)
      let relays = (raw["relays"] as? [String]) ?? []
      let fallbackRelays = (raw["fallbackRelays"] as? [String]) ?? []
      let direct = (raw["direct"] as? [String]) ?? []
      let opts = PenOpenOptions(
        socketId: socketId,
        generation: generation,
        nodeId: nodeId,
        remoteNoisePubB64: remoteNoisePub,
        localNoiseKeyB64: localNoiseKey,
        localSignKeyB64: localSignKey,
        relays: relays,
        fallbackRelays: fallbackRelays,
        direct: direct,
        service: service,
        wsPath: wsPath,
        timeoutMs: timeoutMs
      )
      try self.ensureTransport().openSocket(options: opts)
      return true
    }

    Function("penCancelOpen") { (socketId: String, generation: Double) throws -> Bool in
      try self.existingTransport()?.cancelOpen(socketId: socketId, generation: UInt64(max(0, generation))) ?? false
    }

    Function("penSendText") { (socketId: String, text: String) throws -> Bool in
      try self.ensureTransport().sendText(socketId: socketId, text: text)
      return true
    }

    Function("penSendBinary") { (socketId: String, dataBase64: String) throws -> Bool in
      // Base64 length of the largest permitted 16 KiB PCM16 chunk.
      guard dataBase64.utf8.count <= 21_848, let data = Data(base64Encoded: dataBase64) else {
        throw NSError(domain: "GoatPenRs", code: 4, userInfo: [NSLocalizedDescriptionKey: "invalid base64 data"])
      }
      try self.ensureTransport().sendBinary(socketId: socketId, data: data)
      return true
    }

    Function("penOfferSchemaBinary") { (socketId: String, reqId: String) throws -> Bool in
      try self.ensureTransport().offerSchemaBinary(socketId: socketId, reqId: reqId)
      return true
    }

    Function("penOfferClientWsZstd") { (socketId: String, reqId: String, includeSchemaBinary: Bool) throws -> Bool in
      try self.ensureTransport().offerClientWsZstd(
        socketId: socketId, reqId: reqId, includeSchemaBinary: includeSchemaBinary)
      return true
    }

    Function("penSendSchemaBinary") { (socketId: String, text: String) throws -> Bool in
      try self.ensureTransport().sendSchemaBinary(socketId: socketId, text: text)
      return true
    }

    Function("penCloseSocket") { (socketId: String, code: Int, reason: String) throws -> Bool in
      let safeCode = UInt16(clamping: max(0, code))
      return try self.existingTransport()?.closeSocket(socketId: socketId, code: safeCode, reason: reason) ?? false
    }

    Function("penSocketPath") { (socketId: String) -> String in
      self.existingTransport()?.socketPath(socketId: socketId) ?? "unknown"
    }

    // What the person is looking at (penTransportBridge.ts): other threads and background sockets wait
    // the offscreen window. No transport yet means no queued frames, so there is nothing to scope.
    Function("penSetActiveScope") { (socketIds: [String], threadId: String?) -> Bool in
      guard let transport = self.existingTransport() else { return false }
      transport.setActiveScope(socketIds: socketIds, threadId: threadId)
      return true
    }

    Function("penClearActiveScope") { () -> Bool in
      guard let transport = self.existingTransport() else { return false }
      transport.clearActiveScope()
      return true
    }

    Function("penForgetRelayWinners") { () in
      self.existingTransport()?.forgetRelayWinners()
      penForgetPaths()
    }

    // Process-wide path signals (L2-E): no transport or service is created for them.
    Function("penForgetPaths") { () in
      penForgetPaths()
    }

    Function("penRetireTunnels") { () -> Int in
      Int(penRetireTunnels())
    }

    Function("penForgetNodeRelayWinner") { (nodeId: String) in
      self.existingTransport()?.forgetNodeRelayWinner(nodeId: nodeId)
    }

    Function("penForgetDirectAddrs") { (nodeId: String) in
      self.existingTransport()?.forgetDirectAddrs(nodeId: nodeId)
    }

    Function("penClearDirectAddrs") { () in
      self.existingTransport()?.clearDirectAddrs()
    }

    Function("penTransportStats") { () -> [String: Any]? in
      self.existingTransport()?.stats()
    }
  }
}

