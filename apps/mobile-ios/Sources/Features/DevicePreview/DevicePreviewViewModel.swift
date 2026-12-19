import CoreGraphics
import Foundation
import ImageIO
import Observation

public enum DevicePreviewLoadState: Sendable, Equatable {
    case idle, loading, loaded
    case failed(String)
}

/// A system alert the screen shows (RN Dialog.alert).
public struct DevicePreviewAlert: Sendable, Equatable, Identifiable {
    public var id: String { title + "\n" + message }
    public let title: String
    public let message: String

    public init(title: String, message: String) {
        self.title = title
        self.message = message
    }
}

/// State and rules of the device live preview (RN DevicePreviewScreen, DeviceStreamWebView and
/// PhysicalIosDevicePreview). Input is accepted while the stream reports input connected and live access is not
/// view only; switching device or reloading drops the old stream and any input still queued for it.
@Observable
@MainActor
public final class DevicePreviewViewModel {
    public typealias Sleeper = @Sendable (UInt64) async throws -> Void

    /// DeviceStreamWebView.tsx: the viewer gets 15 s to start.
    public static let bootstrapTimeoutMs: UInt64 = 15_000
    public static let bootstrapTimeoutMessage = "Device viewer could not start. Reconnect to try again."
    public static let streamStoppedMessage = "Device viewer stopped. Reconnect to try again."
    public static let actionErrorMessage = "Could not send device action. Try again."

    public let threadId: String
    public let isRemoteThread: Bool
    private let client: any DevicePreviewClientProtocol
    private let nowProvider: @Sendable () -> UInt64
    private let sleeper: Sleeper

    public private(set) var loadState: DevicePreviewLoadState = .idle
    public private(set) var snapshot: DeviceServiceSnapshot?
    public private(set) var previews: [ThreadDevicePreview] = []
    public private(set) var selectedKey: String?
    public private(set) var liveAccessGate: DeviceLiveAccessGate = .open
    public private(set) var streamStatus: DeviceStreamStatus = .idle
    public private(set) var frame: DevicePreviewFrame?
    public private(set) var frameImage: CGImage?
    public private(set) var inputConnected = false
    /// Physical iOS: the last poll failed while a picture is shown.
    public private(set) var stalledMessage: String?
    public private(set) var actionError = false
    public private(set) var isShuttingDown = false
    public private(set) var pendingCommands: [DeviceInputCommand] = []
    public private(set) var deliveredCommandCount = 0
    /// Set when the thread has no device left; the screen closes itself (RN onClose).
    public private(set) var shouldClose = false
    public var controlsVisible = true
    public var alert: DevicePreviewAlert?

    private var streamGeneration: UInt64 = 0
    private var activeStreamKey: String?
    private var streamTask: Task<Void, Never>?
    private var bootstrapTask: Task<Void, Never>?
    private var drainTask: Task<Void, Never>?
    private var recoveredOnce = false
    private var unauthorizedRefreshed = false
    private var lastFrameSeq: UInt64?
    private var homeDetector = HomeDoubleTapDetector()
    /// Set by stop(); a load that answers afterwards opens nothing.
    private var isStopped = false
    /// Input tasks of streams that were stopped while a send was in flight.
    private var retiredDrains: [Task<Void, Never>] = []

    public init(
        threadId: String,
        isRemoteThread: Bool = false,
        client: any DevicePreviewClientProtocol,
        initialDeviceKey: String? = nil,
        nowProvider: @escaping @Sendable () -> UInt64 = { UInt64(Date().timeIntervalSince1970 * 1_000) },
        sleeper: @escaping Sleeper = { ms in try await Task.sleep(for: .milliseconds(Int64(clamping: ms))) }
    ) {
        self.threadId = threadId
        self.isRemoteThread = isRemoteThread
        self.client = client
        self.selectedKey = initialDeviceKey
        self.nowProvider = nowProvider
        self.sleeper = sleeper
    }

    // MARK: Derived state

    public var selectedPreview: ThreadDevicePreview? { ThreadDevicePreviews.selected(previews, key: selectedKey) }

    /// RN canControl: the stream takes input and live access is not view only.
    public var canControl: Bool { inputConnected && !liveAccessGate.viewOnly && !liveAccessGate.isBlocked }
    /// RN canManageDevice: off and view only both withhold control, and shutdown is not fenced by the host.
    public var canManageDevice: Bool { !liveAccessGate.isBlocked && !liveAccessGate.viewOnly }
    public var canShutDown: Bool { selectedPreview?.capabilities.canShutdown == true && canManageDevice && !isShuttingDown }

    /// Whether touches reach the stream. Full screen, the visible controls sit on a dim layer that takes the touch
    /// (RN Pressable over the stream); embedded, the controls are rows beside the stream (RN pointerEvents auto).
    public func acceptsStreamInput(isEmbedded: Bool) -> Bool {
        canControl && (isEmbedded || !controlsVisible)
    }

    /// The picture is drawn while streaming (or while a physical iPhone's kept picture waits for the next poll) and
    /// live access is not off. View only still shows it.
    public var displayedImage: CGImage? {
        guard !liveAccessGate.isBlocked else { return nil }
        if streamStatus.isStreaming { return frameImage }
        // The hub viewer covers its picture until it streams again (DeviceStreamWebView); a physical iPhone keeps it.
        if streamStatus == .connecting, selectedPreview?.capabilities.isPhysicalIos == true { return frameImage }
        return nil
    }

    // MARK: Loading and selection

    /// Loads the thread's devices and opens the selected one. A load that answers after stop() or after its task
    /// was cancelled changes nothing.
    public func load() async {
        isStopped = false
        loadState = .loading
        do {
            let loaded = try await client.loadSnapshot(threadId: threadId)
            let reading = await client.liveAccess()
            guard !Task.isCancelled, !isStopped else { return }
            snapshot = loaded
            previews = ThreadDevicePreviews.previews(snapshot: loaded, threadId: threadId)
            liveAccessGate = DeviceLiveAccessGate.gate(reading: reading, remoteThread: isRemoteThread)
            loadState = .loaded
            let target = ThreadDevicePreviews.selected(previews, key: selectedKey)
            selectedKey = target?.key
            if target == nil { shouldClose = true }
            if let target, !liveAccessGate.isBlocked {
                if target.key != activeStreamKey || streamStatus == .idle { restartStream(key: target.key) }
            } else {
                stopStream()
            }
        } catch {
            guard !Task.isCancelled, !isStopped else { return }
            loadState = .failed(Self.message(for: error))
        }
    }

    public func select(_ key: String) {
        guard key != selectedKey, previews.contains(where: { $0.key == key }) else { return }
        selectedKey = key
        if liveAccessGate.isBlocked { stopStream() } else { restartStream(key: key) }
    }

    /// RN "Reload stream" and the Reconnect / Retry buttons: a fresh stream for the selected device.
    public func reconnect() {
        guard let key = selectedPreview?.key, !liveAccessGate.isBlocked else { return }
        restartStream(key: key)
    }

    /// Stops the stream; the screen calls this when it goes away or the app leaves the foreground.
    public func stop() {
        isStopped = true
        stopStream()
    }

    /// The Retry on a stalled physical iPhone picture: poll again and keep the picture meanwhile.
    public func retryStalled() {
        guard let preview = selectedPreview, !liveAccessGate.isBlocked else { return }
        restartStream(key: preview.key, keepFrame: preview.capabilities.isPhysicalIos)
    }

    // MARK: Controls overlay

    public func toggleControls() { controlsVisible.toggle() }

    /// RN: the dim layer that hides the controls exists only while the device takes input.
    public func hideControls() {
        if inputConnected { controlsVisible = false }
    }

    public func showControls() { controlsVisible = true }

    // MARK: Stream events

    public func handle(_ event: DeviceStreamEvent) {
        switch event {
        case .status(.streaming), .status(.connecting):
            // DeviceStreamWebView clears its bootstrap timer on any status from the viewer.
            bootstrapTask?.cancel()
            bootstrapTask = nil
            if event == .status(.streaming) {
                recoveredOnce = false
                unauthorizedRefreshed = false
                streamStatus = .streaming
            } else {
                streamStatus = .connecting
            }
        case .status(.error(let message)):
            fail(message)
        case .status(.idle):
            break
        case .frame(let incoming):
            accept(incoming)
        case .inputConnected(let connected):
            setInputConnected(connected)
        case .retry:
            reconnect()
        case .unauthorized:
            // RN refreshes the hub access, which reopens the viewer; once per stream until it streams again.
            // A physical iPhone keeps its picture while it polls again.
            guard !unauthorizedRefreshed else { return }
            unauthorizedRefreshed = true
            if let key = activeStreamKey, let preview = previews.first(where: { $0.key == key }) {
                let recovered = recoveredOnce
                restartStream(key: key, keepFrame: preview.capabilities.isPhysicalIos)
                recoveredOnce = recovered
                unauthorizedRefreshed = true
            }
        case .stalled(let message):
            stalledMessage = message
            if message != nil { setInputConnected(false) }
        }
    }

    private func accept(_ incoming: DevicePreviewFrame) {
        guard !liveAccessGate.isBlocked else { return }
        if let last = lastFrameSeq, incoming.seq <= last { return }
        guard let image = Self.decodeImage(incoming.imageData) else { return }
        frame = incoming
        frameImage = image
        lastFrameSeq = incoming.seq
        stalledMessage = nil
        if streamStatus == .connecting { handle(.status(.streaming)) }
    }

    private func setInputConnected(_ connected: Bool) {
        inputConnected = connected
        if !connected {
            controlsVisible = true
            pendingCommands.removeAll()
        }
    }

    // MARK: Input

    /// One finger gesture on the viewport. The hub stream takes taps and swipes; a physical iPhone takes taps.
    @discardableResult
    public func perform(gestureFrom start: CGPoint, to end: CGPoint, durationSeconds: Double, in container: CGSize) -> Bool {
        guard let preview = selectedPreview,
              let command = DevicePreviewGeometry.command(
                  start: start, end: end, durationSeconds: durationSeconds, container: container, media: frame?.size,
                  allowsSwipe: preview.capabilities.supportsHubWebView
              )
        else { return false }
        return enqueue(command)
    }

    /// Home on the control bar; Back, App switcher and Rotate from the options menu (each only where RN shows it).
    @discardableResult
    public func press(_ button: DeviceHardwareButton) -> Bool {
        guard let capabilities = selectedPreview?.capabilities else { return false }
        switch button {
        case .back where !capabilities.canBack, .rotate where !capabilities.canRotate:
            return false
        default:
            break
        }
        guard canControl else { return false }
        let resolved = capabilities.isPhysicalIos ? button : homeDetector.resolve(button, nowMs: nowProvider())
        return enqueue(.button(resolved))
    }

    private func enqueue(_ command: DeviceInputCommand) -> Bool {
        guard canControl, streamStatus.isStreaming, activeStreamKey != nil else { return false }
        pendingCommands.append(command)
        if drainTask == nil { startDrain() }
        return true
    }

    private func startDrain() {
        let generation = streamGeneration
        let client = client
        drainTask = Task { [weak self] in
            while let self, !Task.isCancelled, self.streamGeneration == generation, !self.pendingCommands.isEmpty {
                guard self.canControl, let key = self.activeStreamKey else {
                    self.pendingCommands.removeAll()
                    break
                }
                let command = self.pendingCommands.removeFirst()
                do {
                    try await client.send(command, deviceKey: key)
                    guard self.streamGeneration == generation else { break }
                    self.deliveredCommandCount += 1
                    self.actionError = false
                } catch {
                    guard self.streamGeneration == generation else { break }
                    self.actionError = true
                    self.pendingCommands.removeAll()
                    if case .unauthorized? = error as? DevicePreviewError { self.handle(.unauthorized) }
                }
            }
            if let self, self.streamGeneration == generation { self.drainTask = nil }
        }
    }

    // MARK: Device management (options menu)

    public func shutDownDevice() async {
        guard canShutDown, let key = selectedPreview?.key else { return }
        isShuttingDown = true
        do {
            try await client.shutdown(deviceKey: key)
        } catch {
            isShuttingDown = false
            alert = DevicePreviewAlert(title: "Could not shut down device", message: Self.message(for: error))
            return
        }
        isShuttingDown = false
        // RN: the host drops the session, and the screen moves on or closes when the thread has no device left.
        await load()
    }

    public func retry(host: DeviceHostRecord) async {
        do {
            try await client.retryHost(hostId: host.id)
        } catch {
            alert = DevicePreviewAlert(title: "Retry \(host.label)", message: Self.message(for: error))
            return
        }
        await load()
    }

    public func checkToolVersions() async {
        do {
            try await client.inspectTools()
        } catch {
            alert = DevicePreviewAlert(title: "Check device tool versions", message: Self.message(for: error))
            return
        }
        await load()
    }

    public func showToolVersions() {
        alert = DevicePreviewAlert(
            title: "Device tool versions",
            message: DeviceToolVersionText.dialogMessage(snapshot: snapshot, hostId: selectedPreview?.session.hostId)
        )
    }

    // MARK: Stream lifecycle

    private func restartStream(key: String, keepFrame: Bool = false) {
        stopStream(keepFrame: keepFrame)
        recoveredOnce = false
        unauthorizedRefreshed = false
        openStream(key: key)
    }

    /// Waits for input tasks of stopped streams whose send was in flight (tests).
    func waitForRetiredInput() async {
        let retired = retiredDrains
        retiredDrains.removeAll()
        for task in retired { await task.value }
    }

    private func stopStream(keepFrame: Bool = false) {
        streamGeneration &+= 1
        streamTask?.cancel()
        streamTask = nil
        bootstrapTask?.cancel()
        bootstrapTask = nil
        if let drainTask {
            drainTask.cancel()
            retiredDrains.append(drainTask)
        }
        drainTask = nil
        pendingCommands.removeAll()
        activeStreamKey = nil
        streamStatus = .idle
        setInputConnected(false)
        stalledMessage = nil
        actionError = false
        lastFrameSeq = nil
        homeDetector = HomeDoubleTapDetector()
        if !keepFrame { clearFrame() }
    }

    private func openStream(key: String) {
        streamGeneration &+= 1
        let generation = streamGeneration
        activeStreamKey = key
        streamStatus = .connecting
        // The physical iOS poll never gives up (it backs off and keeps polling), so only the hub viewer is timed.
        if previews.first(where: { $0.key == key })?.capabilities.isPhysicalIos != true {
            armBootstrapTimeout(generation: generation)
        }
        let client = client
        streamTask = Task { [weak self] in
            do {
                let stream = try await client.openStream(deviceKey: key)
                for await event in stream {
                    guard let self, self.streamGeneration == generation else { return }
                    self.handle(event)
                }
                guard let self, self.streamGeneration == generation, !Task.isCancelled else { return }
                self.streamEnded()
            } catch {
                guard let self, self.streamGeneration == generation, !Task.isCancelled else { return }
                self.fail(Self.message(for: error))
            }
        }
    }

    private func armBootstrapTimeout(generation: UInt64) {
        bootstrapTask?.cancel()
        let sleeper = sleeper
        bootstrapTask = Task { [weak self] in
            do { try await sleeper(Self.bootstrapTimeoutMs) } catch { return }
            guard let self, !Task.isCancelled, self.streamGeneration == generation, self.streamStatus == .connecting
            else { return }
            self.fail(Self.bootstrapTimeoutMessage)
        }
    }

    /// DeviceStreamWebView onRecoverProcess: the viewer stopped; reopen once, then report it.
    private func streamEnded() {
        setInputConnected(false)
        if !recoveredOnce, let key = activeStreamKey {
            stopStream()
            recoveredOnce = true
            openStream(key: key)
        } else {
            fail(Self.streamStoppedMessage)
        }
    }

    private func fail(_ message: String) {
        let key = activeStreamKey
        stopStream()
        activeStreamKey = key
        streamStatus = .error(message)
    }

    private func clearFrame() {
        frame = nil
        frameImage = nil
    }

    // MARK: Helpers

    static func decodeImage(_ data: Data) -> CGImage? {
        guard let source = CGImageSourceCreateWithData(data as CFData, nil) else { return nil }
        return CGImageSourceCreateImageAtIndex(source, 0, nil)
    }

    static func message(for error: any Error) -> String {
        if let localized = error as? any LocalizedError, let description = localized.errorDescription { return description }
        return error.localizedDescription
    }
}
