import SwiftUI

/// Choose project > Folder path: walks through the folders of the computer the thread will start on.
struct NewTaskFolderBrowserSheet: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.goatHaptics) private var haptics
    @Bindable var model: NewTaskFolderBrowserModel
    let onCancel: () -> Void
    let onStart: (String) -> Void
    @State private var isNamingFolder = false
    @State private var folderName = ""
    @FocusState private var isFieldFocused: Bool

    var body: some View {
        NavigationStack {
            VStack(spacing: 8) {
                field
                if model.isListed { crumbs }
                if let message {
                    ProjectInlineMessage(text: message.text, tone: message.isProblem ? .danger : .muted)
                        .padding(.horizontal, 24)
                }
                list
            }
            .padding(.top, 8)
            .safeAreaInset(edge: .bottom, spacing: 0) { footer }
            .background(palette.sheet.color.ignoresSafeArea())
            .navigationTitle(NewTaskFolderBrowserL10n.title())
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar { toolbar }
        }
        .task { await model.start() }
        .onChange(of: message?.text) { _, text in
            if let text { AccessibilityNotification.Announcement(text).post() }
        }
        .onChange(of: model.current?.parentPath) { _, _ in
            if let name = model.crumbs.last?.name { AccessibilityNotification.Announcement(name == "~" ? NewTaskFolderBrowserL10n.home() : name).post() }
        }
        .alert(NewTaskFolderBrowserL10n.newFolder(), isPresented: $isNamingFolder) {
            TextField(NewTaskFolderBrowserL10n.folderName(), text: $folderName)
                .autocorrectionDisabled()
            Button(NewTaskFolderBrowserL10n.create()) {
                let name = folderName
                Task { await model.createFolder(named: name) }
            }
            Button(NewTaskFolderBrowserL10n.cancel(), role: .cancel) {}
        } message: {
            if let place = model.current.map({ NewTaskFolderBrowserModel.Place(path: $0.parentPath) }) {
                Text(NewTaskFolderBrowserL10n.newFolderIn(place.name))
            }
        }
        #if os(iOS)
        .presentationDetents([.large])
        .presentationDragIndicator(.visible)
        #endif
    }

    @ToolbarContentBuilder
    private var toolbar: some ToolbarContent {
        ToolbarItem(placement: .cancellationAction) {
            Button(NewTaskFolderBrowserL10n.cancel(), action: onCancel)
                .foregroundStyle(palette.foreground.color)
        }
        ToolbarItem(placement: .principal) {
            VStack(spacing: 0) {
                Text(NewTaskFolderBrowserL10n.title())
                    .goatFont(.sectionTitle, maximumPointSize: 20)
                    .foregroundStyle(palette.foreground.color)
                Text(model.machine)
                    .goatFont(.badge, maximumPointSize: 16)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            .lineLimit(1)
            .accessibilityElement(children: .combine)
        }
        ToolbarItem(placement: .primaryAction) {
            Button {
                folderName = model.suggestedFolderName
                isNamingFolder = true
            } label: {
                Image(systemName: "folder.badge.plus")
                    .foregroundStyle(model.canCreateFolder ? palette.icon.color : palette.iconMuted.color)
            }
            .disabled(!model.canCreateFolder)
            .accessibilityLabel(NewTaskFolderBrowserL10n.newFolder())
        }
    }

    // MARK: - Field

    private var field: some View {
        let style = GoatChromeStyleResolver.searchField(palette: palette)
        let placeholder = model.isListed ? NewTaskFolderBrowserL10n.placeholder() : NewTaskFolderBrowserL10n.pathPlaceholder()
        return HStack(spacing: 8) {
            Image(systemName: "magnifyingglass")
                .font(.system(size: 14, weight: .medium))
                .foregroundStyle(style.icon.color)
                .accessibilityHidden(true)
            TextField(
                placeholder, text: $model.query, prompt: Text(placeholder).foregroundStyle(style.placeholder.color)
            )
            .goatFont(.rowTitle)
            .foregroundStyle(style.text.color)
            .textFieldStyle(.plain)
            .tint(palette.focus.color)
            .focused($isFieldFocused)
            .autocorrectionDisabled()
            #if os(iOS)
            .textInputAutocapitalization(.never)
            #endif
            .submitLabel(.go)
            .onSubmit { Task { await model.submit() } }
            .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
            if !model.query.isEmpty {
                Button {
                    model.query = ""
                    isFieldFocused = true
                } label: {
                    Image(systemName: "xmark.circle.fill")
                        .font(.system(size: 15))
                        .foregroundStyle(style.icon.color)
                        .goatMinTouchTarget()
                }
                .buttonStyle(GoatPlainChromeButtonStyle())
                .accessibilityLabel(NewTaskFolderBrowserL10n.clear())
            }
        }
        .padding(.leading, 14)
        .padding(.trailing, model.query.isEmpty ? 14 : 2)
        .background(Capsule().fill(palette.card.color))
        .overlay(Capsule().strokeBorder(style.border.color, lineWidth: GoatTokens.Layout.borderWidth))
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .disabled(model.isConfirming)
    }

    // MARK: - Where the list is

    private var crumbs: some View {
        HStack(spacing: 0) {
            ScrollView(.horizontal) {
                HStack(spacing: 0) {
                    ForEach(Array(model.crumbs.enumerated()), id: \.element.id) { index, crumb in
                        if index > 0 {
                            Image(systemName: "chevron.right")
                                .font(.system(size: 10, weight: .semibold))
                                .foregroundStyle(palette.iconMuted.color)
                                .accessibilityHidden(true)
                        }
                        crumbButton(crumb, isLast: index == model.crumbs.count - 1)
                    }
                }
                .padding(.horizontal, 12)
            }
            .scrollIndicators(.hidden)
            .defaultScrollAnchor(.trailing)
            .defaultScrollAnchor(.leading, for: .alignment)
            .id(model.crumbs.last?.path)
            Button {
                model.editPath()
                isFieldFocused = true
            } label: {
                Image(systemName: "pencil")
                    .font(.system(size: 15, weight: .medium))
                    .foregroundStyle(palette.iconMuted.color)
                    .goatMinTouchTarget()
            }
            .buttonStyle(GoatPlainChromeButtonStyle())
            .disabled(model.current == nil)
            .accessibilityLabel(NewTaskFolderBrowserL10n.editPath())
            .padding(.trailing, 8)
        }
        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
        .disabled(model.isConfirming)
    }

    private func crumbButton(_ crumb: NewTaskFolderBrowserModel.Place, isLast: Bool) -> some View {
        Button { open(crumb.path) } label: {
            Text(crumb.name)
                .goatFont(.body, emphasized: isLast)
                .foregroundStyle(isLast ? palette.foreground.color : palette.foregroundMuted.color)
                .lineLimit(1)
                .padding(.horizontal, 6)
                .goatMinTouchTarget()
        }
        .buttonStyle(GoatPlainChromeButtonStyle())
        .accessibilityLabel(crumb.name == "~" ? NewTaskFolderBrowserL10n.home() : crumb.name)
        .accessibilityAddTraits(isLast ? .isSelected : [])
    }

    private var message: (text: String, isProblem: Bool)? {
        if let problem = model.problem { return (Self.text(of: problem), true) }
        return model.isListed ? nil : (NewTaskFolderBrowserL10n.unlisted(model.machine), false)
    }

    static func text(of problem: NewTaskFolderBrowserModel.Problem) -> String {
        switch problem {
        case .missing(let path): NewTaskFolderBrowserL10n.missing(path)
        case .unreadable: NewTaskFolderBrowserL10n.unreadable()
        case .offline: NewTaskFolderBrowserL10n.offline()
        case .notAbsolute: NewTaskFolderBrowserL10n.notAbsolute()
        case .notCreated(let reason):
            switch reason {
            case "already_exists": NewTaskFolderBrowserL10n.folderExists()
            case "invalid_name": NewTaskFolderBrowserL10n.invalidName()
            case "protected_location": NewTaskFolderBrowserL10n.protectedLocation()
            case "permission_denied", "not_authorized": NewTaskFolderBrowserL10n.permissionDenied()
            default: NewTaskFolderBrowserL10n.folderNotCreated()
            }
        }
    }

    // MARK: - Folders

    private var list: some View {
        ScrollView {
            if model.isListed {
                let folders = model.folders
                LazyVStack(spacing: 0) {
                    if let parent = model.parent {
                        row("..", symbol: "arrow.turn.left.up", label: NewTaskFolderBrowserL10n.parentFolder(), isFirst: true) { open(parent) }
                    }
                    ForEach(folders) { folder in
                        row(folder.name, symbol: "folder", label: folder.name, isFirst: model.parent == nil && folder.id == folders.first?.id) {
                            open(folder.fullPath)
                        }
                    }
                    if folders.isEmpty, let absence = model.absence { explanation(of: absence) }
                }
                .background(palette.card.color)
                .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.pairingCard, style: .continuous))
                .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
                .padding(.bottom, 16)
            }
        }
        .id(model.crumbs.last?.path)
        #if os(iOS)
        .scrollDismissesKeyboard(.interactively)
        #endif
        .disabled(model.isConfirming)
    }

    private func explanation(of absence: NewTaskFolderBrowserModel.Absence) -> some View {
        VStack(spacing: 6) {
            switch absence {
            case .loading:
                ProgressView()
                    .tint(palette.iconMuted.color)
                    .accessibilityLabel(NewTaskFolderBrowserL10n.loading())
            case .notReached:
                GoatSecondaryButton(NewTaskFolderBrowserL10n.tryAgain()) { Task { await model.tryAgain() } }
            case .noMatch(let name):
                explanation(NewTaskFolderBrowserL10n.noMatch(name), hint: model.typedPath == nil ? NewTaskFolderBrowserL10n.noMatchHint() : nil)
            case .empty:
                explanation(NewTaskFolderBrowserL10n.empty(), hint: NewTaskFolderBrowserL10n.emptyHint())
            }
        }
        .frame(maxWidth: .infinity, minHeight: 88)
        .padding(.horizontal, 24)
        .padding(.vertical, 16)
    }

    @ViewBuilder
    private func explanation(_ title: String, hint: String?) -> some View {
        Text(title)
            .goatFont(.rowTitle)
            .foregroundStyle(palette.foreground.color)
            .multilineTextAlignment(.center)
        if let hint {
            Text(hint)
                .goatFont(.caption)
                .foregroundStyle(palette.foregroundMuted.color)
                .multilineTextAlignment(.center)
        }
    }

    private func row(_ title: String, symbol: String, label: String, isFirst: Bool, action: @escaping () -> Void) -> some View {
        Button {
            haptics?.selectionTick()
            action()
        } label: {
            HStack(spacing: 12) {
                Image(systemName: symbol)
                    .font(.system(size: 17, weight: .medium))
                    .foregroundStyle(palette.iconMuted.color)
                    .frame(width: 24)
                Text(title)
                    .goatFont(.rowTitle)
                    .foregroundStyle(palette.foreground.color)
                    .goatSingleLineLabel()
                    .truncationMode(.middle)
                    .frame(maxWidth: .infinity, alignment: .leading)
                Image(systemName: "chevron.right")
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(palette.iconMuted.color)
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 10)
            .frame(minHeight: 48)
            .overlay(alignment: .top) {
                if !isFirst {
                    Rectangle().fill(palette.hairlineColor).frame(height: GoatTokens.Layout.hairlineWidth).padding(.leading, 52)
                }
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(GoatPlainChromeButtonStyle())
        .accessibilityLabel(label)
    }

    // MARK: - Start here

    private var footer: some View {
        VStack(spacing: 10) {
            if let place = model.place {
                HStack(spacing: 10) {
                    ZStack {
                        if model.isConfirming {
                            ProgressView().controlSize(.small).tint(palette.iconMuted.color)
                        } else {
                            Image(systemName: "folder.fill")
                                .font(.system(size: 17, weight: .medium))
                                .foregroundStyle(palette.iconMuted.color)
                                .accessibilityHidden(true)
                        }
                    }
                    .frame(width: 24, height: 24)
                    VStack(alignment: .leading, spacing: 1) {
                        Text(place.name)
                            .goatFont(.rowTitle, emphasized: true)
                            .foregroundStyle(palette.foreground.color)
                        Text(displayNewTaskWorkspacePath(place.path))
                            .goatFont(.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                    .goatSingleLineLabel()
                    .truncationMode(.middle)
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
                .padding(.horizontal, 8)
                .accessibilityElement(children: .combine)
            }
            GoatPrimaryButton(NewTaskFolderBrowserL10n.startHere(), isFullWidth: true, isDisabled: !canStart, action: startHere)
                .accessibilityLabel([NewTaskFolderBrowserL10n.startHere(), model.place?.name].compactMap { $0 }.joined(separator: ", "))
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.vertical, 12)
        .background(palette.sheet.color.ignoresSafeArea(edges: .bottom))
        .overlay(alignment: .top) {
            Rectangle().fill(palette.hairlineColor).frame(height: GoatTokens.Layout.hairlineWidth)
        }
    }

    private var canStart: Bool { !model.isConfirming && !model.isOpening && (model.place != nil || !model.query.isEmpty) }

    private func startHere() {
        haptics?.selectionTick()
        Task { if let path = await model.confirm() { onStart(path) } }
    }

    private func open(_ path: String) {
        isFieldFocused = false
        Task { await model.open(path) }
    }
}
