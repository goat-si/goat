import SwiftUI

/// RN `FileTreeBrowser.tsx:58-92` and `PierreEntryIcon.tsx`: expand folders in place and use branded Pierre glyphs.
struct FileTreeRowView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let entry: FileTreeEntryItem
    let baseDepth: Int
    let isSelected: Bool
    var isLoading: Bool = false
    var gitMark: FilesGitMark?
    let onTap: () -> Void

    var body: some View {
        let relativeDepth = max(0, entry.depth - baseDepth)
        Button(action: onTap) {
            HStack(spacing: 8) {
                if entry.kind == .directory {
                    Image(systemName: entry.expanded ? "chevron.down" : "chevron.right")
                        .font(.system(size: 12, weight: .medium))
                        .foregroundStyle(palette.iconMuted.color)
                        .frame(width: 12)
                } else {
                    Spacer().frame(width: 12)
                }
                GoatFileEntryGlyph(
                    path: entry.path,
                    kind: entry.kind == .directory ? .directory : .file,
                    size: 17,
                    renderingMode: .brand
                )
                Text(entry.name)
                    .font(.system(size: 15, weight: isSelected ? .semibold : .medium))
                    .foregroundStyle(
                        isSelected
                            ? palette.foreground.color
                            : (entry.ignored ? palette.foregroundMuted.color : palette.foreground.color)
                    )
                    .lineLimit(1)
                Spacer(minLength: 8)
                if entry.kind == .directory && isLoading {
                    ProgressView()
                        .controlSize(.small)
                        .accessibilityLabel(GoatL10n.sourceText("Loading \(entry.name)"))
                } else if let gitMark {
                    Text(gitMark.letter)
                        .font(.system(size: 12, weight: .semibold, design: .monospaced))
                        .foregroundStyle(gitMark.color(palette))
                        .frame(width: 16)
                }
            }
            .padding(.leading, 8 + CGFloat(relativeDepth) * 18)
            .padding(.trailing, 8)
            .frame(minHeight: 46)
            .background(
                isSelected ? palette.rowSelected.color : Color.clear,
                in: RoundedRectangle(cornerRadius: 12, style: .continuous)
            )
            .contentShape(Rectangle())
            .padding(.horizontal, 8)
        }
        .buttonStyle(.plain)
        .accessibilityLabel(entry.kind == .directory ? (entry.expanded ? GoatL10n.sourceText("\(entry.name), folder, expanded") : GoatL10n.sourceText("\(entry.name), folder, collapsed")) : GoatL10n.sourceText("\(entry.name), file"))
        .accessibilityValue(gitMark?.label(GoatL10n.effectiveTypographyLocale(environmentLocale: locale)) ?? "")
        .accessibilityAddTraits(isSelected ? .isSelected : [])
    }
}

/// RN `NewFolderSheet.tsx:28-110` and `useWorkspaceNewFolder.tsx:82-88`.
struct NewFolderSheet: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(\.goatPalette) private var palette
    @Bindable var viewModel: FilesBrowserViewModel
    let location: String
    @State private var name: String
    @FocusState private var nameFocused: Bool
    private let initialName: String

    init(viewModel: FilesBrowserViewModel, location: String) {
        self.viewModel = viewModel
        self.location = location
        let initial = viewModel.selectedDirectoryPath.isEmpty ? "" : viewModel.selectedDirectoryPath + "/"
        self.initialName = initial
        _name = State(initialValue: initial)
    }

    var body: some View {
        NavigationStack {
            Form {
                Text(GoatL10n.sourceText("New folder in \(location)"))
                TextField(GoatL10n.sourceText("Folder name"), text: $name)
                    .autocorrectionDisabled()
                    #if os(iOS)
                    .textInputAutocapitalization(.never)
                    #endif
                    .submitLabel(.done)
                    .focused($nameFocused)
                    .onSubmit { submit() }
                    .accessibilityLabel(GoatL10n.sourceText("Folder name"))
                    .disabled(viewModel.isCreatingFolder)
                    .onChange(of: name) { _, _ in viewModel.clearFolderError() }
                Text(GoatL10n.sourceText("Use / for nested folders, like a/b.")).font(.caption)
                if let error = viewModel.folderError {
                    let start = initialName.trimmingCharacters(in: .whitespacesAndNewlines)
                    Text(error == "Type the new folder's name after \(start)."
                         ? GoatL10n.sourceText("Type the new folder's name after \(start).") : error)
                        .foregroundStyle(palette.danger.color)
                }
                Button {
                    Task { if await viewModel.createFolder(name, startPath: initialName) { dismiss() } }
                } label: {
                    if viewModel.isCreatingFolder { ProgressView() } else { Text(GoatL10n.sourceText("Create")) }
                }
                .disabled(viewModel.isCreatingFolder || !NewFolderRules.nameReady(name, startPath: initialName))
            }
            .navigationTitle(GoatL10n.sourceText("New folder"))
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button(GoatL10n.sourceText("Cancel")) { dismiss() } } }
            .onAppear { nameFocused = true }
        }
    }

    /// RN's Return: empty closes, otherwise create and close once the folder exists.
    private func submit() {
        Task {
            switch await viewModel.submitFolderName(name, startPath: initialName) {
            case .close, .created: dismiss()
            case .stay: break
            }
        }
    }
}

/// iOS 26 uses native `.navigationSubtitle` so Title + Subtitle sit left-aligned beside the circular glass back button
/// (Screenshots 3–6); earlier systems fall back to `.principal`.
struct FilesHeaderTitleModifier: ViewModifier {
    let title: String
    let subtitle: String?
    let mutedColor: Color

    func body(content: Content) -> some View {
        #if os(iOS)
        if #available(iOS 26.0, *) {
            if let subtitle, !subtitle.isEmpty {
                content.navigationSubtitle(subtitle)
            } else {
                content
            }
        } else {
            content.toolbar {
                ToolbarItem(placement: .principal) {
                    VStack(spacing: 1) {
                        Text(title).font(.headline).lineLimit(1)
                        if let subtitle, !subtitle.isEmpty {
                            Text(subtitle).font(.caption).foregroundStyle(mutedColor).lineLimit(1)
                        }
                    }
                }
            }
        }
        #else
        content.toolbar {
            ToolbarItem(placement: .principal) {
                VStack(spacing: 1) {
                    Text(title).font(.headline).lineLimit(1)
                    if let subtitle, !subtitle.isEmpty {
                        Text(subtitle).font(.caption).foregroundStyle(mutedColor).lineLimit(1)
                    }
                }
            }
        }
        #endif
    }
}
