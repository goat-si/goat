import SwiftUI

// RN: AddProjectScreen.tsx:960-1022 (Local folder, with FolderBrowser at :1004-1016).
struct AddProjectLocalPage: View {
    @Environment(\.locale) private var locale
    private func localized(_ text: GoatL10nSourceText) -> String {
        GoatL10n.sourceText(text, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
    }
    @Environment(\.goatPalette) private var palette
    @Bindable var viewModel: ProjectsManagerViewModel
    var onConnectHub: () -> Void = {}
    // RN use-browse-path-input.ts:30-43: each host keeps its own typed or browsed path, seeded from its base directory.
    @State private var pathsByHost: [String: String] = [:]
    @State private var busy = false
    @State private var awaitedLoad = false

    private var environment: AddProjectEnvironment? { selectedAddEnvironment(viewModel) }
    private var path: Binding<String> {
        Binding(
            get: { environment.map { pathsByHost[$0.id] ?? projectAddInitialQuery($0.baseDirectory) } ?? "" },
            set: { value in if let id = environment?.id { pathsByHost[id] = value } }
        )
    }
    private func folderBrowser(_ environment: AddProjectEnvironment) -> ProjectFolderBrowserViewModel {
        viewModel.folderBrowser(for: environment, pinnedDirectoryName: "", cloning: false)
    }
    private var canAdd: Bool {
        guard let environment else { return false }
        return addProjectSourceRows(for: environment).contains { $0.kind == .localFolder && $0.isEnabled }
    }

    var body: some View {
        Form {
            if let environment {
                if !canAdd {
                    Section { ProjectInlineMessage(text: localized("This connection cannot add projects."), tone: .danger) }
                }
                if let pathError = viewModel.pathError {
                    Section { ProjectInlineMessage(text: pathError, tone: .danger) }
                }
                Section {
                    TextField("~/projects/my-app", text: path)
                        .projectPathKeyboard()
                        .onSubmit { add(environment) }
                }
                Section {
                    GoatPrimaryButton(localized("Add project"), isFullWidth: true, isDisabled: !canAdd || busy) {
                        add(environment)
                    }
                    .projectActionRow()
                }
                ProjectFolderBrowserSection(viewModel: folderBrowser(environment), path: path)
            } else if awaitedLoad || !viewModel.environments.isEmpty {
                Section { AddProjectUnavailableEnvironment(onConnectHub: onConnectHub) }
            }
        }
        .addProjectScreen(localized("Local folder"), palette: palette)
        .projectFailureAlert(viewModel)
        .task {
            if viewModel.environments.isEmpty { await viewModel.refresh() }
            awaitedLoad = true
        }
    }

    private func add(_ environment: AddProjectEnvironment) {
        guard !busy else { return }
        busy = true
        let raw = path.wrappedValue
        let environmentID = environment.id
        let browser = folderBrowser(environment)
        Task {
            // RN AddProjectScreen.tsx:987-991: a ~ path expands on the host only to find an existing project.
            let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
            let lookup = trimmed.hasPrefix("~") ? await browser.resolveHomePath(trimmed) : nil
            await viewModel.addLocalProject(environmentID: environmentID, rawPath: raw, lookupPath: lookup)
            busy = false
        }
    }
}

// RN: AddProjectScreen.tsx:437-544.
struct AddProjectRepositoryPage: View {
    @Environment(\.locale) private var locale
    private func localized(_ text: GoatL10nSourceText) -> String {
        GoatL10n.sourceText(text, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
    }
    @Environment(\.goatPalette) private var palette
    @Bindable var viewModel: ProjectsManagerViewModel
    var providerID: String?
    var onOpenDestination: (_ remoteURL: String, _ repositoryTitle: String) -> Void
    var onConnectHub: () -> Void = {}
    @State private var query = ""
    @State private var inlineError: String?
    @State private var awaitedLoad = false

    private var environment: AddProjectEnvironment? { selectedAddEnvironment(viewModel) }
    private var provider: AddProjectProviderOption? {
        guard let providerID else { return nil }
        return environment?.providers.first { $0.id == providerID }
    }

    private var screenTitle: String { provider?.label ?? localized("Git URL") }
    private var placeholder: String {
        if providerID == nil { return "https://github.com/org/repo.git" }
        let hint = provider?.hint ?? ""
        return hint.isEmpty ? "owner/repo" : hint
    }

    private var actionTitle: String { providerID == nil ? localized("Continue") : localized("Lookup repository") }

    var body: some View {
        Form {
            if let inlineError {
                Section { ProjectInlineMessage(text: inlineError, tone: .danger) }
            }
            if environment != nil {
                Section {
                    TextField(placeholder, text: $query)
                        .font(.body)
                        .foregroundStyle(palette.foreground.color)
                        .autocorrectionDisabled()
                        .submitLabel(.go)
                        .onSubmit(continueOrLookup)
                        .projectRepositoryKeyboard(isURL: providerID == nil)
                }
                Section {
                    GoatPrimaryButton(
                        actionTitle,
                        isFullWidth: true,
                        isDisabled: viewModel.isLookingUpRepository
                            || query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                    ) {
                        continueOrLookup()
                    }
                    .projectActionRow()
                }
            } else if awaitedLoad || !viewModel.environments.isEmpty {
                Section { AddProjectUnavailableEnvironment(onConnectHub: onConnectHub) }
            }
        }
        .addProjectScreen(screenTitle, palette: palette)
        .projectFailureAlert(viewModel)
        .task {
            if viewModel.environments.isEmpty { await viewModel.refresh() }
            awaitedLoad = true
        }
    }

    // Git URL continues locally (AddProjectScreen.tsx:467-476); a provider looks the repository up first
    // (AddProjectScreen.tsx:477-510) and pushes the clone destination with its clone URL and title.
    private func continueOrLookup() {
        let trimmed = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        guard let providerID else {
            inlineError = nil
            let remoteURL = normalizedGitURL(trimmed)
            onOpenDestination(remoteURL, remoteURL)
            return
        }
        guard let environmentID = environment?.id else { return }
        Task {
            switch await viewModel.lookupRepository(environmentID: environmentID, providerID: providerID, query: trimmed) {
            case .found(let repository):
                inlineError = nil
                onOpenDestination(repository.remoteURL, repository.title)
            case .failed(let message):
                inlineError = message
            case .ignored:
                break
            }
        }
    }
}

// RN: AddProjectScreen.tsx:1025-1204.
struct AddProjectDestinationPage: View {
    @Environment(\.locale) private var locale
    private func localized(_ text: GoatL10nSourceText) -> String {
        GoatL10n.sourceText(text, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
    }
    @Environment(\.goatPalette) private var palette
    @Bindable var viewModel: ProjectsManagerViewModel
    var remoteURL: String
    var repositoryTitle: String
    var onConnectHub: () -> Void = {}
    @State private var pathsByHost: [String: String] = [:]
    @State private var busy = false
    @State private var awaitedLoad = false

    private var environment: AddProjectEnvironment? { selectedAddEnvironment(viewModel) }
    /// RN getCloneDirectoryName (operations/projects.ts:229-249): the clone's own folder, kept last.
    private var cloneDirectoryName: String { projectCloneDirectoryName(remoteURL) }
    private var path: Binding<String> {
        Binding(
            get: {
                environment.map {
                    pathsByHost[$0.id] ?? projectCloneDestinationPath(projectAddInitialQuery($0.baseDirectory), cloneDirectoryName)
                } ?? ""
            },
            set: { value in if let id = environment?.id { pathsByHost[id] = value } }
        )
    }
    private func folderBrowser(_ environment: AddProjectEnvironment) -> ProjectFolderBrowserViewModel {
        viewModel.folderBrowser(for: environment, pinnedDirectoryName: cloneDirectoryName, cloning: true)
    }
    private var canClone: Bool {
        guard let environment else { return false }
        return addProjectSourceRows(for: environment).contains { $0.kind == .gitURL && $0.isEnabled }
    }

    var body: some View {
        Form {
            if !repositoryTitle.isEmpty {
                Section {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(repositoryTitle)
                            .font(.body)
                            .foregroundStyle(palette.foreground.color)
                        Text(remoteURL)
                            .font(.footnote)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(2)
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                }
            }
            if let environment {
                if let pathError = viewModel.pathError {
                    Section { ProjectInlineMessage(text: pathError, tone: .danger) }
                }
                Section {
                    TextField("~/projects/my-app", text: path)
                        .projectPathKeyboard()
                        .onSubmit { clone(environment) }
                }
                Section {
                    GoatPrimaryButton(
                        localized("Clone project"),
                        isFullWidth: true,
                        isDisabled: !canClone || busy || remoteURL.isEmpty
                    ) {
                        clone(environment)
                    }
                    .projectActionRow()
                }
                if !canClone {
                    Section { ProjectInlineMessage(text: localized("This connection cannot clone projects."), tone: .muted) }
                }
                // RN AddProjectScreen.tsx:1179-1197
                ProjectFolderBrowserSection(viewModel: folderBrowser(environment), path: path)
            } else if awaitedLoad || !viewModel.environments.isEmpty {
                Section { AddProjectUnavailableEnvironment(onConnectHub: onConnectHub) }
            }
        }
        .addProjectScreen(localized("Clone destination"), palette: palette)
        .projectFailureAlert(viewModel)
        .task {
            if viewModel.environments.isEmpty { await viewModel.refresh() }
            awaitedLoad = true
        }
    }

    private func clone(_ environment: AddProjectEnvironment) {
        guard !busy, canClone, !remoteURL.isEmpty else { return }
        busy = true
        let destination = path.wrappedValue
        let remote = remoteURL
        let environmentID = environment.id
        Task {
            await viewModel.cloneRepository(
                environmentID: environmentID,
                remoteURL: remote,
                destinationPath: destination,
                repositoryCanonicalKey: repositoryCanonicalKey(from: remote)
            )
            busy = false
        }
    }
}

extension View {
    @ViewBuilder
    func projectRepositoryKeyboard(isURL: Bool) -> some View {
        #if os(iOS)
        self.textInputAutocapitalization(.never)
            .keyboardType(isURL ? .URL : .asciiCapable)
            .textContentType(isURL ? .URL : nil)
        #else
        self
        #endif
    }
}

// RN: packages/client-runtime/src/operations/projects.ts:134-137. Default host is github.com.
func normalizedGitURL(_ raw: String) -> String {
    let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
    let shorthand = #"^[A-Za-z0-9](?:[A-Za-z0-9-]{0,38})/[A-Za-z0-9._-]+(?:\.git)?$"#
    guard trimmed.range(of: shorthand, options: .regularExpression) != nil else { return trimmed }
    let path = trimmed.hasSuffix(".git") ? trimmed : trimmed + ".git"
    return "https://github.com/\(path)"
}

// RN: AddProjectScreen.tsx:839-861 and projects.ts:282-284.
func newProjectPathPreview(environment: AddProjectEnvironment, name: String, showMachines: Bool) -> String? {
    guard let root = environment.newProjectsRoot else { return nil }
    if name.isEmpty {
        return showMachines ? GoatL10n.sourceText("Goes in \(root) on \(environment.label)") : GoatL10n.sourceText("Goes in \(root)")
    }
    let path = newProjectWorkspacePath(root: root, name: name)
    return showMachines ? GoatL10n.sourceText("Creates \(path) on \(environment.label)") : GoatL10n.sourceText("Creates \(path)")
}

/// RN getNewProjectPathPreview (client-runtime projects.ts:282-284): the folder the new project gets.
func newProjectWorkspacePath(root: String, name: String) -> String {
    let folder = newProjectFolderName(name)
    let separator = root.contains("\\") && !root.contains("/") ? "\\" : "/"
    return root.hasSuffix("/") || root.hasSuffix("\\") ? root + folder : root + separator + folder
}

private func newProjectFolderName(_ name: String) -> String {
    let folded = foldLatinProjectName(name).lowercased()
    var slug = ""
    var pendingDash = false
    for scalar in folded.unicodeScalars {
        let character = Character(scalar)
        if character.isASCII, character.isLetter || character.isNumber {
            slug.append(character)
            pendingDash = false
        } else if !slug.isEmpty, !pendingDash {
            slug.append("-")
            pendingDash = true
        }
    }
    while slug.last == "-" { slug.removeLast() }
    if slug.count > 64 {
        slug = String(slug.prefix(64))
        while slug.last == "-" { slug.removeLast() }
    }
    if slug.isEmpty { return "project" }
    let stem = slug.split(separator: ".").first.map(String.init) ?? slug
    if stem.range(of: #"^(con|prn|aux|nul|com[1-9]|lpt[1-9])$"#, options: .regularExpression) != nil {
        return slug + "-project"
    }
    return slug
}

private func foldLatinProjectName(_ name: String) -> String {
    let folds: [Character: String] = [
        "Ŀ": "L", "ŀ": "l", "ŉ": "n", "Đ": "D", "đ": "d", "Ð": "D", "ð": "d",
        "ß": "ss", "ẞ": "SS", "Ł": "L", "ł": "l", "Ø": "O", "ø": "o",
        "Æ": "AE", "æ": "ae", "Œ": "OE", "œ": "oe", "Þ": "TH", "þ": "th",
        "Ħ": "H", "ħ": "h", "ı": "i", "ĸ": "q", "Ŋ": "N", "ŋ": "n", "Ŧ": "T", "ŧ": "t",
    ]
    var mapped = ""
    for character in name {
        mapped += folds[character] ?? String(character)
    }
    return mapped.folding(options: .diacriticInsensitive, locale: Locale(identifier: "en_US_POSIX"))
}
