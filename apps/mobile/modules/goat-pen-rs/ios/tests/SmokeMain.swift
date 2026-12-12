import Foundation

// Swift 6 smoke test of the generated bindings and GoatClientCoreBridge against the real library
// (scripts/generate-bindings.sh --check). Exits non-zero on the first failed expectation.

func expect(_ condition: Bool, _ message: String) {
  if !condition {
    FileHandle.standardError.write(Data("smoke: \(message)\n".utf8))
    exit(1)
  }
}

final class Collected: @unchecked Sendable {
  private let lock = NSLock()
  private var texts: [String: String] = [:]
  private var beats: [TransportActivity] = []
  private var errors: [String] = []

  func apply(_ batch: ChangeBatch) {
    lock.lock()
    defer { lock.unlock() }
    for change in batch.changes {
      switch change {
      case let .textReplaced(_, item, _, _, _, text, _):
        texts[item.itemId] = text
      case let .textAppended(_, item, _, _, _, text, _, _):
        texts[item.itemId, default: ""] += text
      default:
        break
      }
    }
  }

  func beat(_ activity: TransportActivity) { lock.lock(); beats.append(activity); lock.unlock() }
  func fail(_ error: Error) { lock.lock(); errors.append(String(describing: error)); lock.unlock() }
  func text(_ item: String) -> String? { lock.lock(); defer { lock.unlock() }; return texts[item] }
  var beatCount: Int { lock.lock(); defer { lock.unlock() }; return beats.count }
  var errorCount: Int { lock.lock(); defer { lock.unlock() }; return errors.count }
}

func thread(_ id: String) -> StreamScope {
  .thread(key: ThreadKey(accountGeneration: 1, environmentId: "env", machineId: nil, threadId: id))
}

func append(_ item: String, _ offset: UInt64, _ text: String) -> IngestFrame {
  .textAppend(frame: TextAppendInput(
    sourceThread: "t", itemId: item, offset: offset, text: text, replace: false, streamKind: nil))
}

@main
struct SmokeMain {
  static func main() throws {
    let engine = try ClientCoreEngine(config: defaultEngineConfig())
    let collected = Collected()
    let drained = DispatchSemaphore(value: 0)
    let bridge = GoatClientCoreBridge(
      engine: engine,
      onBatch: { batch in
        collected.apply(batch)
        drained.signal()
      },
      onActivity: { collected.beat($0) },
      onError: { collected.fail($0) }
    )
    try bridge.start()

    let scope = thread("t")
    expect(try engine.openScope(scope: scope), "scope opens")
    let report = try engine.ingestBatch(scope: scope, frames: [
      .cursor(sourceThread: "t", cursor: ThreadCursor(epoch: "e1", seq: 1)),
      .log(sourceThread: "t", event: .runStarted(seq: 2, runId: "r1")),
      append("a", 0, "안녕하세요 "),
      append("a", 6, "😀!"),
    ])
    expect(report.applied == 4 && report.ignored == 0, "all frames applied: \(report)")
    expect(drained.wait(timeout: .now() + 10) == .success, "the bridge drained after the wake")
    expect(collected.text("a") == "안녕하세요 😀!", "UTF-16 offsets across Korean and emoji: \(String(describing: collected.text("a")))")
    expect(collected.beatCount == 1, "one coalesced heartbeat")

    // Errors cross the boundary as thrown Swift errors.
    let tight = EngineConfig(
      lineWindow: 600, maxIngestFrames: 1, maxDrainBytes: 1024, maxSnapshotBytes: 1024,
      activityIntervalMs: 1000, maxListeners: 1)
    let small = try ClientCoreEngine(config: tight)
    do {
      _ = try small.ingestBatch(scope: scope, frames: [append("a", 0, "1"), append("a", 1, "2")])
      expect(false, "an oversized batch throws")
    } catch let error as ClientCoreError {
      expect(error == .BatchTooLarge(frames: 2, max: 1), "BatchTooLarge: \(error)")
    }

    // The engine is Sendable: drive it from a detached task while the bridge drains on its queue.
    let done = DispatchSemaphore(value: 0)
    Task.detached {
      do {
        _ = try engine.ingestBatch(scope: scope, frames: [append("a", 9, " 끝")])
      } catch {
        collected.fail(error)
      }
      done.signal()
    }
    expect(done.wait(timeout: .now() + 10) == .success, "the detached ingest finished")
    expect(drained.wait(timeout: .now() + 10) == .success, "the second wake drained")
    expect(collected.text("a") == "안녕하세요 😀! 끝", "appended from another task")

    let window = try engine.snapshotWindow(
      scope: scope, request: WindowRequest(sourceThread: nil, after: nil, byteBudget: 4096))
    expect(window.sources.first?.newestRunId == "r1", "window sources")
    if case let .text(snapshot)? = window.entries.first {
      expect(snapshot.text == "안녕하세요 😀! 끝", "window text")
    } else {
      expect(false, "window holds the text entry")
    }

    // One drainer per engine: a second change listener is refused; a heartbeat-only bridge is fine.
    let observer = GoatClientCoreBridge(
      engine: engine, onBatch: nil, onActivity: { collected.beat($0) }, onError: { collected.fail($0) })
    try observer.start()
    do {
      _ = try engine.subscribe(listener: observer)
      expect(false, "a second change listener is refused")
    } catch let error as ClientCoreError {
      expect(error == .ChangeListenerTaken, "ChangeListenerTaken: \(error)")
    }
    observer.close()

    bridge.close()
    let stats = try engine.stats()
    expect(!stats.changeListener && stats.activityListeners == 0, "close unsubscribes: \(stats)")

    // close() racing start() never leaves a closed bridge installed as the engine's change listener.
    for round in 0..<500 {
      let racer = GoatClientCoreBridge(
        engine: engine, onBatch: { _ in }, onActivity: { _ in }, onError: { collected.fail($0) })
      DispatchQueue.concurrentPerform(iterations: 2) { lane in
        if lane == 0 { try? racer.start() } else { racer.close() }
      }
      let after = try engine.stats()
      if after.changeListener || after.activityListeners != 0 {
        // start() won the race after close(): a later close() must still clean up.
        racer.close()
        let cleaned = try engine.stats()
        expect(!cleaned.changeListener && cleaned.activityListeners == 0, "round \(round): close after a lost race")
        expect(false, "round \(round): start() published a subscription after close()")
      }
    }
    // A closed bridge refuses a wake, so the engine re-arms it instead of losing it.
    expect((try? bridge.onChangesAvailable(signal: ChangeSignal(revision: 0, pendingChanges: 1))) == nil, "closed bridge throws")
    expect(collected.errorCount == 0, "no bridge errors")
    print("smoke: ok")
  }
}
