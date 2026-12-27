import Foundation
import Observation
import SwiftUI

/// One declared outcome as the plan stores it. The channel and members travel back unchanged on save.
public struct ThreadBoardPlanOutcomeDraft: Identifiable, Sendable, Equatable {
    public let id: String
    public var text: String
    public let channel: String?
    public let members: [String]

    public init(id: String, text: String, channel: String? = nil, members: [String] = []) {
        self.id = id
        self.text = text
        self.channel = channel
        self.members = members
    }
}

/// The board's plan at one revision (goat2-contracts BoardPlan).
public struct ThreadBoardPlanDocument: Sendable, Equatable {
    public let boardID: String
    public let revision: UInt64
    public let goal: ThreadBoardGoal?
    public let outcomes: [ThreadBoardPlanOutcomeDraft]

    public init(boardID: String, revision: UInt64, goal: ThreadBoardGoal?, outcomes: [ThreadBoardPlanOutcomeDraft]) {
        self.boardID = boardID
        self.revision = revision
        self.goal = goal
        self.outcomes = outcomes
    }
}

public enum ThreadBoardPlanError: Error, LocalizedError, Sendable, Equatable {
    /// The plan moved past the revision the edit started from.
    case conflict
    case unreadable

    public var errorDescription: String? {
        switch self {
        case .conflict: return GoatL10n.sourceText("The plan changed. Review it before saving.")
        case .unreadable: return GoatL10n.sourceText("The board plan could not be read. Try again.")
        }
    }
}

/// Plan access of a board service. A service without it shows no plan editor.
public protocol ThreadBoardPlanEditing: Sendable {
    func canEditPlan(boardID: String) async -> Bool
    func readPlan(boardID: String) async throws -> ThreadBoardPlanDocument
    func updatePlan(
        boardID: String,
        expectedRevision: UInt64,
        goal: ThreadBoardGoal?,
        outcomes: [ThreadBoardPlanOutcomeDraft]
    ) async throws -> ThreadBoardPlanDocument
}

/// Edits one plan revision (RN useMobileBoard.ts updatePlan, MobileBoardOverview.tsx addOutcome).
@Observable
@MainActor
public final class ThreadBoardPlanEditorModel: Identifiable {
    public enum Phase: Equatable, Sendable {
        case loading
        case ready
        case failed(String)
    }

    // The host's limits (goat2-board validate_plan, BOARD_PLAN_MAX_OUTCOMES).
    static let goalTitleLimit = 200
    static let goalLineLimit = 500
    static let outcomeTextLimit = 500
    static let outcomeLimit = 64
    static let goalTitleField = "goal.title"
    static let goalLineField = "goal.line"

    public let boardID: String
    public private(set) var phase: Phase = .loading
    public var goalTitle = ""
    public var goalLine = ""
    public var outcomes: [ThreadBoardPlanOutcomeDraft] = []
    public var newOutcomeText = ""
    public private(set) var isSaving = false
    public private(set) var notice: String?
    /// The plan moved and its new revision could not be read yet, so a save would be refused again.
    public private(set) var needsReload = false
    /// What happened elsewhere to a field the person also changed, by outcome id or goal field.
    public private(set) var changedElsewhere: [String: String] = [:]

    @ObservationIgnored private let service: any ThreadBoardPlanEditing
    @ObservationIgnored private let idGenerator: @Sendable () -> String
    @ObservationIgnored private let onSaved: @MainActor (ThreadBoardPlanDocument) -> Void
    private var baseline: ThreadBoardPlanDocument?

    public init(
        boardID: String,
        service: any ThreadBoardPlanEditing,
        idGenerator: @escaping @Sendable () -> String = { UUID().uuidString.lowercased() },
        onSaved: @escaping @MainActor (ThreadBoardPlanDocument) -> Void
    ) {
        self.boardID = boardID
        self.service = service
        self.idGenerator = idGenerator
        self.onSaved = onSaved
    }

    public var isDirty: Bool {
        guard let baseline else { return false }
        return goalTitle != (baseline.goal?.title ?? "")
            || goalLine != (baseline.goal?.summary ?? "")
            || outcomes != baseline.outcomes
            || !newOutcomeText.trimmed.isEmpty
    }

    /// Why the host would refuse this plan, or nil when it can be saved.
    public var problem: String? {
        let title = goalTitle.trimmed
        let line = goalLine.trimmed
        if title.isEmpty != line.isEmpty { return GoatL10n.sourceText("Give the goal both a title and what done looks like.") }
        if title.unicodeScalars.count > Self.goalTitleLimit {
            return GoatL10n.sourceText("Keep the goal title within \(Self.goalTitleLimit) characters.")
        }
        if line.unicodeScalars.count > Self.goalLineLimit {
            return GoatL10n.sourceText("Keep what done looks like within \(Self.goalLineLimit) characters.")
        }
        let kept = Dictionary((baseline?.outcomes ?? []).map { ($0.id, $0.text) }, uniquingKeysWith: { first, _ in first })
        if outcomes.contains(where: { $0.text.trimmed.isEmpty && kept[$0.id] != $0.text }) {
            return GoatL10n.sourceText("Enter text for each outcome, or remove it.")
        }
        if (outcomes.map(\.text) + [newOutcomeText]).contains(where: { $0.unicodeScalars.count > Self.outcomeTextLimit }) {
            return GoatL10n.sourceText("Keep each outcome within \(Self.outcomeTextLimit) characters.")
        }
        if outcomes.count + (newOutcomeText.trimmed.isEmpty ? 0 : 1) > Self.outcomeLimit {
            return GoatL10n.sourceText("A plan holds up to \(Self.outcomeLimit) outcomes.")
        }
        return nil
    }

    public var canSave: Bool { phase == .ready && isDirty && !isSaving && !needsReload && problem == nil }

    /// The line above the form. Why Save is off comes before an older notice, unless the plan must be read again first.
    public var message: String? { needsReload ? notice : (isDirty ? problem : nil) ?? notice }

    public func load() async {
        phase = .loading
        do {
            adopt(try await service.readPlan(boardID: boardID))
            phase = .ready
        } catch is CancellationError {
            return
        } catch {
            phase = .failed(error.localizedDescription)
        }
    }

    public func addOutcome() {
        let text = newOutcomeText.trimmed
        guard !text.isEmpty, outcomes.count < Self.outcomeLimit else { return }
        outcomes.append(ThreadBoardPlanOutcomeDraft(id: idGenerator(), text: text))
        newOutcomeText = ""
    }

    public func removeOutcome(id: String) {
        outcomes.removeAll { $0.id == id }
    }

    @discardableResult
    public func save() async -> Bool {
        guard canSave, let baseline else { return false }
        addOutcome()
        isSaving = true
        notice = nil
        defer { isSaving = false }
        let title = goalTitle.trimmed
        let line = goalLine.trimmed
        let before = Dictionary(baseline.outcomes.map { ($0.id, $0.text) }, uniquingKeysWith: { first, _ in first })
        let sent = outcomes.map { item in
            guard before[item.id] != item.text else { return item }
            var next = item
            next.text = item.text.trimmed
            return next
        }
        do {
            let saved = try await service.updatePlan(
                boardID: boardID,
                expectedRevision: baseline.revision,
                goal: title.isEmpty ? nil : ThreadBoardGoal(title: title, summary: line),
                outcomes: sent
            )
            adopt(saved)
            onSaved(saved)
            return true
        } catch ThreadBoardPlanError.conflict {
            await reviewLatest()
        } catch is CancellationError {
            return false
        } catch {
            notice = error.localizedDescription
        }
        return false
    }

    /// Reads the plan that won and puts the person's edits on top of it. Nothing is saved until they save again.
    public func reviewLatest() async {
        guard let base = baseline else { return }
        notice = ThreadBoardPlanError.conflict.localizedDescription
        needsReload = true
        guard let latest = try? await service.readPlan(boardID: boardID) else { return }
        changedElsewhere = Self.changes(base: base, title: goalTitle, line: goalLine, edited: outcomes, latest: latest)
        if goalTitle == (base.goal?.title ?? "") { goalTitle = latest.goal?.title ?? "" }
        if goalLine == (base.goal?.summary ?? "") { goalLine = latest.goal?.summary ?? "" }
        outcomes = Self.rebase(base: base.outcomes, edited: outcomes, latest: latest.outcomes)
        baseline = latest
        needsReload = false
    }

    private static func changes(
        base: ThreadBoardPlanDocument,
        title: String,
        line: String,
        edited: [ThreadBoardPlanOutcomeDraft],
        latest: ThreadBoardPlanDocument
    ) -> [String: String] {
        var changes: [String: String] = [:]
        func compare(_ field: String, _ old: String, _ mine: String, _ theirs: String?) {
            guard mine != old, theirs != old, theirs != mine else { return }
            changes[field] = theirs.flatMap { $0.isEmpty ? nil : GoatL10n.sourceText("Changed elsewhere to “\($0)”.") } ?? GoatL10n.sourceText("Removed elsewhere.")
        }
        compare(goalTitleField, base.goal?.title ?? "", title, latest.goal?.title ?? "")
        compare(goalLineField, base.goal?.summary ?? "", line, latest.goal?.summary ?? "")
        let theirs = Dictionary(latest.outcomes.map { ($0.id, $0.text) }, uniquingKeysWith: { first, _ in first })
        let mine = Dictionary(edited.map { ($0.id, $0.text) }, uniquingKeysWith: { first, _ in first })
        for item in base.outcomes {
            if let own = mine[item.id] { compare(item.id, item.text, own, theirs[item.id]) }
            else if let text = theirs[item.id], text != item.text { changes[item.id] = GoatL10n.sourceText("You removed this. It was changed elsewhere.") }
        }
        return changes
    }

    /// Keeps every change made elsewhere and every change the person made. An outcome one side edited and the other
    /// removed stays. When both edited one field the person's text stays and `changedElsewhere` shows the other.
    static func rebase(
        base: [ThreadBoardPlanOutcomeDraft],
        edited: [ThreadBoardPlanOutcomeDraft],
        latest: [ThreadBoardPlanOutcomeDraft]
    ) -> [ThreadBoardPlanOutcomeDraft] {
        let baseText = Dictionary(base.map { ($0.id, $0.text) }, uniquingKeysWith: { first, _ in first })
        let mine = Dictionary(edited.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        let latestIDs = Set(latest.map(\.id))
        let merged = latest.compactMap { item -> ThreadBoardPlanOutcomeDraft? in
            guard let own = mine[item.id] else {
                return baseText[item.id] == item.text ? nil : item
            }
            guard own.text != baseText[item.id] else { return item }
            var next = item
            next.text = own.text
            return next
        }
        return merged + edited.filter { !latestIDs.contains($0.id) && baseText[$0.id] != $0.text }
    }

    private func adopt(_ plan: ThreadBoardPlanDocument) {
        baseline = plan
        goalTitle = plan.goal?.title ?? ""
        goalLine = plan.goal?.summary ?? ""
        outcomes = plan.outcomes
        needsReload = false
        changedElsewhere = [:]
    }
}

private extension String {
    var trimmed: String { trimmingCharacters(in: .whitespacesAndNewlines) }
}

/// The plan editor sheet, opened from the Board header.
struct ThreadBoardPlanEditorView: View {
    @Environment(\.locale) private var locale
    @Environment(\.goatPalette) private var palette
    @Environment(\.dismiss) private var dismiss
    @Bindable var model: ThreadBoardPlanEditorModel
    @State private var confirmsDiscard = false

    var body: some View {
        NavigationStack {
            content
                .background(palette.screen.color.ignoresSafeArea())
                .navigationTitle(GoatL10n.sourceText("Edit plan", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                #if os(iOS)
                .navigationBarTitleDisplayMode(.inline)
                #endif
                .toolbar {
                    ToolbarItem(placement: .principal) {
                        Text(GoatL10n.sourceText("Edit plan", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                            .font(GoatTokens.Typography.headerTitle)
                            .foregroundStyle(palette.foreground.color)
                    }
                    ToolbarItem(placement: .cancellationAction) {
                        Button(GoatL10n.sourceText("Cancel", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))) {
                            if model.isDirty { confirmsDiscard = true } else { dismiss() }
                        }
                        .tint(palette.foreground.color)
                        .disabled(model.isSaving)
                    }
                    ToolbarItem(placement: .confirmationAction) {
                        Button(model.isSaving ? GoatL10n.sourceText("Saving…", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)) : GoatL10n.sourceText("Save", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))) {
                            Task { if await model.save() { dismiss() } }
                        }
                        .tint(palette.foreground.color)
                        .disabled(!model.canSave)
                    }
                }
        }
        .interactiveDismissDisabled(model.isDirty || model.isSaving)
        .task { if model.phase == .loading { await model.load() } }
        .alert(GoatL10n.sourceText("Discard your changes?", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)), isPresented: $confirmsDiscard) {
            Button(GoatL10n.sourceText("Discard", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)), role: .destructive) { dismiss() }
            Button(GoatL10n.sourceText("Keep editing", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)), role: .cancel) { }
        } message: {
            Text(GoatL10n.sourceText("The plan stays as it was.", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
        }
    }

    @ViewBuilder private var content: some View {
        switch model.phase {
        case .loading:
            GoatLoadingSkeletonView(label: GoatL10n.sourceText("Loading plan", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)), rowCount: 3)
        case .failed(let message):
            GoatErrorStateView(
                symbolName: "rectangle.3.group",
                title: GoatL10n.sourceText("Plan unavailable", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)),
                message: message,
                onRetry: { Task { await model.load() } }
            )
        case .ready:
            ScrollView {
                VStack(alignment: .leading, spacing: GoatTokens.Layout.sectionSpacing) {
                    if let message = model.message { noticeRow(message) }
                    goalCard
                    outcomesCard
                }
                .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
                .padding(.vertical, 12)
                .disabled(model.isSaving)
            }
            .scrollDismissesKeyboard(.interactively)
        }
    }

    private func noticeRow(_ message: String) -> some View {
        HStack(spacing: 8) {
            Text(message)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foreground.color)
                .frame(maxWidth: .infinity, alignment: .leading)
            if model.needsReload {
                Button(GoatL10n.sourceText("Try again", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))) { Task { await model.reviewLatest() } }
                    .buttonStyle(.plain)
                    .font(GoatTokens.Typography.pill)
                    .foregroundStyle(palette.foreground.color)
                    .goatMinTouchTarget()
            }
        }
        .accessibilityElement(children: .contain)
    }

    private var goalCard: some View {
        VStack(alignment: .leading, spacing: 0) {
            label(GoatL10n.sourceText("Goal", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
            field(GoatL10n.sourceText("Goal title", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)), text: $model.goalTitle)
            elsewhere(ThreadBoardPlanEditorModel.goalTitleField)
            hairline
            field(GoatL10n.sourceText("What done looks like", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)), text: $model.goalLine)
            elsewhere(ThreadBoardPlanEditorModel.goalLineField)
        }
        .goatCardStyle(palette, radius: GoatTokens.Radius.pairingCard)
    }

    private var outcomesCard: some View {
        VStack(alignment: .leading, spacing: 0) {
            label(GoatL10n.sourceText("Outcomes", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
            ForEach($model.outcomes) { $outcome in
                HStack(spacing: 0) {
                    field(GoatL10n.sourceText("Outcome", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)), text: $outcome.text)
                    Button { model.removeOutcome(id: outcome.id) } label: {
                        Image(systemName: "minus.circle")
                            .font(.system(size: 16, weight: .medium))
                            .foregroundStyle(palette.iconMuted.color)
                            .goatMinTouchTarget()
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(GoatL10n.sourceText("Remove outcome \(outcome.text)", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                    .padding(.trailing, 4)
                }
                elsewhere(outcome.id)
                hairline
            }
            HStack(spacing: 0) {
                field(GoatL10n.sourceText("Add outcome", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)), text: $model.newOutcomeText)
                Button { model.addOutcome() } label: {
                    Image(systemName: "plus.circle")
                        .font(.system(size: 16, weight: .medium))
                        .foregroundStyle(palette.foreground.color)
                        .goatMinTouchTarget()
                }
                .buttonStyle(.plain)
                .disabled(!canAdd)
                .opacity(canAdd ? 1 : 0.45)
                .accessibilityLabel(GoatL10n.sourceText("Add outcome", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                .padding(.trailing, 4)
            }
        }
        .goatCardStyle(palette, radius: GoatTokens.Radius.pairingCard)
    }

    private var canAdd: Bool {
        !model.newOutcomeText.trimmed.isEmpty && model.outcomes.count < ThreadBoardPlanEditorModel.outcomeLimit
    }

    private func label(_ title: String) -> some View {
        Text(title)
            .font(GoatTokens.Typography.badge)
            .foregroundStyle(palette.foregroundMuted.color)
            .padding(.horizontal, GoatTokens.Layout.cardPadding)
            .padding(.top, GoatTokens.Layout.cardPadding)
    }

    @ViewBuilder private func elsewhere(_ field: String) -> some View {
        if let change = model.changedElsewhere[field] {
            Text(change)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foregroundMuted.color)
                .padding(.horizontal, GoatTokens.Layout.cardPadding)
                .padding(.bottom, 10)
        }
    }

    private func field(_ title: String, text: Binding<String>) -> some View {
        TextField(title, text: text, prompt: Text(title).foregroundStyle(palette.foregroundMuted.color), axis: .vertical)
            .textFieldStyle(.plain)
            .font(GoatTokens.Typography.body)
            .foregroundStyle(palette.foreground.color)
            .lineLimit(1...6)
            .padding(.horizontal, GoatTokens.Layout.cardPadding)
            .padding(.vertical, 10)
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .accessibilityLabel(title)
    }

    private var hairline: some View {
        Rectangle()
            .fill(palette.hairlineColor)
            .frame(height: GoatTokens.Layout.hairlineWidth)
            .padding(.leading, GoatTokens.Layout.cardPadding)
    }
}
