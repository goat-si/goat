import Foundation
import Observation
import SwiftUI

/// Move candidate + outcome logic ported from apps/mobile/src/features/settings/MemoryMoveControl.tsx:1-157
/// and packages/client-runtime/src/memoryBrowsing.ts:40-246.
public struct SettingsMemoryMoveCandidate: Equatable, Sendable {
    public let memorySpaceID: String
    public let memoryID: String
    public let expectedHeads: [String]
    public let expectedScopeVersion: Int
    public let fromScope: GoatCoreLegacyMemoryScope

    public init(
        memorySpaceID: String, memoryID: String, expectedHeads: [String],
        expectedScopeVersion: Int, fromScope: GoatCoreLegacyMemoryScope
    ) {
        self.memorySpaceID = memorySpaceID
        self.memoryID = memoryID
        self.expectedHeads = expectedHeads
        self.expectedScopeVersion = expectedScopeVersion
        self.fromScope = fromScope
    }

    public static func from(item: GoatCoreLegacyMemoryItem) -> Self? {
        guard item.status == "active",
              let scope = item.scope,
              let revision = item.revision,
              let scopeVersion = item.scopeVersion else { return nil }
        return Self(
            memorySpaceID: item.memorySpaceId,
            memoryID: item.memoryId,
            expectedHeads: [revision.revisionId],
            expectedScopeVersion: scopeVersion,
            fromScope: scope
        )
    }

    public func isCurrent(in items: [GoatCoreLegacyMemoryItem]) -> Bool {
        guard let item = items.first(where: { $0.memoryId == memoryID }),
              item.status == "active",
              let revision = item.revision,
              let scope = item.scope,
              let scopeVersion = item.scopeVersion else { return false }
        return expectedHeads == [revision.revisionId] && expectedScopeVersion == scopeVersion && fromScope == scope
    }
}

public struct SettingsMemoryMoveProjectOption: Identifiable, Equatable, Sendable {
    public let id: String
    public let environmentID: String
    public let title: String
    public let repositoryGroupingKey: String?

    public init(id: String, environmentID: String, title: String, repositoryGroupingKey: String? = nil) {
        self.id = id
        self.environmentID = environmentID
        self.title = title
        self.repositoryGroupingKey = repositoryGroupingKey
    }
}

public struct SettingsMemoryMoveThreadOption: Identifiable, Equatable, Sendable {
    public let id: String
    public let environmentID: String
    public let title: String

    public init(id: String, environmentID: String, title: String) {
        self.id = id
        self.environmentID = environmentID
        self.title = title
    }
}

public enum SettingsMemoryMoveReceiptCheck: Equatable, Sendable {
    case missing, unsupported
}

public enum SettingsMemoryMoveOutcome: Equatable, Sendable {
    case moved
    case uncertain(operationID: String, receiptCheck: SettingsMemoryMoveReceiptCheck? = nil)
    case stale
    case refused(code: String?)

    /// packages/goat2-client/src/shared/memoryBrowsing.ts:47-75
    public var message: String {
        switch self {
        case .moved:
            return GoatL10n.sourceText("Moved.")
        case .uncertain(_, let check):
            if check == .missing { return GoatL10n.sourceText("No move receipt was found. Show the memory again to retry.") }
            if check == .unsupported { return GoatL10n.sourceText("Move receipt recovery is unavailable on this environment. Show the memory again to retry.") }
            return GoatL10n.sourceText("Could not confirm the move. Retry uses the same request.")
        case .stale:
            return GoatL10n.sourceText("The memory changed. Refresh or select it again before moving it.")
        case .refused(let code):
            switch code {
            case "capacity_exceeded": return GoatL10n.sourceText("The destination is full.")
            case "not_found", "source_invalidated": return GoatL10n.sourceText("The destination is no longer available.")
            case "hub_upgrade_required": return GoatL10n.sourceText("Update the memory hub and its members before moving memories.")
            case "forget_pending", "forgotten": return GoatL10n.sourceText("The memory was forgotten or is waiting to be forgotten.")
            default: return GoatL10n.sourceText("The memory could not be moved.")
            }
        }
    }
}

public struct SettingsMemoryMoveDestinationOption: Identifiable, Equatable, Sendable {
    public let id: String
    public let title: String
    public init(id: String, title: String) { self.id = id; self.title = title }
}

public struct SettingsMemoryMoveRow: Identifiable, Equatable, Sendable {
    public var id: String { candidate.memoryID }
    public let label: String
    public let candidate: SettingsMemoryMoveCandidate
    public let destination: GoatCoreLegacyMemoryScope
    public let attemptKey: String
    public let outcome: SettingsMemoryMoveOutcome?
}

@Observable @MainActor
public final class SettingsMemoryMoveViewModel {
    private struct Attempt {
        let key: String
        let outcome: SettingsMemoryMoveOutcome
    }

    public let environmentID: String
    public let memorySpaceID: String
    public var allowed: Bool
    public var candidates: [SettingsMemoryMoveCandidate]
    public var admitted: Set<String>?
    public var projects: [SettingsMemoryMoveProjectOption]
    public var threads: [SettingsMemoryMoveThreadOption]
    public private(set) var destinationScope: GoatCoreLegacyMemoryScope?
    public private(set) var destinationLabel: String?
    public private(set) var busy: Bool = false
    public private(set) var message: String?
    private var attempts: [String: Attempt] = [:]

    private let client: any GoatCoreClientProtocol
    private let isCurrent: (SettingsMemoryMoveCandidate) -> Bool
    private let onMoved: (Bool) -> Void

    public init(
        environmentID: String,
        memorySpaceID: String,
        allowed: Bool,
        candidates: [SettingsMemoryMoveCandidate],
        admitted: Set<String>? = nil,
        projects: [SettingsMemoryMoveProjectOption],
        threads: [SettingsMemoryMoveThreadOption],
        client: any GoatCoreClientProtocol,
        isCurrent: @escaping (SettingsMemoryMoveCandidate) -> Bool = { _ in true },
        onMoved: @escaping (Bool) -> Void
    ) {
        self.environmentID = environmentID
        self.memorySpaceID = memorySpaceID
        self.allowed = allowed
        self.candidates = candidates
        self.admitted = admitted
        self.projects = projects.filter { $0.environmentID == environmentID }
        self.threads = threads.filter { $0.environmentID == environmentID }
        self.client = client
        self.isCurrent = isCurrent
        self.onMoved = onMoved
    }

    public var isVisible: Bool { allowed && !candidates.isEmpty }

    public var destinationActions: [SettingsMemoryMoveDestinationOption] {
        [.init(id: "user", title: GoatL10n.sourceText("All projects"))]
            + projects.map { .init(id: "project:\($0.id)", title: $0.title) }
            + threads.map { .init(id: "thread:\($0.id)", title: $0.title) }
    }

    public var rows: [SettingsMemoryMoveRow] {
        guard let destination = destinationScope else { return [] }
        return candidates.compactMap { candidate in
            guard candidate.fromScope != destination else { return nil }
            let key = "\(environmentID)|\(destination)|\(candidate.memoryID)|\(candidate.expectedHeads.joined(separator: ","))|\(candidate.expectedScopeVersion)"
            let prior = attempts[candidate.memoryID]
            return SettingsMemoryMoveRow(
                label: GoatL10n.sourceText("Memory \(candidate.memoryID.suffix(8))"),
                candidate: candidate,
                destination: destination,
                attemptKey: key,
                outcome: prior?.key == key ? prior?.outcome : nil
            )
        }
    }

    public var eligibleCount: Int {
        rows.filter { row in
            let current = admitted == nil || admitted?.contains(row.candidate.memoryID) == true
            return Self.canSubmit(outcome: row.outcome, current: current)
        }.count
    }

    public static func canSubmit(outcome: SettingsMemoryMoveOutcome?, current: Bool) -> Bool {
        if case .uncertain(_, nil) = outcome { return true }
        guard current else { return false }
        if case .moved = outcome { return false }
        if case .stale = outcome { return false }
        return true
    }

    public func cancelDestination() {
        destinationScope = nil
        destinationLabel = nil
    }

    public func choose(destinationKey: String) async {
        guard !busy, allowed else { return }
        message = nil
        destinationScope = nil
        destinationLabel = nil

        if destinationKey == "user" {
            destinationScope = .user
            destinationLabel = GoatL10n.sourceText("All projects")
            return
        }
        if let thread = threads.first(where: { "thread:\($0.id)" == destinationKey }) {
            destinationScope = .thread(thread: .init(environmentId: environmentID, threadId: thread.id), projectKey: nil)
            destinationLabel = thread.title
            return
        }
        guard let project = projects.first(where: { "project:\($0.id)" == destinationKey }) else { return }
        busy = true
        defer { busy = false }
        do {
            let binding = try await client.loadLegacyMemoryProjectBinding(
                environmentID: environmentID,
                input: .init(memorySpaceId: memorySpaceID, project: .init(environmentId: environmentID, projectId: project.id))
            )
            guard allowed else { return }
            let key = binding.projectKey ?? binding.repositoryKey ?? project.repositoryGroupingKey.map { .repository(groupingKey: $0) }
            if let key {
                destinationScope = .project(projectKey: key)
                destinationLabel = project.title
            } else {
                message = GoatL10n.sourceText("This project has no memory scope.")
            }
        } catch {
            message = GoatL10n.sourceText("This project has no memory scope.")
        }
    }

    public func submit() async {
        guard eligibleCount > 0, !busy, allowed else { return }
        busy = true
        let currentRows = rows
        var nextAttempts: [String: Attempt] = [:]
        var shouldRefresh = false
        for row in currentRows {
            if let prior = row.outcome {
                nextAttempts[row.candidate.memoryID] = Attempt(key: row.attemptKey, outcome: prior)
            }
            guard allowed else { continue }
            let current = isCurrent(row.candidate)
            guard Self.canSubmit(outcome: row.outcome, current: current) else { continue }
            let opID: String
            if case .uncertain(let existingOpID, _) = row.outcome {
                opID = existingOpID
            } else {
                opID = SettingsMemoryScreenParts.operationID()
            }
            let input = GoatCoreLegacyMemoryMoveInput(
                memorySpaceId: row.candidate.memorySpaceID,
                memoryId: row.candidate.memoryID,
                operationId: opID,
                expectedHeads: row.candidate.expectedHeads,
                expectedScopeVersion: row.candidate.expectedScopeVersion,
                fromScope: row.candidate.fromScope,
                toScope: row.destination
            )
            let request: GoatCoreLegacyMemoryMoveRequest = current ? .move(input) : .receiptFor(input)
            let outcome = await executeMove(request: request, opID: opID, receiptOnly: !current)
            nextAttempts[row.candidate.memoryID] = Attempt(key: row.attemptKey, outcome: outcome)
            if outcome == .moved || outcome == .stale { shouldRefresh = true }
        }
        busy = false
        attempts = nextAttempts
        guard allowed else { return }
        let allMoved = currentRows.allSatisfy { nextAttempts[$0.candidate.memoryID]?.outcome == .moved }
        if allMoved { cancelDestination() }
        if shouldRefresh { onMoved(allMoved) }
    }

    private func executeMove(request: GoatCoreLegacyMemoryMoveRequest, opID: String, receiptOnly: Bool) async -> SettingsMemoryMoveOutcome {
        var code: String?
        do {
            let receipt = try await client.moveLegacyMemory(environmentID: environmentID, request: request)
            if receipt.outcome == "accepted" {
                return receipt.pendingSync ? .uncertain(operationID: opID) : .moved
            }
            code = receipt.failureCode
        } catch let legacy as GoatCoreLegacyMemoryError {
            if legacy.code == .hubUnavailable || legacy.code == .storageFailed {
                return .uncertain(operationID: opID)
            }
            code = legacy.code.rawValue
        } catch let core as GoatCoreError {
            if receiptOnly, case .rpcFailure(let msg) = core, msg.contains("move_receipt_unsupported") {
                return .uncertain(operationID: opID, receiptCheck: .unsupported)
            }
            return .uncertain(operationID: opID)
        } catch {
            return .uncertain(operationID: opID)
        }
        if receiptOnly && code == "move_receipt_missing" {
            return .uncertain(operationID: opID, receiptCheck: .missing)
        }
        if code == "revision_changed" || code == "identity_mismatch" { return .stale }
        return .refused(code: code)
    }
}

public struct SettingsMemoryMoveControlView: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var model: SettingsMemoryMoveViewModel

    public init(model: SettingsMemoryMoveViewModel) { self.model = model }

    public var body: some View {
        if model.isVisible {
            Menu {
                ForEach(model.destinationActions) { action in
                    Button(action.title) {
                        Task { await model.choose(destinationKey: action.id) }
                    }
                }
            } label: {
                Text(GoatL10n.sourceText("Move to…"))
                    .font(.subheadline)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
            }
            .disabled(model.busy)
            .listRowBackground(palette.groupedCard.color)

            if let label = model.destinationLabel {
                SettingsMemoryInlineCopy(GoatL10n.sourceText("Destination: \(label)"))
                SettingsMemoryActionRow(
                    label: model.eligibleCount > 1 ? GoatL10n.sourceText("Move \(model.eligibleCount) memories") : GoatL10n.sourceText("Move memory"),
                    disabled: model.busy || model.eligibleCount == 0
                ) {
                    Task { await model.submit() }
                }
                SettingsMemoryActionRow(label: GoatL10n.sourceText("Cancel move"), disabled: model.busy) {
                    model.cancelDestination()
                }
                ForEach(model.rows) { row in
                    if let outcome = row.outcome {
                        SettingsMemoryInlineCopy((model.rows.count > 1 ? "\(row.label) · " : "") + outcome.message)
                    }
                }
            }
            if let message = model.message {
                SettingsMemoryInlineCopy(message)
            }
        }
    }
}
