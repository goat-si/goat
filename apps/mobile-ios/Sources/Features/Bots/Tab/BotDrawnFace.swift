import SwiftUI

/// A drawn face, GOAT's or a member shape. It moves only when it was asked to, is on screen in the open tab with the app
/// active and Reduce Motion off, and holds the screen's one motion. Otherwise it is the still picture of its state.
struct BotDrawnFace: View {
    enum Drawing: Equatable {
        /// Nil draws GOAT in its own light and dark colours.
        case goat(colorHex: String? = nil)
        case preset(BotFacePreset, colorHex: String)

        var rig: BotFaceRig {
            switch self {
            case .goat: .goat
            case .preset(let preset, _): .member(preset.id)
            }
        }
    }

    @Environment(\.goatPalette) private var palette
    @Environment(\.workspaceTabActive) private var tabActive
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    let drawing: Drawing
    let size: CGFloat
    var seed = ""
    var request: BotFaceMotionRequest?
    /// How the screen tells this face about typing and sending.
    var cues: BotFaceCues?
    /// True where a tap on the face does nothing else. A large face then answers taps and drags.
    var isTouchable = false
    var arbiter = BotFaceMotionArbiter.shared
    @State private var id = UUID()
    @State private var isScrolledAway = false
    @State private var track: BotFaceTrack?
    /// A failed face shakes its head once, however often it gets the screen.
    @State private var hasShaken = false
    @State private var ownCues = BotFaceCues()

    /// What this face may claim now.
    static func claim(
        _ request: BotFaceMotionRequest?, tabActive: Bool, sceneActive: Bool, reduceMotion: Bool, isScrolledAway: Bool
    ) -> BotFaceMotionRequest? {
        tabActive && sceneActive && !reduceMotion && !isScrolledAway ? request : nil
    }

    #if DEBUG
    /// How often SwiftUI asked for any face, for the test that a moving face costs it nothing.
    static var evaluations = 0
    #endif

    var body: some View {
        #if DEBUG
        let _ = Self.evaluations += 1
        #endif
        if let request {
            living(request)
        } else {
            BotFaceStillView(drawing: drawing, state: .idle, size: size)
        }
    }

    private func living(_ request: BotFaceMotionRequest) -> some View {
        let shown = (track ?? .next(after: nil, for: request)).shown
        let claim = Self.claim(
            size > BotFacePaint.flatSize ? request.claim(showing: shown, hasShaken: hasShaken) : nil,
            tabActive: tabActive, sceneActive: scenePhase == .active, reduceMotion: reduceMotion, isScrolledAway: isScrolledAway
        )
        let owns = arbiter.owner == id
        let moves = claim != nil && owns
        return Group {
            #if canImport(UIKit) && canImport(GoatClientCore)
            if moves {
                BotFaceMotionView(
                    id: id,
                    face: .init(
                        rig: drawing.rig, seed: seed, size: size, state: shown,
                        paint: .paint(drawing, size: size, isDark: RNWorkspaceSurfaces.isDark(palette)),
                        facts: request.facts
                    ),
                    cues: cues ?? ownCues,
                    hasShaken: hasShaken,
                    onShaken: { hasShaken = true }
                )
                // An engine draws one shape.
                .id("\(drawing.rig.name) \(seed)")
                .frame(width: size, height: size)
                .allowsHitTesting(false)
                .accessibilityHidden(true)
            } else {
                BotFaceStillView(drawing: drawing, state: shown, size: size, isBowed: shown == .failed && hasShaken && !reduceMotion)
            }
            #else
            // No motion on a Mac, but the same way with touches.
            BotFaceStillView(drawing: drawing, state: shown, size: size).allowsHitTesting(!moves)
            #endif
        }
        // The moving layers let touches through, so the face says here where it is. The button around it needs that.
        .contentShape(Rectangle())
        #if canImport(UIKit)
        .overlay {
            if isTouchable, claim != nil, size >= BotFacePaint.heroSize {
                BotFaceTouchArea(id: id, cues: cues ?? ownCues, arbiter: arbiter)
            }
        }
        #endif
        .onScrollVisibilityChange(threshold: 0.2) { isScrolledAway = !$0 }
        .onAppear {
            follow(request)
            arbiter.claim(claim, for: id)
        }
        .onChange(of: request) { _, next in follow(next) }
        .onChange(of: shown) { _, next in if next != .failed { hasShaken = false } }
        .onChange(of: claim) { _, next in
            arbiter.claim(next, for: id)
            if next == nil { (cues ?? ownCues).stopExpecting() }
        }
        .onChange(of: owns) { _, owns in if !owns { (cues ?? ownCues).stopExpecting() } }
        .onDisappear {
            arbiter.claim(nil, for: id)
            (cues ?? ownCues).stopExpecting()
        }
        // The hold, the end of `finished` and falling asleep need no news. Nobody waits for them where nobody looks.
        // The request is part of the alarm, because the task keeps the one it started with.
        .task(id: Alarm(request: request, at: track?.wakeAt, isSeen: tabActive && scenePhase == .active && !isScrolledAway)) {
            guard tabActive, scenePhase == .active, !isScrolledAway else { return }
            // Once more when the clock was set back meanwhile and the time has not come. Any other answer starts a new task.
            while let wakeAt = track?.wakeAt {
                try? await Task.sleep(for: .seconds(max(0, wakeAt.timeIntervalSinceNow) + 0.05))
                if Task.isCancelled { return }
                follow(request)
            }
        }
    }

    private struct Alarm: Equatable { let request: BotFaceMotionRequest; let at: Date?; let isSeen: Bool }

    private func follow(_ request: BotFaceMotionRequest) {
        let next = BotFaceTrack.next(after: track, for: request)
        if next != track { track = next }
    }
}

/// What the face of an open chat needs besides the chat itself.
@MainActor
final class GoatBotChatFace {
    /// When the last turn seen here ended.
    var turnEndedAt: Date?
    let cues = BotFaceCues()
}

extension GoatBotFullViewModel {
    /// What the face at the top of the chat says. Nil, a still face, while the computer is away and not being reached.
    var faceMotion: BotFaceMotionRequest? { faceMotion(in: .header) }

    func faceMotion(in place: BotFaceMotionRequest.Place) -> BotFaceMotionRequest? {
        guard isBotOnline else { return parity.live.isHomeConnecting ? .init(state: .connecting, place: place) : nil }
        let state: BotFaceMotionState = if !approvals.isEmpty || !questions.isEmpty || !personRequests.isEmpty {
            .waiting
        } else if turnRunning {
            liveStatus == .thinking ? .reading : .working
        } else {
            activeWork.isEmpty ? .idle : .working
        }
        return BotFaceMotionRequest(state: state, place: place, facts: turnRunning ? nil : BotFaceFacts(conversation: faceConversation))
    }

    /// The bot's own face in its empty chat.
    func heroFace(of bot: GoatBotFullBot) -> BotFaceAvatarView {
        BotFaceAvatarView(face: bot.face, botID: bot.id, isMain: bot.isMain, machineID: bot.machineID, size: 56, loadAvatar: loadAvatar)
            .moving(faceMotion(in: .hero))
            .touchable(face.cues)
    }

    /// The end of the last turn and the last messages. Not read while a turn runs: its rows change with every word. How the
    /// turn ended comes from its run, as in the bot list: half an answer looks like a whole one.
    private var faceConversation: BotFaceFacts.Conversation {
        func milliseconds(_ date: Date?) -> Int64? { date.map { Int64(saturating: $0.timeIntervalSince1970 * 1000) } }
        var conversation = BotFaceFacts.Conversation()
        let lastOfBot = rows.last { $0.kind != .user && !$0.isDivider }
        conversation.status = if let lastRunEnd {
            BotFaceFacts.Conversation.status(afterRunThat: lastRunEnd.outcome)
        } else {
            lastOfBot?.isFailure == true ? "failed" : "idle"
        }
        conversation.completedAt = milliseconds([face.turnEndedAt, lastRunEnd?.at, lastOfBot?.createdAt].compactMap { $0 }.max())
        conversation.userMessageAt = milliseconds(rows.last { $0.kind == .user }?.createdAt)
        conversation.messageAt = milliseconds(rows.last?.createdAt)
        return conversation
    }
}

extension BotFaceMotionRequest {
    init?(_ bot: BotRosterItem, status: BotStatusLine) {
        let facts = bot.faceFacts
        if facts?.isAway == true { return nil }
        if bot.activityState == .offline {
            guard facts?.isConnecting == true else { return nil }
            self.init(state: .connecting, place: .list)
            return
        }
        // A failed run asks for the person too, but the face says that it failed.
        let needsYou = status.needsYou && (facts?.conversation?.hasFailed != true || bot.ownedAskCount > 0)
        self.init(
            state: needsYou ? .waiting : status.working ? .working : .idle, place: .list,
            since: status.working ? bot.workingStartedAt : nil, facts: facts
        )
    }
}
