import Foundation

// Keep only replay history for intentional surface recreation (font/theme changes).
final class TerminalOutputBuffer: @unchecked Sendable {
  private final class WeakBox {
    weak var value: TerminalOutputBuffer?
    init(_ value: TerminalOutputBuffer) { self.value = value }
  }

  private static let registryLock = NSLock()
  nonisolated(unsafe) private static var activeBuffers: [WeakBox] = []

  private let lock = NSLock()
  private var storage = Data()
  private var retainedStart = 0
  private let limit = 512 * 1024

  init() {
    Self.registryLock.withLock {
      Self.activeBuffers.removeAll { $0.value == nil }
      Self.activeBuffers.append(WeakBox(self))
    }
  }

  var data: Data {
    lock.withLock {
      storage.subdata(in: retainedStart..<storage.count)
    }
  }

  func write(_ incoming: Data, reset: Bool) {
    lock.withLock {
      if reset || incoming.count >= limit {
        storage = incoming.subdata(in: max(0, incoming.count - limit)..<incoming.count)
        retainedStart = 0
      } else {
        storage.append(incoming)
        retainedStart = max(retainedStart, storage.count - limit)
      }
      while retainedStart < storage.count && storage[retainedStart] & 0xC0 == 0x80 {
        retainedStart += 1
      }
      // Compact once per history window, rather than copying 512 KiB on every append.
      if retainedStart >= limit {
        storage = storage.subdata(in: retainedStart..<storage.count)
        retainedStart = 0
      }
    }
  }

  func trimMemory() {
    lock.withLock {
      storage.removeAll(keepingCapacity: false)
      retainedStart = 0
    }
  }

  static func trimAllForMemoryWarning() {
    let buffers: [TerminalOutputBuffer] = registryLock.withLock {
      activeBuffers.removeAll { $0.value == nil }
      return activeBuffers.compactMap(\.value)
    }
    for buffer in buffers {
      buffer.trimMemory()
    }
  }
}
