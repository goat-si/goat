import Foundation

enum ThreadAgentPhaseTone: String {
    case queued, working, failed, completed, stopped

    var label: String {
        switch self {
        case .queued: GoatL10n.sourceText("Queued")
        case .working: GoatL10n.sourceText("Working")
        case .failed: GoatL10n.sourceText("Failed")
        case .completed: GoatL10n.sourceText("Completed")
        case .stopped: GoatL10n.sourceText("Stopped")
        }
    }
}

func threadAgentPhaseTone(_ phase: ThreadAgentWorkflowPhase) -> ThreadAgentPhaseTone {
    if phase.members.allSatisfy({ $0.status == .pending }) { return .queued }
    if phase.members.contains(where: { $0.status.isActive || $0.status == .idle }) { return .working }
    if phase.members.contains(where: { $0.status == .failed }) { return .failed }
    if phase.members.allSatisfy({ $0.status == .completed }) { return .completed }
    return .stopped
}

func threadAgentPhaseCount(_ phase: ThreadAgentWorkflowPhase) -> String? {
    let tone = threadAgentPhaseTone(phase)
    guard tone == .working || tone == .failed else { return nil }
    return "\(phase.members.filter { $0.status == .completed }.count)/\(phase.members.count)"
}

func threadAgentPhaseLabel(_ phase: ThreadAgentWorkflowPhase) -> String {
    threadAgentPhaseCount(phase).map { "\($0) \(phase.title)" } ?? phase.title
}

func threadAgentPhaseAccessibilityLabel(_ phase: ThreadAgentWorkflowPhase) -> String {
    let tone = threadAgentPhaseTone(phase).label
    guard let count = threadAgentPhaseCount(phase) else { return GoatL10n.sourceText("\(phase.title) phase, \(tone)") }
    return GoatL10n.sourceText("\(phase.title) phase, \(tone), \(count) completed")
}

/// RN threadAgentsPresentation.ts:145-176: tap toggles a phase; header picks live, failed, then last.
func nextThreadAgentPhase(_ phases: [ThreadAgentWorkflowPhase], selected: String?, tapped: String? = nil) -> String? {
    let open = selected.flatMap { id in phases.contains(where: { $0.id == id }) ? id : nil }
    if let tapped { return tapped == open ? nil : tapped }
    if open != nil { return nil }
    let filled = phases.filter { !$0.members.isEmpty }
    return (filled.first { threadAgentPhaseTone($0) == .working }
        ?? filled.first { threadAgentPhaseTone($0) == .failed } ?? filled.last)?.id
}
