import Foundation

/// A client that can tell its transport which thread is on screen, so the frames of that thread keep the short
/// batching window (RN `claimPenActiveScope`, `connection/penActiveScope.ts`; the native transport's active surface).
public protocol ThreadFocusSurfaceClient: Sendable {
    func focusThreadSurface(threadID: String, machineID: String?)
    func releaseThreadSurface()
    /// Opens the thread's live feed anew, after its surface was claimed.
    func renewThreadSubscription(threadID: String, machineID: String?)
}

extension ThreadFocusSurfaceClient {
    public func renewThreadSubscription(threadID: String, machineID: String?) {}
}

struct FocusedThreadRequest: Equatable, Sendable {
    let threadID: String
    let machineID: String?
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
        surfaceLock.withLock {
            focusedThread = FocusedThreadRequest(threadID: threadID, machineID: machineID)
            focusedThreadSurface = .thread(environmentID: environmentID, threadID: rawThreadID)
        }
        publishFocusedThreadSurface(always: true)
        try? RustThreadSessionBridge.shared.setActiveSurface(
            .thread(environmentID: environmentID, threadID: rawThreadID)
        )
    }

    /// Where the thread on screen is read from now.
    func focusedThreadTarget() -> ReadPageTarget? {
        let (request, surface) = surfaceLock.withLock { (focusedThread, focusedThreadSurface) }
        if let request { return try? resolveReadPageTarget(threadID: request.threadID, machineID: request.machineID) }
        guard case .thread(let environmentID, let rawThreadID) = surface, !rawThreadID.isEmpty else { return nil }
        return try? resolveReadPageTarget(
            threadID: HostScopedThreadID.format(environmentID: environmentID, threadID: rawThreadID), machineID: environmentID
        )
    }

    /// Tells the transport which thread is on screen, by the IDs its frames carry: the machine that owns it and the thread's
    /// own ID there. Rust drops the live text of every other thread (`is_thread_visible`).
    func publishFocusedThreadSurface(always: Bool = false) {
        guard let request = surfaceLock.withLock({ focusedThread }) else { return }
        let target = try? resolveReadPageTarget(threadID: request.threadID, machineID: request.machineID)
        // Under the surface lock, as in `loadThreadDetail`, so a load can never publish a surface a claim just replaced.
        surfaceLock.withLock {
            guard focusedThread == request, let current = focusedThreadSurface else { return }
            let surface = target.map { NativeClientSurface.thread(environmentID: $0.ownerNodeID, threadID: $0.wireThreadID) } ?? current
            guard always || surface != current else { return }
            focusedThreadSurface = surface
            bridge.setActiveSurface(surface)
            suspensionParticipant.recordForegroundSurface(surface)
        }
    }

    public func releaseThreadSurface() {
        surfaceLock.withLock {
            focusedThread = nil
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

    public func renewThreadSubscription(threadID: String, machineID: String?) {
        (underlying as? any ThreadFocusSurfaceClient)?.renewThreadSubscription(threadID: threadID, machineID: machineID)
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

    func renewThreadSubscription(threadID: String, machineID: String?) {
        (resolvedClientIfReady() as? any ThreadFocusSurfaceClient)?.renewThreadSubscription(threadID: threadID, machineID: machineID)
    }
}
