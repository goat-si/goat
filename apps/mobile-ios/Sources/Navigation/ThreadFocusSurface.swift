import Foundation

/// A client that can tell its transport which thread is on screen, so the frames of that thread keep the short
/// batching window (RN `claimPenActiveScope`, `connection/penActiveScope.ts`; the native transport's active surface).
public protocol ThreadFocusSurfaceClient: Sendable {
    func focusThreadSurface(threadID: String, machineID: String?)
    func releaseThreadSurface()
}

/// RN `penActiveScope.ts`: a focused thread screen claims the scope and releases it on blur. Claims stack, the newest live
/// claim wins, and releasing it hands the scope back to the claim below, so two screens that overlap during a
/// navigation never clear each other. With no claim left the transport goes back to the workspace surface.
@MainActor
final class ThreadFocusSurfaceClaims {
    static let shared = ThreadFocusSurfaceClaims()

    private struct Claim {
        let token: UUID
        let client: any ThreadFocusSurfaceClient
        let threadID: String
        let machineID: String?
    }

    private var claims: [Claim] = []

    func claim(_ client: any ThreadFocusSurfaceClient, threadID: String, machineID: String?) -> UUID {
        let claim = Claim(token: UUID(), client: client, threadID: threadID, machineID: machineID)
        claims.append(claim)
        client.focusThreadSurface(threadID: threadID, machineID: machineID)
        return claim.token
    }

    /// Idempotent.
    func release(_ token: UUID) {
        guard let index = claims.firstIndex(where: { $0.token == token }) else { return }
        let released = claims.remove(at: index)
        guard index == claims.count else { return }
        if let top = claims.last {
            top.client.focusThreadSurface(threadID: top.threadID, machineID: top.machineID)
        } else {
            released.client.releaseThreadSurface()
        }
    }
}

extension LiveGoatCoreClient: ThreadFocusSurfaceClient {
    public func focusThreadSurface(threadID: String, machineID: String?) {
        guard let environmentID = try? resolveEnvironmentID(
            explicit: machineID ?? HostScopedThreadID.environmentID(from: threadID)
        ) else { return }
        let rawThreadID = HostScopedThreadID.rawThreadID(from: threadID)
        let surface = NativeClientSurface.thread(
            environmentID: environmentID,
            threadID: rawThreadID
        )
        // Under the surface lock, as in `loadThreadDetail`, so a load can never publish a surface a claim just replaced.
        surfaceLock.withLock {
            focusedThreadSurface = surface
            bridge.setActiveSurface(surface)
            suspensionParticipant.recordForegroundSurface(surface)
        }
        try? RustThreadSessionBridge.shared.setActiveSurface(
            .thread(environmentID: environmentID, threadID: rawThreadID)
        )
    }

    public func releaseThreadSurface() {
        surfaceLock.withLock {
            focusedThreadSurface = nil
            bridge.setActiveSurface(.workspace)
            suspensionParticipant.recordForegroundSurface(.workspace)
        }
        try? RustThreadSessionBridge.shared.setActiveSurface(.workspace)
    }
}

/// The surface is a hint to the transport, not an operation on host data, so it passes the cutover gate.
extension CutoverGatedGoatCoreClient: ThreadFocusSurfaceClient {
    public func focusThreadSurface(threadID: String, machineID: String?) {
        (underlying as? any ThreadFocusSurfaceClient)?.focusThreadSurface(threadID: threadID, machineID: machineID)
    }

    public func releaseThreadSurface() {
        (underlying as? any ThreadFocusSurfaceClient)?.releaseThreadSurface()
    }
}

/// The app's client is the gate over this deferred client (`GoatAppBootstrap.coreClient`). A surface hint goes to the
/// live client only once it exists, as scene activation does: a hint never opens the conversation stores (P16N-04).
extension DeferredLiveGoatCoreClient: ThreadFocusSurfaceClient {
    func focusThreadSurface(threadID: String, machineID: String?) {
        (resolvedClientIfReady() as? any ThreadFocusSurfaceClient)?.focusThreadSurface(threadID: threadID, machineID: machineID)
    }

    func releaseThreadSurface() {
        (resolvedClientIfReady() as? any ThreadFocusSurfaceClient)?.releaseThreadSurface()
    }
}
