import Foundation

/// Capability seam allowing `WorkspaceViewModel` and `GoatAppDestinations` to resolve
/// live `ThreadBrowserPreview` and `ThreadDevicePreview` clients without synchronously
/// constructing `LiveGoatCoreClient` or touching SQLite/Keychain pre-cutover.
public protocol GoatCoreLivePreviewProviding: Sendable {
    func makeLiveSurfaceClients() -> LiveSurfaceClients
}

/// Canonical WebSocket / Pen HTTP live-preview RPC seam conformed by `LiveGoatCoreClient`,
/// `CutoverGatedGoatCoreClient`, and `DeferredLiveGoatCoreClient`.
public protocol GoatCoreLivePreviewCalling: Sendable {
    // MARK: - Browser & Desktop Live View

    func liveViewCapabilities(environmentID: String?) async throws -> RemoteBrowserCapabilities
    func liveViewAccess(environmentID: String?, surface: RemoteBrowserSurface) async throws -> RemoteBrowserLiveAccess
    func liveViewSessionStates(environmentID: String?) -> AsyncStream<RemoteBrowserSessionState>
    func liveViewListBrowserTabs(environmentID: String?, threadID: String) async throws -> [RemoteBrowserTab]
    func liveViewBrowserTabUpdates(environmentID: String?, threadID: String) -> AsyncStream<[RemoteBrowserTab]>
    func liveViewSubscribePreviewFrames(
        environmentID: String?,
        surface: RemoteBrowserSurface,
        threadID: String,
        tabID: String?,
        maxFps: Int?
    ) -> AsyncStream<RemoteBrowserFrameEvent>
    func liveViewControlUpdates(
        environmentID: String?,
        surface: RemoteBrowserSurface,
        threadID: String,
        tabID: String?
    ) -> AsyncStream<RemoteBrowserControlState?>
    func liveViewTakeControl(
        environmentID: String?,
        surface: RemoteBrowserSurface,
        threadID: String,
        tabID: String?
    ) async throws -> RemoteBrowserControlState?
    func liveViewReleaseControl(
        environmentID: String?,
        surface: RemoteBrowserSurface,
        threadID: String,
        tabID: String?
    ) async throws -> RemoteBrowserControlState?
    @discardableResult
    func liveViewSendInput(
        environmentID: String?,
        surface: RemoteBrowserSurface,
        threadID: String,
        tabID: String?,
        event: RemoteBrowserInputEvent,
        session: UInt64?
    ) async throws -> UInt64
    func liveViewNavigate(
        environmentID: String?,
        threadID: String,
        tabID: String?,
        url: String
    ) async throws -> RemoteBrowserControlState?
    func liveViewStopComputerUse(
        environmentID: String?,
        surface: RemoteBrowserSurface,
        reason: String
    ) async throws
    func liveViewStopComputerUse(
        environmentID: String?,
        surface: RemoteBrowserSurface,
        threadID: String?,
        reason: String
    ) async throws

    // MARK: - Device Preview

    func devicePreviewLoadSnapshot(environmentID: String?, threadID: String) async throws -> DeviceServiceSnapshot
    func devicePreviewLiveAccess(environmentID: String?) async -> DeviceLiveAccessReading
    func devicePreviewOpenStream(environmentID: String?, deviceKey: String) async throws -> AsyncStream<DeviceStreamEvent>
    func devicePreviewSend(environmentID: String?, command: DeviceInputCommand, deviceKey: String) async throws
    func devicePreviewShutdown(environmentID: String?, deviceKey: String) async throws
    func devicePreviewRetryHost(environmentID: String?, hostID: String) async throws
    func devicePreviewInspectTools(environmentID: String?) async throws
}

// MARK: - Live Feature Adapters (Environment-Scopable)

protocol EnvironmentScopingRemoteBrowserService: RemoteBrowserServiceProtocol {
    func scoped(to environmentID: String) -> any RemoteBrowserServiceProtocol
}

protocol EnvironmentScopingDevicePreviewClient: DevicePreviewClientProtocol {
    func scoped(to environmentID: String) -> any DevicePreviewClientProtocol
}

/// Live `RemoteBrowserServiceProtocol` adapter delegating every frame, tab, control, input,
/// navigation, and emergency-stop call through `GoatCoreLivePreviewCalling` (cutover-gated).
public final class LiveRemoteBrowserService: EnvironmentScopingRemoteBrowserService, @unchecked Sendable {
    let client: any GoatCoreLivePreviewCalling
    let environmentID: String?

    public init(client: any GoatCoreLivePreviewCalling, environmentID: String? = nil) {
        self.client = client
        let trimmed = environmentID?.trimmingCharacters(in: .whitespacesAndNewlines)
        self.environmentID = (trimmed?.isEmpty == false) ? trimmed : nil
    }

    func scoped(to environmentID: String) -> any RemoteBrowserServiceProtocol {
        let trimmed = environmentID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, trimmed != self.environmentID else { return self }
        return LiveRemoteBrowserService(client: client, environmentID: trimmed)
    }

    public func sessionStates() -> AsyncStream<RemoteBrowserSessionState> {
        client.liveViewSessionStates(environmentID: environmentID)
    }

    public func capabilities() async throws -> RemoteBrowserCapabilities {
        try await client.liveViewCapabilities(environmentID: environmentID)
    }

    public func liveAccess(surface: RemoteBrowserSurface) async throws -> RemoteBrowserLiveAccess {
        try await client.liveViewAccess(environmentID: environmentID, surface: surface)
    }

    public func listTabs(threadId: String) async throws -> [RemoteBrowserTab] {
        try await client.liveViewListBrowserTabs(environmentID: environmentID, threadID: threadId)
    }

    public func tabUpdates(threadId: String) -> AsyncStream<[RemoteBrowserTab]> {
        client.liveViewBrowserTabUpdates(environmentID: environmentID, threadID: threadId)
    }

    public func frames(
        surface: RemoteBrowserSurface,
        threadId: String,
        tabId: String?
    ) -> AsyncStream<RemoteBrowserFrameEvent> {
        client.liveViewSubscribePreviewFrames(
            environmentID: environmentID,
            surface: surface,
            threadID: threadId,
            tabID: tabId,
            maxFps: nil
        )
    }

    /// Above 10 pictures a second a host may follow the page's own screencast, which can bring WebP.
    public func fullViewFrames(surface: RemoteBrowserSurface, threadId: String, tabId: String?) -> AsyncStream<RemoteBrowserFrameEvent> {
        client.liveViewSubscribePreviewFrames(
            environmentID: environmentID, surface: surface, threadID: threadId, tabID: tabId, maxFps: surface == .browser ? 60 : nil
        )
    }

    public func controlUpdates(
        surface: RemoteBrowserSurface,
        threadId: String,
        tabId: String?
    ) -> AsyncStream<RemoteBrowserControlState?> {
        client.liveViewControlUpdates(
            environmentID: environmentID,
            surface: surface,
            threadID: threadId,
            tabID: tabId
        )
    }

    public func takeControl(
        surface: RemoteBrowserSurface,
        threadId: String,
        tabId: String?
    ) async throws -> RemoteBrowserControlState? {
        try await client.liveViewTakeControl(
            environmentID: environmentID,
            surface: surface,
            threadID: threadId,
            tabID: tabId
        )
    }

    public func releaseControl(
        surface: RemoteBrowserSurface,
        threadId: String,
        tabId: String?
    ) async throws -> RemoteBrowserControlState? {
        try await client.liveViewReleaseControl(
            environmentID: environmentID,
            surface: surface,
            threadID: threadId,
            tabID: tabId
        )
    }

    @discardableResult
    public func sendInput(
        surface: RemoteBrowserSurface,
        threadId: String,
        tabId: String?,
        event: RemoteBrowserInputEvent,
        session: UInt64?
    ) async throws -> UInt64 {
        try await client.liveViewSendInput(
            environmentID: environmentID,
            surface: surface,
            threadID: threadId,
            tabID: tabId,
            event: event,
            session: session
        )
    }

    public func navigate(
        threadId: String,
        tabId: String?,
        url: String
    ) async throws -> RemoteBrowserControlState? {
        try await client.liveViewNavigate(
            environmentID: environmentID,
            threadID: threadId,
            tabID: tabId,
            url: url
        )
    }

    public func stopBrowserControl(surface: RemoteBrowserSurface, reason: String) async throws {
        try await client.liveViewStopComputerUse(
            environmentID: environmentID,
            surface: surface,
            threadID: nil,
            reason: reason
        )
    }

    public func stopBrowserControl(surface: RemoteBrowserSurface, threadId: String, reason: String) async throws {
        try await client.liveViewStopComputerUse(
            environmentID: environmentID,
            surface: surface,
            threadID: threadId,
            reason: reason
        )
    }
}

/// Live `DevicePreviewClientProtocol` adapter delegating device listing, live-access reading,
/// frame polling, input commands, shutdown, host retry, and tool inspection through `GoatCoreLivePreviewCalling`.
public final class LiveDevicePreviewClient: EnvironmentScopingDevicePreviewClient, @unchecked Sendable {
    private let client: any GoatCoreLivePreviewCalling
    private let environmentID: String?

    public init(client: any GoatCoreLivePreviewCalling, environmentID: String? = nil) {
        self.client = client
        let trimmed = environmentID?.trimmingCharacters(in: .whitespacesAndNewlines)
        self.environmentID = (trimmed?.isEmpty == false) ? trimmed : nil
    }

    func scoped(to environmentID: String) -> any DevicePreviewClientProtocol {
        let trimmed = environmentID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, trimmed != self.environmentID else { return self }
        return LiveDevicePreviewClient(client: client, environmentID: trimmed)
    }

    public func loadSnapshot(threadId: String) async throws -> DeviceServiceSnapshot {
        try await client.devicePreviewLoadSnapshot(environmentID: environmentID, threadID: threadId)
    }

    public func liveAccess() async -> DeviceLiveAccessReading {
        await client.devicePreviewLiveAccess(environmentID: environmentID)
    }

    public func openStream(deviceKey: String) async throws -> AsyncStream<DeviceStreamEvent> {
        try await client.devicePreviewOpenStream(environmentID: environmentID, deviceKey: deviceKey)
    }

    public func send(_ command: DeviceInputCommand, deviceKey: String) async throws {
        try await client.devicePreviewSend(environmentID: environmentID, command: command, deviceKey: deviceKey)
    }

    public func shutdown(deviceKey: String) async throws {
        try await client.devicePreviewShutdown(environmentID: environmentID, deviceKey: deviceKey)
    }

    public func canRemoveDevices() async -> Bool {
        await live?.devicePreviewCanRemove(environmentID: environmentID) ?? false
    }

    public func removeFromThread(threadId: String, deviceKey: String) async throws {
        guard let live = await live else { throw DevicePreviewError.unsupported }
        try await live.devicePreviewRemove(environmentID: environmentID, threadID: threadId, deviceKey: deviceKey)
    }

    private var live: LiveGoatCoreClient? {
        get async {
            guard let core = client as? any GoatCoreClientProtocol else { return nil }
            return await LiveGoatCoreClient.resolveLiveClient(from: core)
        }
    }

    public func retryHost(hostId: String) async throws {
        try await client.devicePreviewRetryHost(environmentID: environmentID, hostID: hostId)
    }

    public func inspectTools() async throws {
        try await client.devicePreviewInspectTools(environmentID: environmentID)
    }
}

// MARK: - CutoverGatedGoatCoreClient Forwarding (Zero Pre-Cutover Side Effects)

extension CutoverGatedGoatCoreClient: GoatCoreLivePreviewProviding, GoatCoreLivePreviewCalling {
    public func makeLiveSurfaceClients() -> LiveSurfaceClients {
        // Pure type check on `underlying` — NEVER resolves `DeferredLiveGoatCoreClient` pre-cutover.
        guard underlying is any GoatCoreLivePreviewProviding else { return LiveSurfaceClients() }
        return LiveSurfaceClients(
            device: LiveDevicePreviewClient(client: self),
            browser: LiveRemoteBrowserService(client: self)
        )
    }

    private func requireLivePreviewUnderlying(operation: String) async throws -> any GoatCoreLivePreviewCalling {
        try await ensureCutoverAllowed(operation: operation)
        guard let caller = underlying as? any GoatCoreLivePreviewCalling else {
            throw GoatCoreError.coreBindingNotAttached(operation: operation)
        }
        return caller
    }

    public func liveViewCapabilities(environmentID: String?) async throws -> RemoteBrowserCapabilities {
        try await requireLivePreviewUnderlying(operation: "loading live view capabilities")
            .liveViewCapabilities(environmentID: environmentID)
    }

    public func liveViewAccess(environmentID: String?, surface: RemoteBrowserSurface) async throws -> RemoteBrowserLiveAccess {
        try await requireLivePreviewUnderlying(operation: "loading live view access")
            .liveViewAccess(environmentID: environmentID, surface: surface)
    }

    public func liveViewSessionStates(environmentID: String?) -> AsyncStream<RemoteBrowserSessionState> {
        AsyncStream(bufferingPolicy: .bufferingNewest(8)) { continuation in
            let task = Task { [weak self] in
                guard let self,
                      let caller = try? await self.requireLivePreviewUnderlying(operation: "subscribing to live view session") else {
                    continuation.finish()
                    return
                }
                for await state in caller.liveViewSessionStates(environmentID: environmentID) {
                    if Task.isCancelled { break }
                    continuation.yield(state)
                }
                continuation.finish()
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }

    public func liveViewListBrowserTabs(environmentID: String?, threadID: String) async throws -> [RemoteBrowserTab] {
        try await requireLivePreviewUnderlying(operation: "listing browser tabs")
            .liveViewListBrowserTabs(environmentID: environmentID, threadID: threadID)
    }

    public func liveViewBrowserTabUpdates(environmentID: String?, threadID: String) -> AsyncStream<[RemoteBrowserTab]> {
        AsyncStream(bufferingPolicy: .bufferingNewest(16)) { continuation in
            let task = Task { [weak self] in
                guard let self,
                      let caller = try? await self.requireLivePreviewUnderlying(operation: "subscribing to browser tabs") else {
                    continuation.finish()
                    return
                }
                for await tabs in caller.liveViewBrowserTabUpdates(environmentID: environmentID, threadID: threadID) {
                    if Task.isCancelled { break }
                    continuation.yield(tabs)
                }
                continuation.finish()
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }

    public func liveViewSubscribePreviewFrames(
        environmentID: String?,
        surface: RemoteBrowserSurface,
        threadID: String,
        tabID: String?,
        maxFps: Int?
    ) -> AsyncStream<RemoteBrowserFrameEvent> {
        AsyncStream(bufferingPolicy: .bufferingNewest(maxFps == nil ? 8 : 1)) { continuation in
            let task = Task { [weak self] in
                guard let self,
                      let caller = try? await self.requireLivePreviewUnderlying(operation: "subscribing to live preview frames") else {
                    continuation.yield(.unavailable(reason: "disconnected"))
                    continuation.finish()
                    return
                }
                for await event in caller.liveViewSubscribePreviewFrames(
                    environmentID: environmentID,
                    surface: surface,
                    threadID: threadID,
                    tabID: tabID,
                    maxFps: maxFps
                ) {
                    if Task.isCancelled { break }
                    continuation.yield(event)
                }
                continuation.finish()
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }

    public func liveViewControlUpdates(
        environmentID: String?,
        surface: RemoteBrowserSurface,
        threadID: String,
        tabID: String?
    ) -> AsyncStream<RemoteBrowserControlState?> {
        AsyncStream(bufferingPolicy: .bufferingNewest(16)) { continuation in
            let task = Task { [weak self] in
                guard let self,
                      let caller = try? await self.requireLivePreviewUnderlying(operation: "subscribing to live view control") else {
                    continuation.finish()
                    return
                }
                for await state in caller.liveViewControlUpdates(
                    environmentID: environmentID,
                    surface: surface,
                    threadID: threadID,
                    tabID: tabID
                ) {
                    if Task.isCancelled { break }
                    continuation.yield(state)
                }
                continuation.finish()
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }

    public func liveViewTakeControl(
        environmentID: String?,
        surface: RemoteBrowserSurface,
        threadID: String,
        tabID: String?
    ) async throws -> RemoteBrowserControlState? {
        try await requireLivePreviewUnderlying(operation: "taking live view control")
            .liveViewTakeControl(environmentID: environmentID, surface: surface, threadID: threadID, tabID: tabID)
    }

    public func liveViewReleaseControl(
        environmentID: String?,
        surface: RemoteBrowserSurface,
        threadID: String,
        tabID: String?
    ) async throws -> RemoteBrowserControlState? {
        try await requireLivePreviewUnderlying(operation: "releasing live view control")
            .liveViewReleaseControl(environmentID: environmentID, surface: surface, threadID: threadID, tabID: tabID)
    }

    @discardableResult
    public func liveViewSendInput(
        environmentID: String?,
        surface: RemoteBrowserSurface,
        threadID: String,
        tabID: String?,
        event: RemoteBrowserInputEvent,
        session: UInt64?
    ) async throws -> UInt64 {
        try await requireLivePreviewUnderlying(operation: "sending live view input")
            .liveViewSendInput(
                environmentID: environmentID,
                surface: surface,
                threadID: threadID,
                tabID: tabID,
                event: event,
                session: session
            )
    }

    public func liveViewNavigate(
        environmentID: String?,
        threadID: String,
        tabID: String?,
        url: String
    ) async throws -> RemoteBrowserControlState? {
        try await requireLivePreviewUnderlying(operation: "navigating live browser view")
            .liveViewNavigate(environmentID: environmentID, threadID: threadID, tabID: tabID, url: url)
    }

    public func liveViewStopComputerUse(
        environmentID: String?,
        surface: RemoteBrowserSurface,
        reason: String
    ) async throws {
        try await liveViewStopComputerUse(
            environmentID: environmentID,
            surface: surface,
            threadID: nil,
            reason: reason
        )
    }

    public func liveViewStopComputerUse(
        environmentID: String?,
        surface: RemoteBrowserSurface,
        threadID: String?,
        reason: String
    ) async throws {
        try await requireLivePreviewUnderlying(operation: "stopping computer use")
            .liveViewStopComputerUse(
                environmentID: environmentID,
                surface: surface,
                threadID: threadID,
                reason: reason
            )
    }

    public func devicePreviewLoadSnapshot(environmentID: String?, threadID: String) async throws -> DeviceServiceSnapshot {
        try await requireLivePreviewUnderlying(operation: "loading device preview state")
            .devicePreviewLoadSnapshot(environmentID: environmentID, threadID: threadID)
    }

    public func devicePreviewLiveAccess(environmentID: String?) async -> DeviceLiveAccessReading {
        guard let caller = try? await requireLivePreviewUnderlying(operation: "reading device live access") else {
            return .unavailable
        }
        return await caller.devicePreviewLiveAccess(environmentID: environmentID)
    }

    public func devicePreviewOpenStream(environmentID: String?, deviceKey: String) async throws -> AsyncStream<DeviceStreamEvent> {
        try await requireLivePreviewUnderlying(operation: "opening device preview stream")
            .devicePreviewOpenStream(environmentID: environmentID, deviceKey: deviceKey)
    }

    public func devicePreviewSend(environmentID: String?, command: DeviceInputCommand, deviceKey: String) async throws {
        try await requireLivePreviewUnderlying(operation: "sending device preview input")
            .devicePreviewSend(environmentID: environmentID, command: command, deviceKey: deviceKey)
    }

    public func devicePreviewShutdown(environmentID: String?, deviceKey: String) async throws {
        try await requireLivePreviewUnderlying(operation: "shutting down preview device")
            .devicePreviewShutdown(environmentID: environmentID, deviceKey: deviceKey)
    }

    public func devicePreviewRetryHost(environmentID: String?, hostID: String) async throws {
        try await requireLivePreviewUnderlying(operation: "retrying device host")
            .devicePreviewRetryHost(environmentID: environmentID, hostID: hostID)
    }

    public func devicePreviewInspectTools(environmentID: String?) async throws {
        try await requireLivePreviewUnderlying(operation: "inspecting device tools")
            .devicePreviewInspectTools(environmentID: environmentID)
    }
}

// MARK: - DeferredLiveGoatCoreClient Forwarding

extension DeferredLiveGoatCoreClient: GoatCoreLivePreviewProviding, GoatCoreLivePreviewCalling {
    func makeLiveSurfaceClients() -> LiveSurfaceClients {
        // Lazy: never resolves `bootstrap?.resolveLiveClientPostCutover()` synchronously.
        LiveSurfaceClients(
            device: LiveDevicePreviewClient(client: self),
            browser: LiveRemoteBrowserService(client: self)
        )
    }

    private func requireResolvedLivePreview(operation: String) throws -> any GoatCoreLivePreviewCalling {
        guard let caller = resolveForPenPairing() as? any GoatCoreLivePreviewCalling else {
            throw GoatCoreError.coreBindingNotAttached(operation: operation)
        }
        return caller
    }

    func liveViewCapabilities(environmentID: String?) async throws -> RemoteBrowserCapabilities {
        try await requireResolvedLivePreview(operation: "liveViewCapabilities")
            .liveViewCapabilities(environmentID: environmentID)
    }

    func liveViewAccess(environmentID: String?, surface: RemoteBrowserSurface) async throws -> RemoteBrowserLiveAccess {
        try await requireResolvedLivePreview(operation: "liveViewAccess")
            .liveViewAccess(environmentID: environmentID, surface: surface)
    }

    func liveViewSessionStates(environmentID: String?) -> AsyncStream<RemoteBrowserSessionState> {
        AsyncStream(bufferingPolicy: .bufferingNewest(8)) { continuation in
            let task = Task { [weak self] in
                guard let self,
                      let caller = try? self.requireResolvedLivePreview(operation: "liveViewSessionStates") else {
                    continuation.finish()
                    return
                }
                for await state in caller.liveViewSessionStates(environmentID: environmentID) {
                    if Task.isCancelled { break }
                    continuation.yield(state)
                }
                continuation.finish()
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }

    func liveViewListBrowserTabs(environmentID: String?, threadID: String) async throws -> [RemoteBrowserTab] {
        try await requireResolvedLivePreview(operation: "liveViewListBrowserTabs")
            .liveViewListBrowserTabs(environmentID: environmentID, threadID: threadID)
    }

    func liveViewBrowserTabUpdates(environmentID: String?, threadID: String) -> AsyncStream<[RemoteBrowserTab]> {
        AsyncStream(bufferingPolicy: .bufferingNewest(16)) { continuation in
            let task = Task { [weak self] in
                guard let self,
                      let caller = try? self.requireResolvedLivePreview(operation: "liveViewBrowserTabUpdates") else {
                    continuation.finish()
                    return
                }
                for await tabs in caller.liveViewBrowserTabUpdates(environmentID: environmentID, threadID: threadID) {
                    if Task.isCancelled { break }
                    continuation.yield(tabs)
                }
                continuation.finish()
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }

    func liveViewSubscribePreviewFrames(
        environmentID: String?,
        surface: RemoteBrowserSurface,
        threadID: String,
        tabID: String?,
        maxFps: Int?
    ) -> AsyncStream<RemoteBrowserFrameEvent> {
        AsyncStream(bufferingPolicy: .bufferingNewest(maxFps == nil ? 8 : 1)) { continuation in
            let task = Task { [weak self] in
                guard let self,
                      let caller = try? self.requireResolvedLivePreview(operation: "liveViewSubscribePreviewFrames") else {
                    continuation.yield(.unavailable(reason: "disconnected"))
                    continuation.finish()
                    return
                }
                for await event in caller.liveViewSubscribePreviewFrames(
                    environmentID: environmentID,
                    surface: surface,
                    threadID: threadID,
                    tabID: tabID,
                    maxFps: maxFps
                ) {
                    if Task.isCancelled { break }
                    continuation.yield(event)
                }
                continuation.finish()
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }

    func liveViewControlUpdates(
        environmentID: String?,
        surface: RemoteBrowserSurface,
        threadID: String,
        tabID: String?
    ) -> AsyncStream<RemoteBrowserControlState?> {
        AsyncStream(bufferingPolicy: .bufferingNewest(16)) { continuation in
            let task = Task { [weak self] in
                guard let self,
                      let caller = try? self.requireResolvedLivePreview(operation: "liveViewControlUpdates") else {
                    continuation.finish()
                    return
                }
                for await state in caller.liveViewControlUpdates(
                    environmentID: environmentID,
                    surface: surface,
                    threadID: threadID,
                    tabID: tabID
                ) {
                    if Task.isCancelled { break }
                    continuation.yield(state)
                }
                continuation.finish()
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }

    func liveViewTakeControl(
        environmentID: String?,
        surface: RemoteBrowserSurface,
        threadID: String,
        tabID: String?
    ) async throws -> RemoteBrowserControlState? {
        try await requireResolvedLivePreview(operation: "liveViewTakeControl")
            .liveViewTakeControl(environmentID: environmentID, surface: surface, threadID: threadID, tabID: tabID)
    }

    func liveViewReleaseControl(
        environmentID: String?,
        surface: RemoteBrowserSurface,
        threadID: String,
        tabID: String?
    ) async throws -> RemoteBrowserControlState? {
        try await requireResolvedLivePreview(operation: "liveViewReleaseControl")
            .liveViewReleaseControl(environmentID: environmentID, surface: surface, threadID: threadID, tabID: tabID)
    }

    @discardableResult
    func liveViewSendInput(
        environmentID: String?,
        surface: RemoteBrowserSurface,
        threadID: String,
        tabID: String?,
        event: RemoteBrowserInputEvent,
        session: UInt64?
    ) async throws -> UInt64 {
        try await requireResolvedLivePreview(operation: "liveViewSendInput")
            .liveViewSendInput(
                environmentID: environmentID,
                surface: surface,
                threadID: threadID,
                tabID: tabID,
                event: event,
                session: session
            )
    }

    func liveViewNavigate(
        environmentID: String?,
        threadID: String,
        tabID: String?,
        url: String
    ) async throws -> RemoteBrowserControlState? {
        try await requireResolvedLivePreview(operation: "liveViewNavigate")
            .liveViewNavigate(environmentID: environmentID, threadID: threadID, tabID: tabID, url: url)
    }

    func liveViewStopComputerUse(
        environmentID: String?,
        surface: RemoteBrowserSurface,
        reason: String
    ) async throws {
        try await liveViewStopComputerUse(
            environmentID: environmentID,
            surface: surface,
            threadID: nil,
            reason: reason
        )
    }

    func liveViewStopComputerUse(
        environmentID: String?,
        surface: RemoteBrowserSurface,
        threadID: String?,
        reason: String
    ) async throws {
        try await requireResolvedLivePreview(operation: "liveViewStopComputerUse")
            .liveViewStopComputerUse(
                environmentID: environmentID,
                surface: surface,
                threadID: threadID,
                reason: reason
            )
    }

    func devicePreviewLoadSnapshot(environmentID: String?, threadID: String) async throws -> DeviceServiceSnapshot {
        try await requireResolvedLivePreview(operation: "devicePreviewLoadSnapshot")
            .devicePreviewLoadSnapshot(environmentID: environmentID, threadID: threadID)
    }

    func devicePreviewLiveAccess(environmentID: String?) async -> DeviceLiveAccessReading {
        guard let caller = try? requireResolvedLivePreview(operation: "devicePreviewLiveAccess") else {
            return .unavailable
        }
        return await caller.devicePreviewLiveAccess(environmentID: environmentID)
    }

    func devicePreviewOpenStream(environmentID: String?, deviceKey: String) async throws -> AsyncStream<DeviceStreamEvent> {
        try await requireResolvedLivePreview(operation: "devicePreviewOpenStream")
            .devicePreviewOpenStream(environmentID: environmentID, deviceKey: deviceKey)
    }

    func devicePreviewSend(environmentID: String?, command: DeviceInputCommand, deviceKey: String) async throws {
        try await requireResolvedLivePreview(operation: "devicePreviewSend")
            .devicePreviewSend(environmentID: environmentID, command: command, deviceKey: deviceKey)
    }

    func devicePreviewShutdown(environmentID: String?, deviceKey: String) async throws {
        try await requireResolvedLivePreview(operation: "devicePreviewShutdown")
            .devicePreviewShutdown(environmentID: environmentID, deviceKey: deviceKey)
    }

    func devicePreviewRetryHost(environmentID: String?, hostID: String) async throws {
        try await requireResolvedLivePreview(operation: "devicePreviewRetryHost")
            .devicePreviewRetryHost(environmentID: environmentID, hostID: hostID)
    }

    func devicePreviewInspectTools(environmentID: String?) async throws {
        try await requireResolvedLivePreview(operation: "devicePreviewInspectTools")
            .devicePreviewInspectTools(environmentID: environmentID)
    }
}
