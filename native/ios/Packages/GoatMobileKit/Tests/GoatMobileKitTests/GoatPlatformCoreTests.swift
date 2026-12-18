import Foundation
import Security
import Testing
@testable import GoatPlatformCore

private final class RecordingBackgroundTasks: BackgroundTaskRunner, @unchecked Sendable {
  private let lock = NSLock()
  private var nextId = 1
  private var expirations: [Int: @Sendable () -> Void] = [:]
  var begunNames: [String] = []
  var endedIds: [Int] = []

  func begin(name: String, expiration: @escaping @Sendable () -> Void) -> Int? {
    lock.lock()
    defer { lock.unlock() }
    let id = nextId
    nextId += 1
    begunNames.append(name)
    expirations[id] = expiration
    return id
  }

  func end(_ task: Int) {
    lock.lock()
    defer { lock.unlock() }
    endedIds.append(task)
    expirations.removeValue(forKey: task)
  }

  func expire(_ id: Int) {
    lock.lock()
    let handler = expirations[id]
    lock.unlock()
    handler?()
  }
}

private final class RecordingParticipant: SuspensionParticipant, @unchecked Sendable {
  private let lock = NSLock()
  var events: [String] = []
  var quiescent = true

  var isQuiescent: Bool {
    lock.lock()
    defer { lock.unlock() }
    return quiescent
  }

  func willResignActive() { record("willResignActive") }
  func didEnterBackground() { record("didEnterBackground") }
  func backgroundTimeExpiring() { record("backgroundTimeExpiring") }
  func willEnterForeground() { record("willEnterForeground") }
  func didBecomeActive() { record("didBecomeActive") }

  private func record(_ event: String) {
    lock.lock()
    events.append(event)
    lock.unlock()
  }
}

private final class InMemoryKeychainClient: LegacySecureStoreKeychainClient, @unchecked Sendable {
  struct Slot: Hashable {
    let service: String
    let account: Data
    let generic: Data?
    let accessGroup: String?
  }

  private let lock = NSLock()
  var storage: [Slot: Data] = [:]
  var forcedStatus: OSStatus?
  var queriedEntries: [(service: String, accountIsData: Bool, genericIsData: Bool, accessGroup: String?)] = []

  func copyMatching(_ query: [String: Any]) -> (status: OSStatus, result: AnyObject?) {
    lock.lock()
    defer { lock.unlock() }
    let service = query[kSecAttrService as String] as? String ?? ""
    let accountData = query[kSecAttrAccount as String] as? Data
    let genericData = query[kSecAttrGeneric as String] as? Data
    let accessGroup = query[kSecAttrAccessGroup as String] as? String
    queriedEntries.append((service, accountData != nil, genericData != nil, accessGroup))

    if let forcedStatus {
      return (forcedStatus, nil)
    }
    guard let accountData else { return (errSecItemNotFound, nil) }
    let slot = Slot(service: service, account: accountData, generic: genericData, accessGroup: accessGroup)
    if let data = storage[slot] {
      return (errSecSuccess, data as NSData)
    }
    return (errSecItemNotFound, nil)
  }

  func delete(_ query: [String: Any]) -> OSStatus {
    lock.lock()
    defer { lock.unlock() }
    if let forcedStatus {
      return forcedStatus
    }
    let service = query[kSecAttrService as String] as? String ?? ""
    guard let accountData = query[kSecAttrAccount as String] as? Data else { return errSecItemNotFound }
    let genericData = query[kSecAttrGeneric as String] as? Data
    let accessGroup = query[kSecAttrAccessGroup as String] as? String
    let slot = Slot(service: service, account: accountData, generic: genericData, accessGroup: accessGroup)
    if storage.removeValue(forKey: slot) != nil {
      return errSecSuccess
    }
    return errSecItemNotFound
  }
}

private final class LockedFlag: @unchecked Sendable {
  private let lock = NSLock()
  private var value: Bool

  init(_ initial: Bool) { self.value = initial }

  func get() -> Bool {
    lock.lock()
    defer { lock.unlock() }
    return value
  }

  func set(_ next: Bool) {
    lock.lock()
    value = next
    lock.unlock()
  }
}

private final class LockedCounter: @unchecked Sendable {
  private let lock = NSLock()
  private var count = 0

  func increment() {
    lock.lock()
    count += 1
    lock.unlock()
  }

  func value() -> Int {
    lock.lock()
    defer { lock.unlock() }
    return count
  }
}

@Suite("GoatPlatformCore")
struct GoatPlatformCoreTests {
  @Test("GoatSuspensionDriver drives full 0xdead10cc lifecycle and ends tasks when quiescent")
  func suspensionDriverLifecycle() async {
    let lifecycleQueue = DispatchQueue(label: "test.suspension.lifecycle")
    let endQueue = DispatchQueue(label: "test.suspension.end")
    let suspension = NativeSuspension(queue: lifecycleQueue, endQueue: endQueue)
    let tasks = RecordingBackgroundTasks()
    let participant = RecordingParticipant()
    let driver = GoatSuspensionDriver(
      suspension: suspension,
      tasks: tasks,
      graceQueue: endQueue,
      quiesceQueue: DispatchQueue(label: "test.suspension.quiesce"),
      graceDuration: 30,
      marksMs: [60_000]
    )

    driver.handleDidFinishLaunching(inBackground: false)
    #expect(suspension.register(participant))

    driver.handleWillResignActive()
    driver.handleDidEnterBackground()
    driver.handleWillEnterForeground()
    driver.handleDidBecomeActive()

    await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
      suspension.afterQueuedCalls {
        endQueue.async {
          continuation.resume()
        }
      }
    }

    #expect(participant.events == [
      "willResignActive",
      "didEnterBackground",
      "willEnterForeground",
      "didBecomeActive",
    ])
    #expect(tasks.begunNames == ["GOAT connection grace", "GOAT cache close"])
    #expect(Set(tasks.endedIds) == Set([1, 2]))
    driver.stop()
  }

  @Test("GoatSuspensionDriver forwards background launch and grace expiration to NativeSuspension")
  func suspensionDriverBackgroundLaunchAndExpiration() async {
    let lifecycleQueue = DispatchQueue(label: "test.suspension.bg.lifecycle")
    let endQueue = DispatchQueue(label: "test.suspension.bg.end")
    let suspension = NativeSuspension(queue: lifecycleQueue, endQueue: endQueue)
    let tasks = RecordingBackgroundTasks()
    let participant = RecordingParticipant()
    participant.quiescent = false
    let driver = GoatSuspensionDriver(
      suspension: suspension,
      tasks: tasks,
      graceQueue: endQueue,
      graceDuration: 30,
      marksMs: []
    )

    driver.handleDidFinishLaunching(inBackground: true)
    suspension.register(participant)
    #expect(participant.events == ["didEnterBackground"])

    driver.handleWillResignActive()
    tasks.expire(1)

    await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
      suspension.afterQueuedCalls {
        endQueue.async {
          continuation.resume()
        }
      }
    }

    #expect(participant.events.contains("backgroundTimeExpiring"))
    #expect(tasks.endedIds.contains(1))
    driver.stop()
  }

  @Test("LegacyExpoSecureStoreReader probes app:no-auth then app with Data account+generic matching expo-secure-store@58.0.2")
  func legacySecureStoreSearchOrderAndAccessibility() throws {
    let client = InMemoryKeychainClient()
    let group = "U9ATA49N28.si.goat.goat2.mobile"
    let keyData = Data("goat.pen.machines".utf8)
    // Unrelated entry missing kSecAttrGeneric must NOT match or be deleted.
    let unrelatedSlot = InMemoryKeychainClient.Slot(
      service: "app:no-auth",
      account: keyData,
      generic: nil,
      accessGroup: group
    )
    client.storage[unrelatedSlot] = Data("unrelated".utf8)
    client.storage[.init(service: "app", account: keyData, generic: keyData, accessGroup: group)] =
      Data("[\"node-1\"]".utf8)

    let reader = LegacyExpoSecureStoreReader(accessGroup: group, client: client)
    let value = try reader.readString(forKey: "goat.pen.machines")
    #expect(value == "[\"node-1\"]")
    #expect(client.queriedEntries.map(\.service) == ["app:no-auth", "app"])
    #expect(client.queriedEntries.allSatisfy { $0.accountIsData && $0.genericIsData && $0.accessGroup == group })

    #expect(LegacyExpoSecureStoreReader.expectedAccessibility(for: "goat.mobile.display.key.v1") == .whenUnlockedThisDeviceOnly)
    #expect(LegacyExpoSecureStoreReader.expectedAccessibility(for: "goat.voice.environment-grant.v1") == .whenUnlockedThisDeviceOnly)
    #expect(LegacyExpoSecureStoreReader.expectedAccessibility(for: "goat.pen.machines") == .whenUnlocked)

    let deleted = try reader.delete(forKey: "goat.pen.machines")
    #expect(deleted == true)
    #expect(try reader.readString(forKey: "goat.pen.machines") == nil)
    // Verify the unrelated generic-less Keychain entry was untouched.
    #expect(client.storage[unrelatedSlot] == Data("unrelated".utf8))
  }

  @Test("LegacyExpoSecureStoreReader surfaces errSecInteractionNotAllowed as protectedDataUnavailable")
  func legacySecureStoreLockedError() {
    let client = InMemoryKeychainClient()
    client.forcedStatus = errSecInteractionNotAllowed
    let reader = LegacyExpoSecureStoreReader(client: client)
    #expect(throws: LegacySecureStoreError.protectedDataUnavailable) {
      _ = try reader.readString(forKey: "goat.secret.home-token.v1")
    }
  }

  @Test("ProtectedDataGate queues waiters while locked and flushes once available")
  func protectedDataGateDefersUntilUnlocked() async {
    let unlocked = LockedFlag(false)
    let deliveryQueue = DispatchQueue(label: "test.protected-data")
    let gate = ProtectedDataGate(isAvailable: { unlocked.get() }, deliveryQueue: deliveryQueue)
    let counter = LockedCounter()

    gate.whenProtectedDataAvailable { counter.increment() }
    gate.whenProtectedDataAvailable { counter.increment() }
    #expect(counter.value() == 0)

    unlocked.set(true)
    gate.notifyProtectedDataAvailable()
    await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
      deliveryQueue.async { continuation.resume() }
    }
    #expect(counter.value() == 2)

    gate.whenProtectedDataAvailable { counter.increment() }
    #expect(counter.value() == 3)
  }

  @Test("PenTailnet identifies Tailscale CGNAT and IPv6 ULA ranges")
  func penTailnetMatching() {
    #expect(PenTailnet.isTailnetAddress([100, 64, 0, 1]))
    #expect(PenTailnet.isTailnetAddress([0xfd, 0x7a, 0x11, 0x5c, 0xa1, 0xe0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1]))
    #expect(!PenTailnet.isTailnetAddress([192, 168, 1, 10]))
  }
}
