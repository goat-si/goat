import SwiftUI

/// Web `ProjectMoveDialog`: the projects of the thread's computer. A refusal stays in the sheet, so another project can be picked.
struct ThreadProjectMoveSheet: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let thread: ThreadSummary
    let client: any GoatCoreClientProtocol
    let onClose: () -> Void
    let onMoved: () async -> Void
    @State private var projects: [NewTaskProjectOption]?
    @State private var loadError: String?
    @State private var moveError: String?
    @State private var movingTo: Target?
    @State private var query = ""

    private struct Target: Equatable { let projectID: String? }

    var body: some View {
        let language = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        VStack(spacing: 0) {
            ThreadOrganizeSheetHeader(
                title: ThreadProjectMove.Copy.title(language), subtitle: thread.title,
                closeLabel: GoatL10n.string(.actionClose, locale: language), onClose: onClose
            )
            if let blocked = ThreadProjectMove.blockedReason(thread, language) {
                note(blocked).padding(.top, 8)
                Spacer(minLength: 0)
            } else {
                ThreadsSearchField(text: $query, placeholder: ThreadProjectMove.Copy.search(language))
                list(language)
                if let moveError {
                    note(moveError, color: palette.danger.color).padding(.top, 10).accessibilityAddTraits(.isStaticText)
                }
                note(ThreadProjectMove.Copy.note(language)).padding(.vertical, 10)
            }
        }
        .background(RNWorkspaceSurfaces.listCanvas(for: palette).color.ignoresSafeArea())
        .task { await load() }
        .presentationDetents([.medium, .large])
    }

    private func list(_ language: Locale) -> some View {
        let isSearching = !query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        let targets = ThreadProjectMove.targets(in: projects ?? [], query: query)
        return List {
            if !isSearching {
                row(nil, ThreadProjectMove.Copy.none(language), ThreadProjectMove.Copy.noneDetail(language))
            }
            ForEach(targets) { row($0.id, $0.title, $0.workspaceRoot) }
            if let loadError {
                message(loadError)
            } else if projects == nil {
                message(ThreadProjectMove.Copy.loading(language))
            } else if targets.isEmpty, isSearching {
                message(ThreadProjectMove.Copy.noMatch(language))
            }
        }
        .listStyle(.plain)
        .scrollContentBackground(.hidden)
    }

    private func row(_ projectID: String?, _ title: String, _ detail: String) -> some View {
        let isCurrent = thread.projectID == (projectID ?? "")
        return Button { move(to: projectID) } label: {
            HStack(spacing: 8) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(title).font(.body).foregroundStyle(palette.foreground.color).lineLimit(1)
                    if !detail.isEmpty {
                        Text(detail).font(.footnote).foregroundStyle(palette.foregroundMuted.color).lineLimit(1).truncationMode(.middle)
                    }
                }
                Spacer(minLength: 8)
                if movingTo == Target(projectID: projectID) {
                    ProgressView()
                } else if isCurrent {
                    Image(systemName: "checkmark").font(.system(size: 15, weight: .medium)).foregroundStyle(palette.foreground.color)
                }
            }
            .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(movingTo != nil)
        .accessibilityAddTraits(isCurrent ? .isSelected : [])
        .listRowInsets(EdgeInsets(
            top: 0, leading: GoatTokens.Layout.screenHorizontalPadding, bottom: 0, trailing: GoatTokens.Layout.screenHorizontalPadding
        ))
        .listRowBackground(Color.clear)
    }

    private func message(_ text: String) -> some View {
        Text(text)
            .font(.subheadline)
            .foregroundStyle(palette.foregroundMuted.color)
            .listRowInsets(ThreadOrganizeSheetHeader.rowInsets)
            .listRowSeparator(.hidden)
            .listRowBackground(Color.clear)
    }

    private func note(_ text: String, color: Color? = nil) -> some View {
        Text(text)
            .font(.footnote)
            .foregroundStyle(color ?? palette.foregroundMuted.color)
            .frame(maxWidth: .infinity, alignment: .leading)
            .fixedSize(horizontal: false, vertical: true)
            .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
    }

    private func load() async {
        guard projects == nil else { return }
        do {
            guard let machines = client as? any GoatCoreNewTaskFleetClient else {
                throw GoatCoreError.coreBindingNotAttached(operation: "openFleetMachine")
            }
            projects = try await machines.openFleetMachine(environmentId: thread.machineID)
        } catch is CancellationError {
        } catch {
            loadError = GoatCoreError.userFacingMessage(for: error, fallback: ThreadOrganizeCopy.tryAgain)
        }
    }

    /// Also for the project the thread is in. That takes along side chats an earlier move left behind.
    private func move(to projectID: String?) {
        guard movingTo == nil, let moving = client as? any ThreadProjectMoveClient else { return }
        movingTo = Target(projectID: projectID)
        moveError = nil
        Task {
            do {
                try await moving.setThreadProject(threadID: thread.id, projectID: projectID)
                onClose()
                await onMoved()
            } catch {
                moveError = GoatCoreError.userFacingMessage(for: error, fallback: ThreadProjectMove.Copy.failed(GoatL10n.activeLocale))
                movingTo = nil
            }
        }
    }
}
