import Foundation

/// Keeps the open screen in step with the devices that are really there, and takes one out of the thread.
extension DevicePreviewViewModel {
    /// The thread's device button asks as often (SubagentFloatingCapsuleView).
    public nonisolated static let recheckIntervalMs: UInt64 = 5_000

    /// Runs while the screen is open and the app is in front.
    public func watchDevices() async {
        while !Task.isCancelled {
            do { try await sleeper(Self.recheckIntervalMs) } catch { return }
            await recheck()
        }
    }

    public var canRemoveFromThread: Bool {
        offersRemove && selectedPreview != nil && canManageDevice && !isRemoving && !isShuttingDown
    }

    /// The device keeps running. The screen moves to the thread's next device or closes.
    public func removeFromThread() async {
        guard canRemoveFromThread, let key = selectedPreview?.key else { return }
        isRemoving = true
        defer { isRemoving = false }
        do {
            try await client.removeFromThread(threadId: threadId, deviceKey: key)
        } catch {
            if error as? DevicePreviewError == .unsupported { offersRemove = false }
            alert = DevicePreviewAlert(title: DevicePreviewL10n.string(.removeFailed), message: Self.message(for: error))
            return
        }
        await load()
    }
}
