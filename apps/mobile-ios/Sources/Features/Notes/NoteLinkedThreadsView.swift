import SwiftUI

/// What a linked thread card shows (RN `noteThreadPresentation` and `NoteLinkedThread.tsx`).
struct NoteLinkedThreadPresentation: Equatable {
    let label: String
    let status: String
    let summary: String?
    /// Nil when the thread's machine is not one this phone knows; the card then has no "Open thread".
    let destination: GoatThreadRef?

    @MainActor
    static func make(
        link: GoatNoteThreadLink,
        hubEnvironmentID: String,
        machines: [MachineSummary],
        threads: [ThreadSummary],
        locale: Locale = GoatL10n.activeLocale
    ) -> NoteLinkedThreadPresentation {
        let destination = environmentID(for: link, hubEnvironmentID: hubEnvironmentID, machines: machines).map { environmentID in
            resolve(link.threadID, on: environmentID, machines: machines, threads: threads)
        }
        let title = destination.flatMap { ref in
            threads.first { $0.id == ref.threadId && $0.machineID == ref.environmentId }?.title
                .trimmingCharacters(in: .whitespacesAndNewlines)
        }
        let status = link.lastResult.map { result in
            let run = NotesL10n.runState(result.runStatus, locale: locale)
            let outcome = result.outcome.map { NotesL10n.runState($0, locale: locale) } ?? NotesL10n.noResultReported(locale: locale)
            return run == outcome ? run : "\(run) · \(outcome)"
        }
        return NoteLinkedThreadPresentation(
            label: "\(title.flatMap { $0.isEmpty ? nil : $0 } ?? NotesL10n.linkedThread(locale: locale)) · \(link.host ?? NotesL10n.thisHub(locale: locale))",
            status: status ?? NotesL10n.noResultYet(locale: locale),
            summary: link.lastResult?.summary,
            destination: destination
        )
    }

    /// The link names its machine by label. Two machines with the same name are not guessed between.
    private static func environmentID(for link: GoatNoteThreadLink, hubEnvironmentID: String, machines: [MachineSummary]) -> String? {
        guard let host = link.host else { return hubEnvironmentID }
        if machines.contains(where: { $0.id == host }) { return host }
        let named = machines.filter { $0.name == host }
        return named.count == 1 ? named[0].id : nil
    }

    /// Only threads of that machine are considered, so the same thread id elsewhere cannot be opened by mistake.
    @MainActor
    private static func resolve(
        _ threadID: String, on environmentID: String, machines: [MachineSummary], threads: [ThreadSummary]
    ) -> GoatThreadRef {
        let machineNames = Set(machines.filter { $0.id == environmentID }.map(\.name))
        let local = threads.filter { $0.machineID == environmentID || machineNames.contains($0.machineID) }
        if case .resolved(let ref) = WorkspaceViewModel.resolveLinkedThread(
            threadID: threadID, currentEnvironmentID: environmentID, threads: local, machines: machines
        ) {
            return ref
        }
        return GoatThreadRef(environmentId: environmentID, threadId: threadID)
    }
}

/// The threads started from a note, below its actions (RN `NoteRouteScreen.tsx:539-545`).
struct NoteLinkedThreadsView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let links: [GoatNoteThreadLink]
    let environmentID: String
    let workspace: WorkspaceViewModel?

    var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        VStack(spacing: 10) {
            ForEach(links) { link in
                card(
                    NoteLinkedThreadPresentation.make(
                        link: link,
                        hubEnvironmentID: environmentID,
                        machines: workspace?.machines ?? [],
                        threads: workspace?.threads ?? [],
                        locale: effectiveLocale
                    ),
                    locale: effectiveLocale
                )
            }
        }
    }

    private func card(_ thread: NoteLinkedThreadPresentation, locale: Locale) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(thread.label)
                .font(.system(size: 15, weight: .semibold))
                .foregroundStyle(palette.foreground.color)
            Text(thread.status)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foregroundMuted.color)
            if let summary = thread.summary {
                Text(summary)
                    .goatFont(.body)
                    .foregroundStyle(palette.foreground.color)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if let workspace, let destination = thread.destination, workspace.navigator.canOpen(.thread) {
                NoteSecondaryButton(title: NotesL10n.openThread(locale: locale)) {
                    workspace.navigator.openLinkedThread(destination)
                }
                .accessibilityLabel("\(NotesL10n.openThread(locale: locale)), \(thread.label)")
            }
        }
        .padding(16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(
            RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous)
                .fill(palette.card.color)
        )
        .overlay(
            RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
    }
}

/// The neutral full-width button of the note screen.
struct NoteSecondaryButton: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.isEnabled) private var isEnabled
    let title: String
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Text(title)
                .font(.system(size: 15, weight: .medium))
                .foregroundStyle(isEnabled ? palette.foreground.color : palette.foregroundMuted.color)
                .multilineTextAlignment(.center)
                .padding(.horizontal, 12)
                .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget)
                .background(
                    RoundedRectangle(cornerRadius: 12, style: .continuous)
                        .fill(palette.groupedCard.color)
                )
                .overlay(
                    RoundedRectangle(cornerRadius: 12, style: .continuous)
                        .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                )
        }
        .buttonStyle(GoatPlainChromeButtonStyle())
    }
}
