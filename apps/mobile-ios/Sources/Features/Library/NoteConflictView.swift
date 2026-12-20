import SwiftUI

/// Native SwiftUI port of RN `NoteConflictRouteScreen` (`apps/mobile/src/features/notes/NoteConflictRouteScreen.tsx`):
/// compares the phone's pending edit against the hub's current document and resolves with `"Use theirs"` or `"Keep mine"`.
public struct NoteConflictView: View {
    @Environment(\.goatPalette) private var palette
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
        outbox: GoatNotesOutboxStore = .shared,
        onDone: @escaping () -> Void
    ) {
        self.environmentID = environmentID
        self.path = path
        self.client = client
        self.outbox = outbox
        self.onDone = onDone
        _entry = State(initialValue: outbox.entry(environmentID: environmentID, path: path))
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
                                Text("+ Added on this phone · − Removed from the hub version")
                                    .font(.system(size: 14, weight: .regular))
                                    .foregroundStyle(palette.foregroundMuted.color)
                                Text(
                                    "Keep mine can conflict again if the hub changes."
                                        + (diff.wholeBlock ? " Large note: highlighting whole versions." : "")
                                )
                                .font(GoatTokens.Typography.caption)
                                .foregroundStyle(palette.foregroundMuted.color)
                            }

                            versionCard(
                                title: "On this phone",
                                status: entry.status.label,
                                lines: diff.phone
                            )
                            versionCard(
                                title: "On the hub",
                                status: current.status.label,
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
                                Text("Use theirs")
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
                                Text(isResolving ? "Saving…" : "Keep mine")
                                    .font(.system(size: 15, weight: .semibold))
                                    .foregroundStyle(palette.primaryForeground.color)
                                    .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget)
                                    .background(
                                        RoundedRectangle(cornerRadius: 12, style: .continuous)
                                            .fill(palette.primary.color)
                                    )
                            }
                            .buttonStyle(GoatPlainChromeButtonStyle())
                            .disabled(isResolving || !client.canEditNotes)
                        }
                    }
                    .padding(GoatTokens.Layout.screenHorizontalPadding)
                    .background(palette.sheet.color)
                }
            } else {
                ScrollView {
                    VStack(alignment: .leading, spacing: 12) {
                        Text("No unresolved conflict")
                            .font(.system(size: 17, weight: .bold))
                            .foregroundStyle(palette.foreground.color)
                        Text("This note has no unresolved conflict.")
                            .font(GoatTokens.Typography.body)
                            .foregroundStyle(palette.foregroundMuted.color)
                        Button(action: onDone) {
                            Text("Back")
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
        .navigationTitle("Compare versions")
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
                    Text("Empty note")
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

    private func resolveTheirs() {
        outbox.remove(environmentID: environmentID, path: path)
        entry = nil
        onDone()
    }

    private func resolveMine(entry: GoatNoteOutboxEntry, current: GoatNoteDocument) async {
        isResolving = true
        errorMessage = nil
        defer { isResolving = false }
        do {
            let outcome = try await client.writeNote(
                environmentID: environmentID,
                path: path,
                body: entry.body,
                status: entry.status,
                baseRevision: current.revision
            )
            switch outcome {
            case .saved:
                outbox.remove(environmentID: environmentID, path: path)
                self.entry = nil
                onDone()
            case .conflict(let newer):
                let updated = GoatNoteOutboxEntry(
                    environmentID: environmentID,
                    path: path,
                    body: entry.body,
                    status: entry.status,
                    baseRevision: current.revision,
                    conflictCurrent: newer,
                    lastError: "The hub changed again while saving. Review the latest version."
                )
                outbox.upsert(updated)
                self.entry = updated
                errorMessage = updated.lastError
            }
        } catch {
            errorMessage = error.localizedDescription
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
