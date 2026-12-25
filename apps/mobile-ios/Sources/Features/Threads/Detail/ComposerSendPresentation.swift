import Foundation

/// Follow-up while a turn is running. RN followUpBehavior.ts:3-5. Default is steer.
public enum ComposerFollowUpBehavior: String, Sendable, Equatable, Codable {
    case steer
    case queue

    public static let `default`: Self = .steer

    /// Forced steer while an approval is open and no user-input request is waiting.
    /// RN ThreadDetailScreen.tsx:1978-1982.
    public static func resolve(
        preference: Self,
        approvalOpen: Bool,
        userInputRequestOpen: Bool
    ) -> Self {
        if approvalOpen && !userInputRequestOpen {
            return .steer
        }
        return preference
    }
}

/// How this send asked to be dispatched. primary is the tap. alternate is the other long-press action.
public enum ComposerSendAction: Sendable, Equatable {
    case primary
    case alternate
    case followUp(ComposerFollowUpBehavior)
}

/// SF Symbol names from RN composerSendPresentation.ts:10-15 and SendActionButton.tsx:6-15.
public enum ComposerSendIcon: String, Sendable, Equatable {
    case arrowUp = "arrow.up"
    case trayAndArrowUp = "tray.and.arrow.up"
    case checkmark = "checkmark"
    case listNumber = "list.number"
    case arrowTurnLeftUp = "arrow.turn.left.up"
}

/// One row of the long-press menu. Menu titles differ from the button label (Steer now vs Steer).
/// RN SendActionButton.tsx:6-48.
public struct ComposerFollowUpMenuItem: Identifiable, Sendable, Equatable {
    public var id: String { behavior.rawValue }
    public let behavior: ComposerFollowUpBehavior
    public let title: String
    public let subtitle: String
    public let isCurrent: Bool

    public init(behavior: ComposerFollowUpBehavior, title: String, subtitle: String, isCurrent: Bool) {
        self.behavior = behavior
        self.title = title
        self.subtitle = subtitle
        self.isCurrent = isCurrent
    }
}

/// Button label, icon, and dispatch for a send that is not Stop or Resume.
/// RN resolveComposerSendPresentation in composerSendPresentation.ts:27-61.
public struct ComposerSendPresentation: Sendable, Equatable {
    public static var menuAccessibilityLabelText: String { GoatL10n.sourceText("Choose how to send this message") }

    public let label: String
    public let icon: ComposerSendIcon
    public let primaryMode: ComposerDispatchMode
    public let alternateMode: ComposerDispatchMode?
    public let menuAccessibilityLabel: String?
    public let longPressItems: [ComposerFollowUpMenuItem]

    public init(
        label: String,
        icon: ComposerSendIcon,
        primaryMode: ComposerDispatchMode,
        alternateMode: ComposerDispatchMode?,
        menuAccessibilityLabel: String?,
        longPressItems: [ComposerFollowUpMenuItem]
    ) {
        self.label = label
        self.icon = icon
        self.primaryMode = primaryMode
        self.alternateMode = alternateMode
        self.menuAccessibilityLabel = menuAccessibilityLabel
        self.longPressItems = longPressItems
    }

    public var offersFollowUpChoice: Bool { !longPressItems.isEmpty }

    public func mode(for action: ComposerSendAction) -> ComposerDispatchMode {
        switch action {
        case .primary:
            return primaryMode
        case .alternate:
            return alternateMode ?? primaryMode
        case .followUp(let behavior):
            guard alternateMode != nil else { return primaryMode }
            return behavior == .queue ? .queue : .steer
        }
    }

    /// RN `isComposerDeliveryDeferred` (PR #6872 `#6591`, `composerSendPresentation.ts:27-37`):
    /// Fleet machine New Tasks start directly on that machine rather than queuing into the local outbox.
    public static func deliveryDeferred(
        phase: ComposerConnectionPhase,
        queueCount: Int,
        attachmentUploading: Bool,
        isDraft: Bool = false,
        isRemoteMachineTarget: Bool = false
    ) -> Bool {
        if isDraft && isRemoteMachineTarget { return false }
        return phase != .connected || queueCount > 0 || attachmentUploading
    }

    public static func resolve(_ input: ComposerTrailingControlInput) -> ComposerSendPresentation {
        if input.isEditingQueuedMessage {
            return plain(
                label: GoatL10n.sourceText("Update queued message"),
                icon: .checkmark,
                mode: dispatchMode(input, action: .primary)
            )
        }
        if input.isLocalCommand || input.run.phase == .idle {
            let queueLabel = input.deliveryDeferred && !input.isLocalCommand && input.run.phase == .idle
            return plain(
                label: queueLabel ? GoatL10n.sourceText("Queue") : GoatL10n.sourceText("Send"),
                icon: queueLabel ? .trayAndArrowUp : .arrowUp,
                mode: dispatchMode(input, action: .primary)
            )
        }
        if input.run.phase == .preparing || input.run.phase == .starting || !input.run.canSteer {
            return plain(label: GoatL10n.sourceText("Queue"), icon: .listNumber, mode: .queue)
        }
        let current = input.followUp
        let alternate: ComposerFollowUpBehavior = current == .steer ? .queue : .steer
        return ComposerSendPresentation(
            label: current == .steer ? GoatL10n.sourceText("Steer") : GoatL10n.sourceText("Queue"),
            icon: current == .steer ? .arrowTurnLeftUp : .listNumber,
            primaryMode: current == .steer ? .steer : .queue,
            alternateMode: alternate == .steer ? .steer : .queue,
            menuAccessibilityLabel: menuAccessibilityLabelText,
            longPressItems: [menuItem(current, current: current), menuItem(alternate, current: current)]
        )
    }

    /// Preparing or starting always queues (use-thread-composer-state.ts:829-836).
    /// Idle uses auto, which omits the wire field. A running turn uses the follow-up.
    public static func dispatchMode(
        _ input: ComposerTrailingControlInput,
        action: ComposerSendAction
    ) -> ComposerDispatchMode {
        if input.run.phase == .preparing || input.run.phase == .starting {
            return .queue
        }
        guard input.run.phase == .running else { return .auto }
        // The host gathers these itself, also for an agent that takes no message during its turn.
        if input.collectsFollowUps, action == .primary { return .auto }
        guard input.run.canSteer else { return .queue }
        let followUp = input.followUp
        switch action {
        case .primary:
            return followUp == .queue ? .queue : .steer
        case .alternate:
            return followUp == .queue ? .steer : .queue
        case .followUp(let behavior):
            return behavior == .queue ? .queue : .steer
        }
    }

    private static func plain(
        label: String,
        icon: ComposerSendIcon,
        mode: ComposerDispatchMode
    ) -> ComposerSendPresentation {
        ComposerSendPresentation(
            label: label,
            icon: icon,
            primaryMode: mode,
            alternateMode: nil,
            menuAccessibilityLabel: nil,
            longPressItems: []
        )
    }

    private static func menuItem(
        _ behavior: ComposerFollowUpBehavior,
        current: ComposerFollowUpBehavior
    ) -> ComposerFollowUpMenuItem {
        switch behavior {
        case .queue:
            return ComposerFollowUpMenuItem(
                behavior: .queue,
                title: GoatL10n.sourceText("Queue"),
                subtitle: GoatL10n.sourceText("Run after the current turn"),
                isCurrent: behavior == current
            )
        case .steer:
            return ComposerFollowUpMenuItem(
                behavior: .steer,
                title: GoatL10n.sourceText("Steer now"),
                subtitle: GoatL10n.sourceText("Interrupt what the agent is doing"),
                isCurrent: behavior == current
            )
        }
    }
}

/// Inputs for Stop, Resume, and the send presentation.
/// Stop wins when the draft is empty and the run can stop (ThreadComposer.tsx:181-185).
public struct ComposerTrailingControlInput: Sendable, Equatable {
    public var draftIsEmpty: Bool
    public var isStopping: Bool
    public var run: ComposerRunState
    public var followUp: ComposerFollowUpBehavior
    public var isEditingQueuedMessage: Bool
    public var isLocalCommand: Bool
    public var deliveryDeferred: Bool
    /// The thread merges follow-ups into one next run, so a plain send leaves the mode to the thread.
    public var collectsFollowUps: Bool

    public init(
        draftIsEmpty: Bool,
        isStopping: Bool,
        run: ComposerRunState,
        followUp: ComposerFollowUpBehavior,
        isEditingQueuedMessage: Bool,
        isLocalCommand: Bool,
        deliveryDeferred: Bool,
        collectsFollowUps: Bool = false
    ) {
        self.draftIsEmpty = draftIsEmpty
        self.isStopping = isStopping
        self.run = run
        self.followUp = followUp
        self.isEditingQueuedMessage = isEditingQueuedMessage
        self.isLocalCommand = isLocalCommand
        self.deliveryDeferred = deliveryDeferred
        self.collectsFollowUps = collectsFollowUps
    }
}

/// Trailing control. RN priority is Stop, then Resume, then send (ThreadComposer.tsx:181-185 and 1060-1091).
public enum ComposerTrailingControl: Sendable, Equatable {
    public static var resumeAccessibilityLabel: String { GoatL10n.sourceText("Resume thread") }

    case stop(accessibilityLabel: String)
    case resume
    case send(ComposerSendPresentation)

    public static func resolve(_ input: ComposerTrailingControlInput) -> ComposerTrailingControl {
        if !input.isEditingQueuedMessage && input.draftIsEmpty && input.run.canStop {
            let label = input.isStopping ? GoatL10n.sourceText("Stopping agent") : GoatL10n.sourceText("Stop agent")
            return .stop(accessibilityLabel: label)
        }
        if !input.isEditingQueuedMessage && input.draftIsEmpty && input.run.canResume {
            return .resume
        }
        return .send(ComposerSendPresentation.resolve(input))
    }
}

/// Placeholder copy. RN ThreadDetailScreen.tsx:1939-1944.
public enum ComposerPlaceholder {
    public static func resolve(pendingApprovalSupportsFeedback: Bool?) -> String {
        switch pendingApprovalSupportsFeedback {
        case nil:
            return GoatL10n.sourceText("Ask anything")
        case true?:
            return GoatL10n.sourceText("Decline with feedback")
        case false?:
            return GoatL10n.sourceText("Decline with a message")
        }
    }
}
