import Foundation

/// RN threadAgentsPresentation.ts:145-176: tap toggles a phase; header picks live, failed, then last.
func nextThreadAgentPhase(_ phases: [ThreadAgentWorkflowPhase], selected: String?, tapped: String? = nil) -> String? {
    let open = selected.flatMap { id in phases.contains(where: { $0.id == id }) ? id : nil }
    if let tapped { return tapped == open ? nil : tapped }
    if open != nil { return nil }
    let filled = phases.filter { !$0.members.isEmpty }
    return (filled.first { $0.members.contains { $0.status.isActive || $0.status == .idle } }
        ?? filled.first { $0.members.contains { $0.status == .failed } } ?? filled.last)?.id
}
