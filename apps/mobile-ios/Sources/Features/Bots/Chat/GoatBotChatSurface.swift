import Foundation

/// The open chat's claim on the active surface. Rust passes a reply's text on only for the thread that holds it, so without
/// a claim a reply shows when it is finished.
@MainActor
final class GoatBotChatSurface {
    struct Target: Equatable {
        /// The bot's own computer, also behind a Hub: Rust files relayed text under the computer that owns the thread.
        let machineID: String
        let threadID: String
    }

    private let claims: ThreadFocusSurfaceClaims
    private var held: (token: UUID, target: Target)?
    private var isConfirmed = false
    private(set) var isOnScreen = false

    init(claims: ThreadFocusSurfaceClaims = .shared) { self.claims = claims }

    /// Nil without a computer to name, such as in a preview.
    static func target(serviceBotID: String, chatID: String) -> Target? {
        let scoped = HostScopedThreadID.parse(chatID), inner = scoped?.threadID ?? chatID
        if let remote = LiveGoatCoreClient.parseRemoteThreadPrefix(inner) { return Target(machineID: remote.nodeID, threadID: remote.rawThreadID) }
        guard let machineID = HostScopedThreadID.parse(serviceBotID)?.environmentID ?? scoped?.environmentID,
              !machineID.isEmpty, !inner.isEmpty else { return nil }
        return Target(machineID: machineID, threadID: inner)
    }

    func appear() { isOnScreen = true }

    func disappear() {
        isOnScreen = false
        release()
    }

    /// Follows the chat on screen. The new claim comes before the old one goes, so the workspace never gets the surface in
    /// between: that would drop the text Rust holds. "isLoaded" says that the client has answered. A client that was not
    /// there yet took no claim, so the claim is made once more then.
    func show(_ target: Target?, on client: (any ThreadFocusSurfaceClient)?, isLoaded: Bool = false) {
        guard isOnScreen, let target, let client else { return release() }
        if held?.target == target, isConfirmed || !isLoaded { return }
        let old = held
        held = (claims.claim(client, threadID: target.threadID, machineID: target.machineID), target)
        isConfirmed = isLoaded
        if let old { claims.release(old.token) }
    }

    private func release() {
        if let held { claims.release(held.token) }
        held = nil
        isConfirmed = false
    }
}

extension GoatBotFullViewModel {
    /// Follows the screen: the chat claims the surface while it shows, also under a sheet, as a thread does.
    func setOnScreen(_ onScreen: Bool) {
        guard onScreen else { return chatSurface.disappear() }
        chatSurface.appear()
        claimSurface()
    }

    func claimSurface(isLoaded: Bool = false) {
        let target = bot.flatMap { bot in
            chatID.flatMap { GoatBotChatSurface.target(serviceBotID: canonicalServiceBotID(for: bot), chatID: $0) }
        }
        chatSurface.show(target, on: service.focusSurface, isLoaded: isLoaded)
    }
}
