import SwiftUI

/// Native SwiftUI port of RN `NoteConflictRouteScreen` (`apps/mobile/src/features/notes/NoteConflictRouteScreen.tsx`):
/// compares the phone's pending edit against the hub's current document and resolves with `"Use theirs"` or `"Keep mine"`.
public struct NoteConflictView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    private let environmentID: String
    private let path: String
    private let client: any GoatCoreClientProtocol
    private let outbox: GoatNotesOutboxStore
    private let onDone: () -> Void

    @State private var entry: GoatNoteOutboxEntry?
    @State private var isResolving = false
    @State private var errorMessage: String?

    public init(
        environmentID: String,
        path: String,
        client: any GoatCoreClientProtocol,
        outbox: GoatNotesOutboxStore? = nil,
        onDone: @escaping () -> Void
    ) {
        self.environmentID = environmentID
        self.path = path
        self.client = client
        let resolvedOutbox = outbox ?? GoatNotesOutboxStore.forClient(client)
        self.outbox = resolvedOutbox
        self.onDone = onDone
        _entry = State(initialValue: resolvedOutbox.entry(environmentID: environmentID, path: path))
    }

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    private var isDark: Bool {
        RNWorkspaceSurfaces.isDark(palette)
    }

    private var dangerSurface: Color {
        isDark ? GoatHexColor(hex: 0x3A1E22).color : GoatHexColor(hex: 0xFBECEF).color
    }

    public var body: some View {
        Group {
            if let entry, let current = entry.conflictCurrent {
                let diff = NoteConflictDiff.diff(phone: entry.body, hub: current.body)
                VStack(spacing: 0) {
                    ScrollView {
                        VStack(alignment: .leading, spacing: 14) {
                            VStack(alignment: .leading, spacing: 4) {
                                Text(NotesL10n.conflictLegend(locale: effectiveLocale))
                                    .font(.system(size: 14, weight: .regular))
                                    .foregroundStyle(palette.foregroundMuted.color)
                                Text(NotesL10n.conflictKeepMineWarning(wholeBlock: diff.wholeBlock, locale: effectiveLocale))
                                    .font(GoatTokens.Typography.caption)
                                    .foregroundStyle(palette.foregroundMuted.color)
                            }

                            versionCard(
                                title: NotesL10n.onThisPhone(locale: effectiveLocale),
                                status: entry.status.localizedLabel(locale: effectiveLocale),
                                lines: diff.phone
                            )
                            versionCard(
                                title: NotesL10n.onTheHub(locale: effectiveLocale),
                                status: current.status.localizedLabel(locale: effectiveLocale),
                                lines: diff.hub
                            )
                        }
                        .padding(GoatTokens.Layout.screenHorizontalPadding)
                        .padding(.bottom, 20)
                    }
                    .scrollIndicators(.hidden)

                    VStack(spacing: 10) {
                        if let errorMessage {
                            Text(errorMessage)
                                .font(.system(size: 13, weight: .medium))
                                .foregroundStyle(palette.danger.color)
                                .frame(maxWidth: .infinity, alignment: .leading)
                                .padding(12)
                                .background(
                                    RoundedRectangle(cornerRadius: 12, style: .continuous)
                                        .fill(dangerSurface)
                                )
                        }

                        HStack(spacing: 10) {
                            Button {
                                resolveTheirs()
                            } label: {
                                Text(NotesL10n.useTheirs(locale: effectiveLocale))
                                    .font(.system(size: 15, weight: .semibold))
                                    .foregroundStyle(palette.foreground.color)
                                    .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget)
                                    .background(
                                        RoundedRectangle(cornerRadius: 12, style: .continuous)
                                            .fill(palette.card.color)
                                    )
                                    .overlay(
                                        RoundedRectangle(cornerRadius: 12, style: .continuous)
                                            .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                                    )
                            }
                            .buttonStyle(GoatPlainChromeButtonStyle())
                            .disabled(isResolving)

                            Button {
                                Task { await resolveMine(entry: entry, current: current) }
                            } label: {
                                Text(isResolving
                                    ? NotesL10n.saving(locale: effectiveLocale)
                                    : NotesL10n.keepMine(locale: effectiveLocale))
                                    .font(.system(size: 15, weight: .semibold))
                                    .foregroundStyle(palette.primaryForeground.color)
                                    .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget)
                                    .background(
                                        RoundedRectangle(cornerRadius: 12, style: .continuous)
                                            .fill(palette.primary.color)
                                    )
                            }
                            .buttonStyle(GoatPlainChromeButtonStyle())
                            .disabled(isResolving || !client.canEditNotes(environmentID: environmentID))
                        }
                    }
                    .padding(GoatTokens.Layout.screenHorizontalPadding)
                    .background(palette.sheet.color)
                }
            } else {
                ScrollView {
                    VStack(alignment: .leading, spacing: 12) {
                        Text(NotesL10n.noUnresolvedConflictTitle(locale: effectiveLocale))
                            .font(.system(size: 17, weight: .bold))
                            .foregroundStyle(palette.foreground.color)
                        Text(NotesL10n.noUnresolvedConflictDetail(locale: effectiveLocale))
                            .font(GoatTokens.Typography.body)
                            .foregroundStyle(palette.foregroundMuted.color)
                        Button(action: onDone) {
                            Text(GoatL10n.string(.actionBack, locale: effectiveLocale))
                                .font(.system(size: 15, weight: .semibold))
                                .foregroundStyle(palette.primaryForeground.color)
                                .padding(.horizontal, 18)
                                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                                .background(
                                    RoundedRectangle(cornerRadius: 12, style: .continuous)
                                        .fill(palette.primary.color)
                                )
                        }
                        .buttonStyle(GoatPlainChromeButtonStyle())
                    }
                    .padding(18)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(
                        RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous)
                            .fill(palette.card.color)
                    )
                    .overlay(
                        RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous)
                            .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                    )
                    .padding(GoatTokens.Layout.screenHorizontalPadding)
                }
            }
        }
        #if os(iOS)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .background(palette.sheet.color.ignoresSafeArea())
        .navigationTitle(NotesL10n.compareVersions(locale: effectiveLocale))
    }

    private func versionCard(title: String, status: String, lines: [NoteDiffLine]) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            Text("\(title) · \(status)")
                .font(.system(size: 15, weight: .bold))
                .foregroundStyle(palette.foreground.color)
                .padding(.horizontal, 12)
                .padding(.vertical, 10)
                .frame(maxWidth: .infinity, alignment: .leading)
                .overlay(alignment: .bottom) {
                    Rectangle().fill(palette.border.color).frame(height: GoatTokens.Layout.borderWidth)
                }

            VStack(alignment: .leading, spacing: 2) {
                if lines.isEmpty {
                    Text(NotesL10n.emptyNote(locale: effectiveLocale))
                        .font(GoatTokens.Typography.body)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .padding(.horizontal, 12)
                        .padding(.vertical, 8)
                } else {
                    ForEach(lines) { line in
                        let prefix: String = switch line.kind {
                        case .added: "+ "
                        case .removed: "− "
                        case .context: "  "
                        }
                        let tint: Color = switch line.kind {
                        case .added: palette.diffAddSurface.color
                        case .removed: palette.diffRemoveSurface.color
                        case .context: .clear
                        }
                        let foreground: Color = switch line.kind {
                        case .added: palette.diffAddForeground.color
                        case .removed: palette.diffRemoveForeground.color
                        case .context: palette.foreground.color
                        }
                        Text(prefix + line.text)
                            .font(.system(size: 13, weight: .regular, design: .monospaced))
                            .foregroundStyle(foreground)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(.horizontal, 12)
                            .padding(.vertical, 2)
                            .background(tint)
                    }
                }
            }
            .padding(.vertical, 8)
        }
        .background(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .fill(palette.card.color)
        )
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
    }

    enum ResolutionOutcome: Equatable, Sendable {
        case resolved
        case conflicted(GoatNoteOutboxEntry, message: String)
        case failed(entry: GoatNoteOutboxEntry?, message: String)
    }

    static func performResolveTheirs(
        environmentID: String,
        path: String,
        outbox: GoatNotesOutboxStore
    ) {
        do {
            _ = try outbox.resolveConflict(
                environmentID: environmentID,
                path: path,
                keepMine: false,
                newBaseRevision: nil
            )
        } catch {
            _ = try? outbox.removeNoteOutbox(environmentID: environmentID, path: path)
        }
    }

    static func performResolveMine(
        environmentID: String,
        path: String,
        entry: GoatNoteOutboxEntry,
        current: GoatNoteDocument,
        client: any GoatCoreClientProtocol,
        outbox: GoatNotesOutboxStore
    ) async -> ResolutionOutcome {
        let inFlightEntry: GoatNoteOutboxEntry
        var clearedConflict = false
        do {
            let clientRevoked = (try? client.isNotesEnvironmentRevoked(environmentID: environmentID)) == true
            let outboxRevoked = try outbox.isRevokedEnv(environmentID: environmentID)
            if clientRevoked || outboxRevoked {
                return .failed(entry: nil, message: "This hub was revoked. Re-pair to resolve note conflicts.")
            }
            let liveEntry = outbox.entry(environmentID: environmentID, path: path)
            if liveEntry?.isConflict == true {
                _ = try outbox.resolveConflict(
                    environmentID: environmentID,
                    path: path,
                    keepMine: true,
                    newBaseRevision: current.revision
                )
                clearedConflict = true
            } else if liveEntry == nil {
                return .failed(entry: nil, message: "No unresolved conflict.")
            }
            inFlightEntry = try outbox.markInFlight(environmentID: environmentID, path: path)
        } catch {
            if clearedConflict {
                _ = try? outbox.markConflict(environmentID: environmentID, path: path, remote: current)
            }
            return .failed(entry: outbox.entry(environmentID: environmentID, path: path) ?? entry, message: error.localizedDescription)
        }

        do {
            let outcome = try await client.writeNote(
                environmentID: environmentID,
                path: path,
                body: inFlightEntry.body,
                status: inFlightEntry.status,
                baseRevision: current.revision
            )
            switch outcome {
            case .saved(let doc):
                let trimmedRev = doc.revision?.trimmingCharacters(in: .whitespacesAndNewlines)
                do {
                    let remaining: GoatNoteOutboxEntry?
                    if let realRev = trimmedRev, !realRev.isEmpty {
                        remaining = try outbox.ack(
                            environmentID: environmentID,
                            path: path,
                            sentUpdatedAtMs: inFlightEntry.localUpdatedAtMs,
                            newRevision: realRev
                        )
                    } else {
                        let live = outbox.entry(environmentID: environmentID, path: path)
                        if live == nil || live?.localUpdatedAtMs == inFlightEntry.localUpdatedAtMs {
                            _ = try outbox.removeNoteOutbox(environmentID: environmentID, path: path)
                            remaining = nil
                        } else {
                            remaining = live
                        }
                    }
                    if let remaining {
                        return .failed(entry: remaining, message: "A newer local edit is still pending save.")
                    }
                    return .resolved
                } catch {
                    return .failed(entry: outbox.entry(environmentID: environmentID, path: path), message: error.localizedDescription)
                }
            case .conflict(let newer):
                let msg = "The hub changed again while saving. Review the latest version."
                do {
                    let updated = try outbox.markConflict(
                        environmentID: environmentID,
                        path: path,
                        remote: newer
                    )
                    return .conflicted(updated, message: msg)
                } catch {
                    return .failed(entry: outbox.entry(environmentID: environmentID, path: path), message: error.localizedDescription)
                }
            }
        } catch {
            let isRevoked = (try? client.isNotesEnvironmentRevoked(environmentID: environmentID)) == true
                || (try? outbox.isRevokedEnv(environmentID: environmentID)) == true
            if isRevoked {
                return .failed(entry: nil, message: "This hub was revoked. Re-pair to resolve note conflicts.")
            }
            do {
                let restored = try outbox.markConflict(
                    environmentID: environmentID,
                    path: path,
                    remote: current
                )
                return .failed(entry: restored, message: error.localizedDescription)
            } catch let markError {
                return .failed(
                    entry: outbox.entry(environmentID: environmentID, path: path),
                    message: "\(error.localizedDescription) (\(markError.localizedDescription))"
                )
            }
        }
    }

    private func resolveTheirs() {
        Self.performResolveTheirs(environmentID: environmentID, path: path, outbox: outbox)
        entry = nil
        onDone()
    }

    private func resolveMine(entry: GoatNoteOutboxEntry, current: GoatNoteDocument) async {
        isResolving = true
        errorMessage = nil
        defer { isResolving = false }
        switch await Self.performResolveMine(
            environmentID: environmentID,
            path: path,
            entry: entry,
            current: current,
            client: client,
            outbox: outbox
        ) {
        case .resolved:
            self.entry = nil
            onDone()
        case .conflicted(let updated, let message):
            self.entry = updated
            errorMessage = message
        case .failed(let restored, let message):
            if let restored { self.entry = restored }
            errorMessage = message
        }
    }
}

/// Stateful route host for `.noteConflict(params)`.
public struct NoteConflictRouteScreen: View {
    private let workspace: WorkspaceViewModel
    private let environmentID: String
    private let path: String

    public init(params: GoatRouteParams, workspace: WorkspaceViewModel) {
        self.workspace = workspace
        self.environmentID = params["environmentId"] ?? ""
        self.path = params["path"] ?? ""
    }

    public var body: some View {
        NoteConflictView(
            environmentID: environmentID,
            path: path,
            client: workspace.client,
            onDone: { workspace.navigator.goBack() }
        )
    }
}
