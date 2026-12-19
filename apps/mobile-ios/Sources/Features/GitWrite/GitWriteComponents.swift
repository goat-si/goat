import SwiftUI

/// Tactile monochrome switch enforcing WCAG AAA thumb-to-track contrast in both Light and Dark themes
/// (`#FFFFFF` thumb on `#0D0D0D` track in Light; `#181818` thumb on `#ECECEC` track in Dark, `PHIL-03`).
public struct GitMonochromeToggleStyle: ToggleStyle {
    @Environment(\.goatPalette) private var palette

    public init() {}

    public func makeBody(configuration: Configuration) -> some View {
        Button {
            configuration.isOn.toggle()
        } label: {
            HStack(spacing: 12) {
                configuration.label
                    .foregroundStyle(palette.foreground.color)
                    .frame(maxWidth: .infinity, alignment: .leading)

                ZStack(alignment: configuration.isOn ? .trailing : .leading) {
                    Capsule()
                        .fill(configuration.isOn ? palette.primary.color : palette.groupedCard.color)
                        .frame(width: 48, height: 28)
                        .overlay(
                            Capsule()
                                .strokeBorder(
                                    configuration.isOn ? Color.clear : palette.border.color,
                                    lineWidth: GoatTokens.Layout.borderWidth
                                )
                        )

                    Circle()
                        .fill(configuration.isOn ? palette.primaryForeground.color : palette.foregroundMuted.color)
                        .frame(width: 22, height: 22)
                        .padding(3)
                }
            }
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(.isButton)
        .accessibilityValue(configuration.isOn ? "On" : "Off")
    }
}

private extension View {
    func gitInputChrome(_ palette: GoatColorPalette) -> some View {
        self
            .textFieldStyle(.plain)
            .padding(12)
            .background(palette.groupedCard.color)
            .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: 12, style: .continuous)
                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
            )
    }
}

/// Neutral-chrome header bar with optional back navigation, branch/worktree picker trigger, and refresh CTA.
public struct GitWriteHeaderBar: View {
    @Environment(\.goatPalette) private var palette
    public let currentBranch: String
    public let repoPath: String
    public let isBusy: Bool
    public let onBack: (() -> Void)?
    public let onOpenPicker: () -> Void
    public let onRefresh: () -> Void

    public init(
        currentBranch: String, repoPath: String, isBusy: Bool,
        onBack: (() -> Void)?, onOpenPicker: @escaping () -> Void, onRefresh: @escaping () -> Void
    ) {
        self.currentBranch = currentBranch; self.repoPath = repoPath; self.isBusy = isBusy
        self.onBack = onBack; self.onOpenPicker = onOpenPicker; self.onRefresh = onRefresh
    }

    public var body: some View {
        HStack(spacing: 8) {
            if let onBack {
                Button(action: onBack) {
                    Image(systemName: "chevron.left")
                        .font(.system(size: GoatTokens.Layout.headerIconSize, weight: .semibold))
                        .foregroundStyle(palette.icon.color)
                        .goatMinTouchTarget()
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Back")
            }

            VStack(alignment: .leading, spacing: 2) {
                Text("Git Write")
                    .font(GoatTokens.Typography.headerTitle)
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
                if !repoPath.isEmpty {
                    Text(repoPath)
                        .font(GoatTokens.Typography.mono)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(1)
                        .truncationMode(.middle)
                }
            }

            Spacer(minLength: 8)

            Button(action: onOpenPicker) {
                HStack(spacing: 5) {
                    Image(systemName: "arrow.triangle.branch")
                        .font(.system(size: 13, weight: .semibold))
                    Text(currentBranch.isEmpty ? "Branches" : currentBranch)
                        .font(GoatTokens.Typography.pill)
                        .lineLimit(1)
                    Image(systemName: "chevron.down")
                        .font(.system(size: 11, weight: .semibold))
                }
                .foregroundStyle(palette.foreground.color)
                .padding(.horizontal, 12)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .background(palette.groupedCard.color)
                .clipShape(Capsule())
                .overlay(Capsule().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Select branch or worktree")

            Button(action: onRefresh) {
                Image(systemName: "arrow.clockwise")
                    .font(.system(size: 16, weight: .medium))
                    .foregroundStyle(palette.icon.color)
                    .goatMinTouchTarget()
            }
            .buttonStyle(.plain)
            .disabled(isBusy)
            .accessibilityLabel("Refresh repository status")
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .frame(minHeight: GoatTokens.Layout.workspaceHeaderHeight)
    }
}

/// Flat opaque banner for offline notices, merge conflict guards, or action feedback.
public struct GitWriteStatusBanner: View {
    public enum Tone: Sendable { case success, warning, danger }

    @Environment(\.goatPalette) private var palette
    public let symbolName: String
    public let title: String
    public let message: String
    public let tone: Tone
    public let onDismiss: (() -> Void)?

    public init(symbolName: String, title: String, message: String, tone: Tone, onDismiss: (() -> Void)? = nil) {
        self.symbolName = symbolName
        self.title = title
        self.message = message
        self.tone = tone
        self.onDismiss = onDismiss
    }

    public var body: some View {
        HStack(alignment: .top, spacing: 10) {
            Image(systemName: symbolName)
                .font(.system(size: 16, weight: .semibold))
                .foregroundStyle(toneColor)
                .padding(.top, 2)

            VStack(alignment: .leading, spacing: 3) {
                Text(title)
                    .font(GoatTokens.Typography.sectionTitle)
                    .foregroundStyle(palette.foreground.color)
                Text(message)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
            }

            Spacer(minLength: 4)

            if let onDismiss {
                Button(action: onDismiss) {
                    Image(systemName: "xmark")
                        .font(.system(size: 13, weight: .semibold))
                        .foregroundStyle(palette.iconMuted.color)
                        .goatMinTouchTarget()
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Dismiss banner")
            }
        }
        .padding(GoatTokens.Layout.cardPadding)
        .frame(maxWidth: .infinity, alignment: .leading)
        .goatCardStyle(palette)
    }

    private var toneColor: Color {
        switch tone {
        case .success: return palette.statusOnline.color
        case .warning: return palette.warning.color
        case .danger: return palette.danger.color
        }
    }
}

/// Single working-tree file row with selection checkbox, status badge, and one-tap stage/unstage action.
public struct GitWorkingFileRow: View {
    @Environment(\.goatPalette) private var palette
    public let file: GitWorkingFile
    public let isSelected: Bool
    public let actionTitle: String
    public let actionSymbol: String
    public let isBusy: Bool
    public let onToggleSelection: () -> Void
    public let onPrimaryAction: () -> Void

    public init(
        file: GitWorkingFile, isSelected: Bool, actionTitle: String, actionSymbol: String, isBusy: Bool,
        onToggleSelection: @escaping () -> Void, onPrimaryAction: @escaping () -> Void
    ) {
        self.file = file; self.isSelected = isSelected; self.actionTitle = actionTitle
        self.actionSymbol = actionSymbol; self.isBusy = isBusy
        self.onToggleSelection = onToggleSelection; self.onPrimaryAction = onPrimaryAction
    }

    public var body: some View {
        HStack(spacing: 8) {
            Button(action: onToggleSelection) {
                Image(systemName: isSelected ? "checkmark.square.fill" : "square")
                    .font(.system(size: 18, weight: .medium))
                    .foregroundStyle(isSelected ? palette.primary.color : palette.iconMuted.color)
                    .goatMinTouchTarget()
            }
            .buttonStyle(.plain)
            .accessibilityLabel("\(isSelected ? "Deselect" : "Select") \(file.path)")

            Text(file.status.shortBadge)
                .font(GoatTokens.Typography.badge)
                .foregroundStyle(statusColor)
                .frame(width: 22, height: 22)
                .background(palette.groupedCard.color)
                .clipShape(RoundedRectangle(cornerRadius: 6, style: .continuous))
                .accessibilityLabel(file.status.accessibilityTitle)

            Text(file.path)
                .font(GoatTokens.Typography.mono)
                .foregroundStyle(palette.foreground.color)
                .lineLimit(2)
                .truncationMode(.middle)
                .frame(maxWidth: .infinity, alignment: .leading)

            Button(action: onPrimaryAction) {
                HStack(spacing: 4) {
                    Image(systemName: actionSymbol).font(.system(size: 12, weight: .semibold))
                    Text(actionTitle).font(GoatTokens.Typography.badge)
                }
                .foregroundStyle(palette.foreground.color)
                .padding(.horizontal, 10)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .background(palette.groupedCard.color)
                .clipShape(Capsule())
            }
            .buttonStyle(.plain)
            .disabled(isBusy)
            .accessibilityLabel("\(actionTitle) \(file.path)")
        }
        .padding(.vertical, 4)
    }

    private var statusColor: Color {
        switch file.status {
        case .added: return palette.statusOnline.color
        case .deleted, .conflicted: return palette.danger.color
        case .modified, .renamed: return palette.warning.color
        case .untracked: return palette.foregroundMuted.color
        }
    }
}

/// Commit composer card with tabular subject counter (`0/500`), body editor, amend switch, inline validation, and Commit CTA.
public struct GitCommitComposerCard: View {
    @Environment(\.goatPalette) private var palette
    @Binding public var subject: String
    @Binding public var bodyText: String
    @Binding public var amend: Bool
    public let subjectCharCount: Int
    public let validationMessage: String?
    public let canCommit: Bool
    public let isBusy: Bool
    public let onCommit: () -> Void

    public init(
        subject: Binding<String>, bodyText: Binding<String>, amend: Binding<Bool>,
        subjectCharCount: Int, validationMessage: String?, canCommit: Bool, isBusy: Bool,
        onCommit: @escaping () -> Void
    ) {
        self._subject = subject; self._bodyText = bodyText; self._amend = amend
        self.subjectCharCount = subjectCharCount; self.validationMessage = validationMessage
        self.canCommit = canCommit; self.isBusy = isBusy; self.onCommit = onCommit
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Text("Commit message")
                    .font(GoatTokens.Typography.sectionTitle)
                    .foregroundStyle(palette.foreground.color)
                Spacer()
                Text("\(subjectCharCount)/\(MAX_COMMIT_SUBJECT_CHARS)")
                    .font(GoatTokens.Typography.badge)
                    .foregroundStyle(
                        subjectCharCount > MAX_COMMIT_SUBJECT_CHARS ? palette.danger.color : palette.foregroundMuted.color
                    )
                    .goatTabularDigits()
            }

            TextField("Summary (required, max 500 chars)", text: $subject)
                .font(GoatTokens.Typography.body)
                .foregroundStyle(palette.foreground.color)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget - 24)
                .gitInputChrome(palette)

            TextField("Extended description (optional)", text: $bodyText, axis: .vertical)
                .font(GoatTokens.Typography.body)
                .foregroundStyle(palette.foreground.color)
                .lineLimit(3...6)
                .gitInputChrome(palette)

            Toggle(isOn: $amend) {
                Text("Amend previous commit")
                    .font(GoatTokens.Typography.body)
                    .foregroundStyle(palette.foreground.color)
            }
            .toggleStyle(GitMonochromeToggleStyle())
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)

            if let validationMessage {
                Text(validationMessage)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.warning.color)
            }

            GoatPrimaryButton(
                amend ? "Amend commit" : "Commit staged changes",
                systemImage: "checkmark.circle",
                isFullWidth: true,
                isDisabled: !canCommit || isBusy,
                action: onCommit
            )
        }
        .padding(GoatTokens.Layout.cardPadding)
        .goatCardStyle(palette)
    }
}

/// Branch & Worktree picker sheet supporting checkout, create branch, switch worktree, and create worktree.
public struct GitBranchWorktreePickerSheet: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.dismiss) private var dismiss
    @Bindable public var viewModel: GitWriteViewModel

    public init(viewModel: GitWriteViewModel) {
        self.viewModel = viewModel
    }

    public var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 16) {
                    if viewModel.hasMergeConflicts {
                        GitWriteStatusBanner(
                            symbolName: "exclamationmark.triangle.fill",
                            title: "Unresolved merge conflicts",
                            message: "Branch checkout is blocked until conflicts are resolved.",
                            tone: .danger
                        )
                    }

                    if let feedback = viewModel.feedback, feedback.isError {
                        GitWriteStatusBanner(
                            symbolName: "xmark.octagon",
                            title: "Action failed",
                            message: feedback.message,
                            tone: .danger,
                            onDismiss: { viewModel.dismissFeedback() }
                        )
                    }

                    HStack(spacing: 8) {
                        ForEach(GitWriteSheetTab.allCases) { tab in
                            let count = tab == .branches
                                ? (viewModel.snapshot?.branches.count ?? 0)
                                : (viewModel.snapshot?.worktrees.count ?? 0)
                            GoatFilterChip(tab.rawValue, count: count, isSelected: viewModel.pickerState.selectedTab == tab) {
                                viewModel.pickerState.selectedTab = tab
                            }
                        }
                        Spacer()
                    }
                    if viewModel.pickerState.selectedTab == .branches {
                        branchesSection
                    } else {
                        worktreesSection
                    }
                }
                .padding(GoatTokens.Layout.screenHorizontalPadding)
            }
            .scrollDismissesKeyboard(.interactively)
            .background(palette.screen.color.ignoresSafeArea())
            .navigationTitle("Branches & Worktrees")
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Close") { dismiss() }.foregroundStyle(palette.foreground.color)
                }
            }
        }
    }

    private var branchesSection: some View {
        VStack(alignment: .leading, spacing: 12) {
            VStack(alignment: .leading, spacing: 6) {
                Text("Switch branch").font(GoatTokens.Typography.sectionTitle).foregroundStyle(palette.foreground.color)
                ForEach(viewModel.snapshot?.branches ?? [], id: \.self) { branch in
                    let isCurrent = branch == viewModel.snapshot?.currentBranch
                    Button { Task { await viewModel.checkoutBranch(branch) } } label: {
                        HStack(spacing: 10) {
                            Image(systemName: isCurrent ? "checkmark.circle.fill" : "arrow.triangle.branch")
                                .foregroundStyle(isCurrent ? palette.primary.color : palette.iconMuted.color)
                            Text(branch).font(GoatTokens.Typography.mono).foregroundStyle(palette.foreground.color)
                            Spacer()
                            if isCurrent {
                                Text("Current").font(GoatTokens.Typography.badge).foregroundStyle(palette.foregroundMuted.color)
                            }
                        }
                        .padding(.horizontal, 12)
                        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                        .background(palette.groupedCard.color)
                        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                    }
                    .buttonStyle(.plain)
                    .disabled(isCurrent || viewModel.isBusy)
                }
            }
            .padding(GoatTokens.Layout.cardPadding)
            .goatCardStyle(palette)

            VStack(alignment: .leading, spacing: 10) {
                Text("Create branch").font(GoatTokens.Typography.sectionTitle).foregroundStyle(palette.foreground.color)
                pickerInput("Branch name (e.g. feat/my-change)", text: $viewModel.pickerState.newBranchName)
                pickerInput("Base ref (optional)", text: $viewModel.pickerState.newBranchBaseRef)
                Toggle("Checkout after creating", isOn: $viewModel.pickerState.checkoutNewBranch)
                    .font(GoatTokens.Typography.body)
                    .foregroundStyle(palette.foreground.color)
                    .toggleStyle(GitMonochromeToggleStyle())
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                GoatPrimaryButton(
                    "Create branch",
                    systemImage: "plus",
                    isFullWidth: true,
                    isDisabled: viewModel.pickerState.newBranchName.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || viewModel.isBusy
                ) {
                    Task {
                        await viewModel.createBranch(
                            name: viewModel.pickerState.newBranchName,
                            baseRef: viewModel.pickerState.newBranchBaseRef,
                            checkout: viewModel.pickerState.checkoutNewBranch
                        )
                    }
                }
            }
            .padding(GoatTokens.Layout.cardPadding)
            .goatCardStyle(palette)
        }
    }

    private var worktreesSection: some View {
        VStack(alignment: .leading, spacing: 12) {
            VStack(alignment: .leading, spacing: 6) {
                Text("Attached worktrees").font(GoatTokens.Typography.sectionTitle).foregroundStyle(palette.foreground.color)
                ForEach(viewModel.snapshot?.worktrees ?? []) { wt in
                    Button { Task { await viewModel.switchWorktree(path: wt.path) } } label: {
                        HStack(spacing: 10) {
                            Image(systemName: wt.isCurrent ? "checkmark.circle.fill" : "folder")
                                .foregroundStyle(wt.isCurrent ? palette.primary.color : palette.iconMuted.color)
                            VStack(alignment: .leading, spacing: 2) {
                                Text(wt.branch).font(GoatTokens.Typography.rowTitle).foregroundStyle(palette.foreground.color)
                                Text(wt.path).font(GoatTokens.Typography.mono).foregroundStyle(palette.foregroundMuted.color)
                                    .lineLimit(1).truncationMode(.middle)
                            }
                            Spacer()
                            Text(String(wt.headSha.prefix(7))).font(GoatTokens.Typography.mono).foregroundStyle(palette.foregroundMuted.color)
                        }
                        .padding(.horizontal, 12).padding(.vertical, 8)
                        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                        .background(palette.groupedCard.color)
                        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                    }
                    .buttonStyle(.plain)
                    .disabled(wt.isCurrent || viewModel.isBusy)
                }
            }
            .padding(GoatTokens.Layout.cardPadding)
            .goatCardStyle(palette)

            VStack(alignment: .leading, spacing: 10) {
                Text("Create worktree").font(GoatTokens.Typography.sectionTitle).foregroundStyle(palette.foreground.color)
                pickerInput("Branch name", text: $viewModel.pickerState.newWorktreeBranch)
                pickerInput("Worktree path (e.g. /Users/dev/goat-wt)", text: $viewModel.pickerState.newWorktreePath)
                pickerInput("Base ref (optional)", text: $viewModel.pickerState.newWorktreeBaseRef)
                GoatPrimaryButton(
                    "Create worktree",
                    systemImage: "folder.badge.plus",
                    isFullWidth: true,
                    isDisabled: viewModel.pickerState.newWorktreeBranch.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                        || viewModel.pickerState.newWorktreePath.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                        || viewModel.isBusy
                ) {
                    Task {
                        await viewModel.createWorktree(
                            branch: viewModel.pickerState.newWorktreeBranch,
                            path: viewModel.pickerState.newWorktreePath,
                            baseRef: viewModel.pickerState.newWorktreeBaseRef
                        )
                    }
                }
            }
            .padding(GoatTokens.Layout.cardPadding)
            .goatCardStyle(palette)
        }
    }

    private func pickerInput(_ placeholder: String, text: Binding<String>) -> some View {
        TextField(placeholder, text: text)
            .font(GoatTokens.Typography.mono)
            .foregroundStyle(palette.foreground.color)
            .autocorrectionDisabled()
            #if os(iOS)
            .textInputAutocapitalization(.never)
            #endif
            .frame(minHeight: GoatTokens.Layout.minTouchTarget - 24)
            .gitInputChrome(palette)
    }
}

/// Explicit single-use confirmation challenge dialog for destructive Git actions (Discard / Stash).
/// Explicitly surfaces the target branch, repository path, affected file paths, and inline error feedback.
public struct GitConfirmationChallengeDialog: View {
    @Environment(\.goatPalette) private var palette
    public let confirmation: ActiveConfirmationDialogState
    public let remainingSeconds: Int
    public let isBusy: Bool
    public let errorMessage: String?
    @Binding public var isArmed: Bool
    public let onConfirm: () -> Void
    public let onCancel: () -> Void

    public init(
        confirmation: ActiveConfirmationDialogState,
        remainingSeconds: Int,
        isBusy: Bool,
        errorMessage: String? = nil,
        isArmed: Binding<Bool>,
        onConfirm: @escaping () -> Void,
        onCancel: @escaping () -> Void
    ) {
        self.confirmation = confirmation
        self.remainingSeconds = remainingSeconds
        self.isBusy = isBusy
        self.errorMessage = errorMessage
        self._isArmed = isArmed
        self.onConfirm = onConfirm
        self.onCancel = onCancel
    }

    public var body: some View {
        let paths = confirmation.displayAffectedPaths
        VStack(alignment: .leading, spacing: 14) {
            HStack(spacing: 10) {
                Image(systemName: "exclamationmark.shield")
                    .font(.system(size: 20, weight: .semibold))
                    .foregroundStyle(palette.danger.color)
                VStack(alignment: .leading, spacing: 2) {
                    Text("Confirm \(confirmation.challenge.action.displayTitle)")
                        .font(GoatTokens.Typography.headerTitle)
                        .foregroundStyle(palette.foreground.color)
                    Text("Single-use destructive token required")
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
            }

            if let errorMessage, !errorMessage.isEmpty {
                Text(errorMessage)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.danger.color)
                    .padding(10)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(palette.groupedCard.color)
                    .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
            }

            VStack(alignment: .leading, spacing: 8) {
                Text(confirmation.challenge.targetSummary)
                    .font(GoatTokens.Typography.rowTitle)
                    .foregroundStyle(palette.foreground.color)

                if !confirmation.branchName.isEmpty || !confirmation.repoPath.isEmpty {
                    VStack(alignment: .leading, spacing: 2) {
                        if !confirmation.branchName.isEmpty {
                            Text("Branch: \(confirmation.branchName)")
                                .font(GoatTokens.Typography.mono)
                                .foregroundStyle(palette.foreground.color)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                        if !confirmation.repoPath.isEmpty {
                            Text(confirmation.repoPath)
                                .font(GoatTokens.Typography.mono)
                                .foregroundStyle(palette.foregroundMuted.color)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                    }
                }

                if !paths.isEmpty {
                    VStack(alignment: .leading, spacing: 4) {
                        Text("Affected files (\(paths.count))")
                            .font(GoatTokens.Typography.badge)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .goatTabularDigits()

                        ScrollView {
                            LazyVStack(alignment: .leading, spacing: 3) {
                                ForEach(paths, id: \.self) { path in
                                    Text(path)
                                        .font(GoatTokens.Typography.mono)
                                        .foregroundStyle(palette.foreground.color)
                                        .fixedSize(horizontal: false, vertical: true)
                                        .frame(maxWidth: .infinity, alignment: .leading)
                                }
                            }
                        }
                        .frame(maxHeight: 140)
                    }
                }

                HStack {
                    Text("Token: \(confirmation.challenge.tokenPrefix)…")
                        .font(GoatTokens.Typography.mono)
                        .foregroundStyle(palette.foregroundMuted.color)
                    Spacer()
                    Text("\(remainingSeconds)s TTL")
                        .font(GoatTokens.Typography.badge)
                        .foregroundStyle(remainingSeconds > 0 ? palette.warning.color : palette.danger.color)
                        .goatTabularDigits()
                }
            }
            .padding(12)
            .background(palette.groupedCard.color)
            .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))

            Toggle(isOn: $isArmed) {
                Text("Arm destructive confirmation")
                    .font(GoatTokens.Typography.body)
                    .foregroundStyle(palette.foreground.color)
            }
            .toggleStyle(GitMonochromeToggleStyle())
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)

            HStack(spacing: 10) {
                GoatSecondaryButton("Cancel", isFullWidth: true, isDisabled: isBusy, action: onCancel)
                GoatSecondaryButton(
                    "Confirm",
                    systemImage: "exclamationmark.triangle",
                    isDestructive: true,
                    isFullWidth: true,
                    isDisabled: !isArmed || isBusy || remainingSeconds <= 0,
                    action: onConfirm
                )
            }
        }
        .padding(18)
        .frame(maxWidth: 420)
        .goatCardStyle(palette, radius: GoatTokens.Radius.expandedCard)
    }
}
