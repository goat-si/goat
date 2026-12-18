import ExpoModulesCore
#if canImport(GoatNativeControls)
import GoatNativeControls
#endif

extension GoatPenRsServiceGroup {
  /// HTTP tunnels and media transfers over Pen (L2-B-wire): the Rust HTTP pool, owner generations and media proxy.
  static let httpMedia = GoatPenRsServiceGroup(id: "httpMedia", jsName: "HttpMedia", rustVersion: 1, events: [
    "onPenHttpUploadProgress",
  ])
}

/// The process's one Rust HTTP service (like Go's process-wide tunnel pool): created by the first request JS sends to
/// Rust, never by cleanup, and kept across JS reloads so their owner generations and routes stay valid.
final class GoatPenRsHttpMediaHost: @unchecked Sendable {
  static let shared = GoatPenRsHttpMediaHost()
  private let lock = NSLock()
  private var service: PenHttpMedia?

  func ensure(channel: PenChannel) -> PenHttpMedia {
    lock.lock(); defer { lock.unlock() }
    if let service { return service }
    let config = defaultPenHttpMediaConfig(channel: channel)
    // Read only: the store Rust claimed this launch, else the dials use the addresses JS passes.
    let created: PenHttpMedia
    if let hints = (PenDirectHintOwnership.shared.rustProvider as? GoatPenRustHintProvider)?.cache {
      created = PenHttpMedia.newWithDirectHintCache(config: config, cache: hints)
    } else {
      created = PenHttpMedia(config: config)
    }
    service = created
    return created
  }

  func existing() -> PenHttpMedia? {
    lock.lock(); defer { lock.unlock() }
    return service
  }
}

/// Settles one JS promise from Rust's completion: the result JSON, or the Go-compatible error code and message.
final class GoatPenRsHttpMediaCompletion: PenHttpCompletion, @unchecked Sendable {
  private let promise: Promise
  init(_ promise: Promise) { self.promise = promise }
  func onSuccess(resultJson: String) { promise.resolve(resultJson) }
  func onFailure(failure: PenHttpFailure) { promise.reject(failure.code, failure.message) }
}

/// Forwards throttled upload progress callbacks from Rust to the module's JS event stream.
final class GoatPenRsHttpUploadProgress: PenHttpUploadProgress, @unchecked Sendable {
  private let requestId: String
  private let emit: (String, [String: Any]) -> Void
  init(requestId: String, emit: @escaping (String, [String: Any]) -> Void) {
    self.requestId = requestId
    self.emit = emit
  }
  func onProgress(bytesSent: UInt64, totalBytes: UInt64) {
    emit("onPenHttpUploadProgress", [
      "requestId": requestId,
      "bytesSent": Double(bytesSent),
      "totalBytes": Double(totalBytes),
    ])
  }
}

extension GoatPenRsModule {
  private var httpMediaChannel: PenChannel {
    Bundle.main.bundleIdentifier?.hasPrefix("si.goat.goat2.mobile.dev") == true ? .dev : .release
  }

  /// `GoatPenRs.HttpMedia`. Requests take the JSON of the options JS builds for Go and return at once (Rust runs them
  /// on its own runtime); cleanup calls act only on a service that already exists, so they never start Rust for a
  /// launch on Go.
  func httpMediaDefinition() -> ClassDefinition {
    let group = GoatPenRsServiceGroup.httpMedia
    let host = GoatPenRsHttpMediaHost.shared
    let channel = httpMediaChannel
    return Class(group.jsName) {
      StaticFunction("version") { group.rustVersion }
      StaticFunction("started") { host.existing() != nil }
      StaticFunction("compiledRelays") { penHttpCompiledRelays(channel: channel) }
      StaticFunction("ownerGeneration") { (owner: String) -> Double in
        Double(host.ensure(channel: channel).ownerGeneration(owner: owner))
      }
      StaticAsyncFunction("fetchToSink") { (requestJson: String, promise: Promise) in
        host.ensure(channel: channel).fetchToSink(requestJson: requestJson, completion: GoatPenRsHttpMediaCompletion(promise))
      }
      StaticAsyncFunction("upload") { (requestJson: String, promise: Promise) in
        host.ensure(channel: channel).upload(requestJson: requestJson, completion: GoatPenRsHttpMediaCompletion(promise))
      }
      StaticAsyncFunction("uploadWithProgress") { (requestJson: String, requestId: String, promise: Promise) in
        let progress = GoatPenRsHttpUploadProgress(requestId: requestId) { [weak self] name, body in
          self?.sendEvent(name, body)
        }
        host.ensure(channel: channel).uploadWithProgress(
          requestJson: requestJson,
          progress: progress,
          completion: GoatPenRsHttpMediaCompletion(promise)
        )
      }
      StaticAsyncFunction("uploadBytes") { (requestJson: String, body: Data, requestId: String, promise: Promise) in
        let progress: PenHttpUploadProgress? = requestId.isEmpty ? nil : GoatPenRsHttpUploadProgress(requestId: requestId) { [weak self] name, payload in
          self?.sendEvent(name, payload)
        }
        host.ensure(channel: channel).uploadBytes(
          requestJson: requestJson,
          body: body,
          progress: progress,
          completion: GoatPenRsHttpMediaCompletion(promise)
        )
      }
      StaticAsyncFunction("registerMediaProxyRoute") { (requestJson: String, promise: Promise) in
        host.ensure(channel: channel)
          .registerMediaProxyRoute(requestJson: requestJson, completion: GoatPenRsHttpMediaCompletion(promise))
      }
      StaticFunction("unregisterMediaProxyRoute") { (routeUrl: String) -> Void in
        if let service = host.existing() {
          service.unregisterMediaProxyRoute(routeUrl: routeUrl)
        }
      }
      // Creates the service: a cancel can overtake the queued start of a cold first request, and Rust then remembers it.
      StaticFunction("cancel") { (requestId: String) -> Bool in
        host.ensure(channel: channel).cancel(requestId: requestId)
      }
      StaticFunction("evict") { () -> Double in
        Double(host.existing()?.evict() ?? 0)
      }
      // Before a Go socket or pairing dial (L2-E): this key's idle Rust sessions at the node give their phone slots back.
      // Only a running service has any; resolves {"closed":false} without starting one.
      StaticAsyncFunction("closeIdleForNode") { (requestJson: String, promise: Promise) in
        guard let service = host.existing() else {
          promise.resolve(#"{"closed":false}"#)
          return
        }
        service.closeIdleForNode(requestJson: requestJson, completion: GoatPenRsHttpMediaCompletion(promise))
      }
      // -1: no Rust service in this process, so nothing of the owner runs on Rust.
      StaticFunction("commitOwnerRetirement") { (owner: String) -> Double in
        guard let service = host.existing() else { return -1 }
        return Double(service.commitOwnerRetirement(owner: owner))
      }
      StaticFunction("sweepOwner") { (owner: String, belowGen: Double) -> Double in
        guard let service = host.existing(), belowGen.isFinite, belowGen >= 0 else { return 0 }
        return Double(service.sweepOwner(owner: owner, below: UInt64(belowGen)))
      }
    }
  }
}
