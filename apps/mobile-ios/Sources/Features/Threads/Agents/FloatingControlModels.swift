import Foundation

public enum SubagentCapsuleChrome: Equatable, Sendable {
    case liquidGlass, frostedFallback
    public static func resolve(isIOS26: Bool) -> Self { isIOS26 ? .liquidGlass : .frostedFallback }
}

public struct FloatingStopAction: Equatable, Sendable {
    public var label: String
    public var accessibilityLabel: String
    public var disabled: Bool
    public init(label: String, accessibilityLabel: String, disabled: Bool) {
        self.label = label
        self.accessibilityLabel = accessibilityLabel
        self.disabled = disabled
    }
}

public enum FloatingControlSegment: Equatable, Sendable {
    case devicePreview(Int)
    case browserPreview(Int)
    case agents(AgentPillSegment)
    case stop(FloatingStopAction)
}

public struct FloatingControlState: Equatable, Sendable {
    public var devicePreviewCount: Int
    public var browserTabCount: Int
    public var agents: AgentPillSegment?
    public var stop: FloatingStopAction?
    public var showsScrollToEnd: Bool

    public init(
        devicePreviewCount: Int = 0,
        browserTabCount: Int = 0,
        agents: AgentPillSegment? = nil,
        stop: FloatingStopAction? = nil,
        showsScrollToEnd: Bool = false
    ) {
        self.devicePreviewCount = devicePreviewCount
        self.browserTabCount = browserTabCount
        self.agents = agents
        self.stop = stop
        self.showsScrollToEnd = showsScrollToEnd
    }

    public var visibleSegments: [FloatingControlSegment] {
        var segments: [FloatingControlSegment] = []
        if devicePreviewCount > 0 { segments.append(.devicePreview(devicePreviewCount)) }
        if browserTabCount > 0 { segments.append(.browserPreview(browserTabCount)) }
        if let agents { segments.append(.agents(agents)) }
        if let stop { segments.append(.stop(stop)) }
        return segments
    }

    /// RN floating-working-control.tsx preview compact: status, agents, or both previews. Queued messages have their own strip.
    public func previewCompact(hasStatus: Bool) -> Bool {
        hasStatus || agents != nil || (devicePreviewCount > 0 && browserTabCount > 0)
    }

    public var hasCapsule: Bool { !visibleSegments.isEmpty }
}

public enum AgentCapsuleStopInk: Equatable, Sendable {
    case foreground
    case danger
}

public enum AgentCapsuleStopStyle {
    public static func foreground(isPressed: Bool, isEnabled: Bool = true) -> AgentCapsuleStopInk {
        isPressed && isEnabled ? .danger : .foreground
    }
}
