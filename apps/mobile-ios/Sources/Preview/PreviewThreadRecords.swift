import Foundation

/// A Preview project as the host sends it (`FfiProjectRecord`: environment, id, title, workspace root).
public struct PreviewProjectRecord: Sendable, Equatable {
    public let environmentID: String
    public let projectID: String
    public let title: String
    public let workspaceRoot: String
}

/// A Preview thread with only the fields `FfiThreadSummary` carries. `summary(projects:machines:)` makes the
/// `ThreadSummary` a live client can produce: it joins the project and machine records and sends no preview text
/// or ready-made labels, so a screen that needs text the host never sends shows the gap in Preview too (pass 8).
public struct PreviewThreadRecord: Sendable, Equatable {
    public let environmentID: String
    public let threadID: String
    public let projectID: String
    public let title: String
    public let status: ThreadListStatus
    public var pinned = false
    public var archived = false
    public var unread = false
    public var isOwnedAgent = true
    public var providerID: String? = nil
    public let updatedAtMs: Int64

    public func summary(projects: [PreviewProjectRecord], machines: [MachineSummary]) -> ThreadSummary {
        let project = projects.first { $0.environmentID == environmentID && $0.projectID == projectID }
        return ThreadSummary(
            id: threadID,
            title: title,
            projectName: project?.title ?? projectID,
            machineName: machines.first { $0.id == environmentID }?.name ?? environmentID,
            previewText: "",
            runState: status.runState,
            unreadCount: unread ? 1 : 0,
            isPinned: pinned,
            isArchived: archived,
            isOwnedAgent: isOwnedAgent,
            machineID: environmentID,
            status: status,
            projectID: projectID,
            projectTitle: project?.title,
            projectWorkspaceRoot: project?.workspaceRoot,
            updatedAt: Date(timeIntervalSince1970: TimeInterval(updatedAtMs) / 1000),
            providerID: providerID
        )
    }
}

extension PreviewGoatCoreFixtures {
    static let goatProjectID = "4f1c2a90-1d2e-4b7a-9c3d-5e6f7a8b9c01"
    static let penProjectID = "7a2b3c4d-5e6f-4a8b-9c0d-1e2f3a4b5c6d"
    /// A project the relay machine's thread names but whose record the host has not sent.
    static let unrecordedProjectID = "c3d4e5f6-a7b8-4c9d-8e0f-1a2b3c4d5e6f"

    public static var sampleProjects: [PreviewProjectRecord] {
        [
            PreviewProjectRecord(environmentID: "mac-studio", projectID: goatProjectID, title: "goat",
                                 workspaceRoot: "/Users/jun/Developer/goat"),
            PreviewProjectRecord(environmentID: "macbookpro2", projectID: penProjectID, title: "pen-node",
                                 workspaceRoot: "/Users/jun/Developer/pen-node"),
        ]
    }

    /// Milliseconds since the epoch, the given seconds before now.
    static func agoMs(_ seconds: TimeInterval) -> Int64 {
        Int64((Date().timeIntervalSince1970 - seconds) * 1000)
    }

    static func previewThreads(_ records: [PreviewThreadRecord]) -> [ThreadSummary] {
        let machines = sampleMachines
        return records.map { $0.summary(projects: sampleProjects, machines: machines) }
    }

    static var sampleThreadRecords: [PreviewThreadRecord] {
        [
            PreviewThreadRecord(environmentID: "mac-studio", threadID: "thr-ios-scaffold", projectID: goatProjectID,
                                title: "M3-A SwiftUI Core Interactive MVP", status: .working, pinned: true, unread: true, providerID: "codex",
                                updatedAtMs: agoMs(120)),
            PreviewThreadRecord(environmentID: "mac-studio", threadID: "thr-keychain", projectID: goatProjectID,
                                title: "Keychain Cutover Contract", status: .approval, unread: true, providerID: "codex",
                                updatedAtMs: agoMs(1_080)),
            PreviewThreadRecord(environmentID: "macbookpro2", threadID: "thr-pen-route", projectID: penProjectID,
                                title: "Direct Tailscale Route Diagnostics", status: .input, providerID: "claude", updatedAtMs: agoMs(2_460)),
            PreviewThreadRecord(environmentID: "cc-linux-01", threadID: "thr-ci-nightly", projectID: unrecordedProjectID,
                                title: "Nightly Simulator Build Regression", status: .failed, unread: true,
                                isOwnedAgent: false, providerID: "antigravity", updatedAtMs: agoMs(3_600)),
            PreviewThreadRecord(environmentID: "mac-studio", threadID: "thr-archived-m2a", projectID: goatProjectID,
                                title: "M2-B App Identity & Entitlements Archive", status: .ready, archived: true, providerID: "codex",
                                updatedAtMs: agoMs(172_800)),
        ]
    }

    static var samplePage2ThreadRecords: [PreviewThreadRecord] {
        [
            PreviewThreadRecord(environmentID: "mac-studio", threadID: "thr-page2-markdown", projectID: goatProjectID,
                                title: "Markdown Diff Renderer Benchmarks", status: .ready, providerID: "codex", updatedAtMs: agoMs(259_200)),
            PreviewThreadRecord(environmentID: "macbookpro2", threadID: "thr-page2-push", projectID: penProjectID,
                                title: "Safe Generic Lock-Screen Push Audit", status: .ready, providerID: "claude", updatedAtMs: agoMs(345_600)),
        ]
    }
}
