import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

/// What the Settings pages need from the app. The shell builds this once; tests build their own destinations.
public struct SettingsPageContext {
    public let client: any GoatCoreClientProtocol
    public let preferences: SettingsPreferences
    public let identity: GoatAppIdentity
    /// The paired machines as the hub last loaded them (Archived threads' environment menu).
    public let machines: @MainActor () -> [SettingsMachineRecord]
    /// The pairing lane's fleet sheet (Machines pill, RN FleetSwitcherSheet). Nil: the pill stays a summary.
    public let fleetSheet: SettingsFleetSheetBuilder?
    /// True when the app navigator presents these pages: its modal layers bring their own NavigationStack, and a
    /// second one nested inside crashes SwiftUI, so Legal then draws without its own.
    public let hostedByNavigator: Bool
    /// Whether another lane's screen is registered (Add Environment). Without a navigator nothing outside this
    /// lane opens, so controls that lead there stay hidden.
    public let canOpenExternal: @MainActor (SettingsRouteName) -> Bool
    /// The account service, when the build has one. Production has no account call yet, so Account stays out of the
    /// pages (and the hub hides its row); the preview demo passes a fixture service for device walks.
    public let accountService: (any SettingsAccountServing)?
    /// The Settings scope the hub menu sets; pages that list environments read it (RN settings-environment-filter.tsx).
    public let scope: SettingsScopeStore
    /// Live inbox waiting count for the current workspace (used by Settings -> Agent approvals).
    public let waitingCount: @MainActor () -> Int
    /// Switches to the top-level Inbox tab when offered (Settings -> Agent approvals -> Open Inbox).
    public let openInbox: (@MainActor () -> Void)?

    public init(
        client: any GoatCoreClientProtocol,
        preferences: SettingsPreferences,
        identity: GoatAppIdentity,
        machines: @escaping @MainActor () -> [SettingsMachineRecord],
        fleetSheet: SettingsFleetSheetBuilder? = nil,
        hostedByNavigator: Bool = false,
        canOpenExternal: @escaping @MainActor (SettingsRouteName) -> Bool = { _ in false },
        accountService: (any SettingsAccountServing)? = nil,
        scope: SettingsScopeStore = .app,
        waitingCount: @escaping @MainActor () -> Int = { 0 },
        openInbox: (@MainActor () -> Void)? = nil
    ) {
        self.accountService = accountService
        self.scope = scope
        self.waitingCount = waitingCount
        self.openInbox = openInbox
        self.hostedByNavigator = hostedByNavigator
        self.canOpenExternal = canOpenExternal
        self.client = client
        self.preferences = preferences
        self.identity = identity
        self.machines = machines
        self.fleetSheet = fleetSheet
    }
}

/// Keeps one view model for the life of a pushed page; SwiftUI may rebuild the destination closure many times.
struct SettingsStatefulPage<Model: AnyObject, Content: View>: View {
    @State private var model: Model
    private let content: (Model) -> Content

    init(_ make: @autoclosure () -> Model, @ViewBuilder content: @escaping (Model) -> Content) {
        _model = State(initialValue: make())
        self.content = content
    }

    var body: some View { content(model) }
}

extension SettingsPageDestinations {
    /// Every page this lane builds, keyed by its RN route. Account stays out while the client has no account call
    /// (the hub hides its row for the same reason); Legal is a full-screen modal (Stack.tsx:249-254).
    @MainActor
    public static func live(_ context: SettingsPageContext) -> SettingsPageDestinations {
        let preferences = context.preferences
        var builders: [SettingsRouteName: Builder] = [
            .settingsAppearance: { _, open in AnyView(SettingsStatefulPage(SettingsAppearancePageModel(
                preferences: preferences,
                hostAppearanceServing: LiveHostAppearanceService(
                    client: context.client,
                    preferences: preferences,
                    machines: context.machines
                ),
                onOpen: open
            )) {
                SettingsAppearanceSyncHostView(model: $0, onOpen: open)
            }) },
            .settingsLanguage: { _, open in AnyView(SettingsStatefulPage(SettingsLanguagePageModel(preferences: preferences, onOpen: open)) {
                SettingsLanguagePage(model: $0, onOpen: open)
            }) },
            .settingsNavigation: { _, _ in AnyView(SettingsNavigationPage()) },
            .settingsKeyboard: { _, open in AnyView(SettingsStatefulPage(keyboardModel(context, open: open)) {
                SettingsKeyboardPage(
                    model: $0,
                    promptSuggestionsHost: {
                        ClientHostNotificationSettings.target(in: context.machines(), preferredID: preferences.document.goatBotEnvironmentId)
                    },
                    onOpen: open
                )
            }) },
            .settingsThreads: { _, open in AnyView(SettingsStatefulPage(SettingsThreadBehaviorPageModel(
                preferences: preferences,
                hostSettings: ClientThreadHostSettings(client: context.client, machines: context.machines, scope: { context.scope.selection }),
                modelFavorites: SettingsModelFavoritesViewModel(
                    service: LiveSettingsHostModelFavoritesService(
                        client: context.client,
                        machines: context.machines,
                        scope: { context.scope.selection },
                        preferences: preferences
                    )
                ),
                onOpen: open
            )) {
                SettingsThreadBehaviorPage(model: $0, onOpen: open)
            }) },
            .settingsFollowUp: { _, open in AnyView(SettingsStatefulPage(SettingsFollowUpsPageModel(preferences: preferences, onOpen: open)) {
                SettingsFollowUpsPage(model: $0, onOpen: open)
            }) },
            .settingsAbout: { _, open in AnyView(SettingsStatefulPage(SettingsAboutViewModel(
                build: SettingsAboutBuildInfo(
                    version: Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "0.0.0",
                    build: Bundle.main.object(forInfoDictionaryKey: "CFBundleVersion") as? String,
                    bundleIdentifier: context.identity.bundleIdentifier,
                    penChannel: context.identity.penChannel
                ),
                canOpen: { !context.hostedByNavigator || context.canOpenExternal($0) },
                onOpen: open
            )) { SettingsAboutPage(model: $0) }) },
            .settingsDiagnostics: { _, _ in AnyView(SettingsStatefulPage(SettingsDiagnosticsViewModel(
                crashes: LocalCrashLogSource(),
                streams: LiveStreamDiagnosticsStore.shared,
                copier: SystemReportCopier(),
                version: Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "0.0.0",
                build: Bundle.main.object(forInfoDictionaryKey: "CFBundleVersion") as? String ?? "dev",
                copiedAt: { Date() }
            )) { SettingsDiagnosticsPage(model: $0) }) },
            .settingsOpenSourceLicenses: { _, open in AnyView(SettingsStatefulPage(SettingsLicensesViewModel(
                provider: BundledOpenSourceLicenseProvider(), onOpen: open, onOpenURL: { url in Task { await SettingsSystemLinks.open(url) } }
            )) { SettingsOpenSourceLicensesPage(model: $0) }) },
            .settingsOpenSourceLicense: { request, open in AnyView(SettingsStatefulPage(SettingsLicensesViewModel(
                provider: BundledOpenSourceLicenseProvider(), onOpen: open, onOpenURL: { url in Task { await SettingsSystemLinks.open(url) } }
            )) { SettingsLicenseNoticePage(model: $0, entryKey: request.params["entryKey"] ?? "") }) },
            .settingsClientStorage: { _, _ in AnyView(SettingsStatefulPage(SettingsClientStorageViewModel(
                service: LibraryClientStorageService(client: context.client, identity: context.identity)
            )) { SettingsClientStoragePage(model: $0) }) },
            .settingsSecretProviders: secretProvidersBuilder(context),
            .settingsArchive: { _, _ in AnyView(SettingsStatefulPage(SettingsArchivedThreadsViewModel(
                source: GoatClientArchivedThreadsSource(client: context.client), machines: context.machines()
            )) { SettingsArchivedThreadsPage(model: $0) }) },
            .settingsLegal: { _, _ in AnyView(SettingsLegalModalHost(embedsStack: !context.hostedByNavigator)) },
        ]
        // GOAT Bot, Channels, Connectors and Agent approvals.
        for (name, builder) in botSettingsBuilders(context) where name == .settingsGoatBot || name == .settingsChannels || name == .settingsConnectors || name == .settingsAgentApprovals {
            builders[name] = builder
        }
        if let accountService = context.accountService {
            // Both pages share it: Delete account records its progress, Account shows it.
            let deletionStore = SettingsAccountDeletionStore()
            builders[.settingsAccount] = { _, open in
                let machine = context.machines().first { $0.status == .online || $0.status == .degraded } ?? context.machines().first
                return AnyView(SettingsStatefulPage(SettingsAccountViewModel(
                    machine: machine, service: accountService, copier: SettingsPasteboardCopier(), onOpen: open,
                    canOpen: { _ in true }, deletionStore: deletionStore
                )) { SettingsAccountPage(model: $0) })
            }
            builders[.settingsAccountDelete] = { _, _ in
                let machine = context.machines().first { $0.status == .online || $0.status == .degraded }
                    ?? context.machines().first
                    ?? SettingsMachineRecord(id: "", label: GoatL10n.sourceText("Computer"), status: .offline)
                return AnyView(SettingsAccountDeleteLoaderHost(machine: machine, service: accountService, store: deletionStore))
            }
        }
        for (name, builder) in scheduledTasksBuilders(context) { builders[name] = builder }
        for (name, builder) in projectOverviewBuilders(context) { builders[name] = builder }
        // Settings > Memory only on a client that serves its calls (P16M-02 rule; RN SettingsMemoryEntryPoints.tsx).
        if context.client.canLoadMemory {
            for (name, builder) in memoryBuilders(context) { builders[name] = builder }
        }
        for (name, builder) in providerAccountsBuilders(context) { builders[name] = builder }
        builders[.settingsEnvironments] = machinesBuilder(context)
        builders[.settingsEnvironmentDetail] = machineDetailBuilder(context)
        builders[.settingsHubNodes] = { _, open in
            AnyView(SettingsStatefulPage(SettingsHubNodesViewModel(
                service: LiveSettingsHubNodesService(client: context.client, machines: context.machines),
                canOpen: context.canOpenExternal,
                onOpen: open
            )) { SettingsHubNodesPage(model: $0) })
        }
        let environmentControlRoutes: [SettingsRouteName] = [
            .settingsEnvironmentNewThreads,
            .settingsEnvironmentSourceControl,
            .settingsEnvironmentAgentBehavior,
            .settingsEnvironmentMaintenance,
        ]
        for route in environmentControlRoutes {
            builders[route] = { request, open in
                if route == .settingsEnvironmentAgentBehavior,
                   request.params["section"] == "computerUse"
                       || (request.params["threadId"]?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty == false),
                   let secClient = context.client as? any GoatSecondarySettingsClientProtocol {
                    return AnyView(SettingsStatefulPage(
                        makeComputerUseAndSkillsViewModel(secClient: secClient, context: context, request: request)
                    ) { model in
                        SettingsComputerUseAndSkillsView(viewModel: model)
                    })
                }
                let localOpenable: Set<SettingsRouteName> = [
                    .settingsThreads,
                    .settingsProjectGrouping,
                    .settingsFollowUp,
                    .settingsEnvironments,
                    .settingsEnvironmentDetail,
                    .settingsClientStorage,
                    .settingsDiagnostics,
                    .settingsGoatBot,
                    .settingsConnectors,
                    .settingsAgentApprovals,
                ]
                let makeState = { () -> SettingsEnvironmentControlsPageState in
                    let focusedID = request.params["environmentId"]
                    let currentMachines = context.machines()
                    let targetIDs: [String]
                    if let focusedID, !focusedID.isEmpty {
                        targetIDs = [focusedID]
                    } else {
                        let selection = context.scope.selection
                        targetIDs = currentMachines
                            .filter { $0.isOnline && selection.includes($0.id) }
                            .map(\.id)
                    }
                    let page = ServerControlsPage(route: route) ?? .agentBehavior
                    let serverModel = SettingsServerControlsModel(
                        page: page,
                        environmentIDs: targetIDs,
                        service: LiveSettingsServerControlsService(client: context.client, machines: context.machines)
                    )
                    serverModel.projectSelected = context.scope.selection.selectedProjectKey != nil
                    let primaryEnvID = targetIDs.first ?? currentMachines.first(where: \.isOnline)?.id
                    let primaryLabel = currentMachines.first(where: { $0.id == primaryEnvID })?.label ?? GoatL10n.sourceText("Computer")
                    let skillsModel: SettingsSkillsModel? = (page == .agentBehavior && primaryEnvID != nil)
                        ? SettingsSkillsModel(
                            environmentID: primaryEnvID ?? "",
                            environmentLabel: primaryLabel,
                            service: LiveSettingsSkillsService(client: context.client)
                        )
                        : nil
                    return SettingsEnvironmentControlsPageState(
                        serverModel: serverModel,
                        skillsModel: skillsModel
                    )
                }
                return AnyView(SettingsStatefulPage(makeState()) { state in
                    SettingsEnvironmentControlsPage(
                        route: route,
                        focusedEnvironmentID: request.params["environmentId"],
                        machines: context.machines(),
                        serverModel: state.serverModel,
                        skillsModel: state.skillsModel,
                        canOpen: { name in
                            context.hostedByNavigator ? context.canOpenExternal(name) : localOpenable.contains(name)
                        },
                        onOpen: open
                    )
                })
            }
        }
        let usageService = ClientUsageService(client: context.client)
        let fleetSource = UsageFleetSource(client: context.client)
        for (name, builder) in usageBuilders(service: usageService, fleetLimits: { UsageFleetLimitsFeed.live(context.client) }) {
            builders[name] = { request, open in AnyView(builder(request, open).environment(\.usageFleetSource, fleetSource)) }
        }
        builders[.settingsProjectGrouping] = { _, open in AnyView(SettingsStatefulPage(SettingsProjectGroupingPageModel(preferences: preferences, onOpen: open)) {
            SettingsProjectGroupingPage(model: $0, onOpen: open)
        }) }
        builders[.settingsOrganization] = builders[.settingsProjectGrouping]
        #if os(iOS)
        builders[.settingsMicrophone] = { _, open in
            let makeModel = { () -> SettingsMicrophonePageModel in
                let onlineEnvs = context.machines()
                    .filter(\.isOnline)
                    .map { SettingsVoiceEnvironmentOption(id: $0.id, label: $0.label) }
                let byokModel = SettingsLiveVoiceByokModel(
                    environments: onlineEnvs,
                    service: LiveSettingsLiveVoiceByokService(client: context.client)
                )
                return SettingsMicrophonePageModel(
                    preferences: preferences,
                    permissionSource: AVAudioSessionMicrophonePermission(),
                    voiceEnvironments: onlineEnvs,
                    liveVoiceByok: byokModel,
                    onOpenSystemSettings: { SystemNotificationSettingsOpener.open() },
                    onOpen: open
                )
            }
            return AnyView(SettingsStatefulPage(makeModel()) { SettingsMicrophonePage(model: $0, onOpen: open) })
        }
        builders[.settingsNotifications] = { _, _ in AnyView(SettingsStatefulPage(SettingsNotificationsViewModel(
            preferences: preferences, notifications: SystemLocalNotificationCenter(),
            hostSettings: ClientHostNotificationSettings(client: context.client, machines: context.machines, preferences: preferences),
            updatePrivacy: { try await context.client.updateNotificationPrivacy($0) },
            onOpenSystemSettings: { SystemNotificationSettingsOpener.open() }
        )) { SettingsNotificationsPage(model: $0) }) }
        #endif
        // The app builds these pages once at start, which is when the saved lock-screen choice has to reach the client.
        SettingsNotificationPrivacySync.restore(preferences) { try await context.client.updateNotificationPrivacy($0) }
        return SettingsPageDestinations(builders: builders)
    }

    @MainActor
    static func keyboardModel(
        _ context: SettingsPageContext, open: @escaping @MainActor (SettingsRouteRequest) -> Void
    ) -> SettingsKeyboardPageModel {
        SettingsKeyboardPageModel(
            preferences: context.preferences,
            promptSuggestionsServing: LivePromptSuggestionsService(
                client: context.client, machines: context.machines, preferences: context.preferences
            ),
            onOpen: open
        )
    }

    /// The Delete account page's model. Its results go through `store`, which the Account page reads.
    @MainActor
    static func accountDeleteModel(
        machine: SettingsMachineRecord, status: SettingsAccountStatus,
        service: any SettingsAccountServing, store: SettingsAccountDeletionStore
    ) -> SettingsAccountDeleteViewModel {
        SettingsAccountDeleteViewModel(
            machine: machine, status: status,
            service: SettingsAccountDeletionRecordingService(base: service, store: store),
            onCompleted: { store.complete(machine.id, notice: $0) }
        )
    }

    /// Builds `SettingsSecondaryOpsViewModel` for `SettingsComputerUseAndSkillsView` when the client
    /// exposes `GoatSecondarySettingsClientProtocol` (mounted via `.settingsEnvironmentAgentBehavior`
    /// with `section=computerUse` or `threadId` from Thread Header `...` → Computer use history).
    @MainActor
    public static func makeComputerUseAndSkillsViewModel(
        context: SettingsPageContext,
        request: SettingsRouteRequest
    ) -> SettingsSecondaryOpsViewModel? {
        guard let secClient = context.client as? any GoatSecondarySettingsClientProtocol else {
            return nil
        }
        return makeComputerUseAndSkillsViewModel(secClient: secClient, context: context, request: request)
    }

    @MainActor
    private static func makeComputerUseAndSkillsViewModel(
        secClient: any GoatSecondarySettingsClientProtocol,
        context: SettingsPageContext,
        request: SettingsRouteRequest
    ) -> SettingsSecondaryOpsViewModel {
        let requestedEnv = request.params["environmentId"]?.trimmingCharacters(in: .whitespacesAndNewlines)
        let currentMachines = context.machines()
        let envID = (requestedEnv?.isEmpty == false ? requestedEnv : nil)
            ?? currentMachines.first(where: \.isOnline)?.id
            ?? currentMachines.first?.id
            ?? ""
        let rawThread = request.params["threadId"]?.trimmingCharacters(in: .whitespacesAndNewlines)
        let threadID = (rawThread?.isEmpty == false) ? rawThread : nil
        return SettingsSecondaryOpsViewModel(
            environmentID: envID,
            threadID: threadID,
            client: secClient
        )
    }

    @MainActor
    public static func computerUseAndSkillsBuilder(_ context: SettingsPageContext) -> Builder {
        { (request: SettingsRouteRequest, _: @escaping @MainActor (SettingsRouteRequest) -> Void) -> AnyView in
            if let secClient = context.client as? any GoatSecondarySettingsClientProtocol {
                return AnyView(SettingsStatefulPage(
                    makeComputerUseAndSkillsViewModel(secClient: secClient, context: context, request: request)
                ) {
                    SettingsComputerUseAndSkillsView(viewModel: $0)
                })
            }
            return AnyView(EmptyView())
        }
    }

    /// Paired hosts ("Machines") with its fleet sheet presenter.
    @MainActor
    private static func machinesBuilder(_ context: SettingsPageContext) -> Builder {
        { (_: SettingsRouteRequest, open: @escaping @MainActor (SettingsRouteRequest) -> Void) -> AnyView in
            let make = { () -> SettingsMachinesPageState in
                let fleet: SettingsFleetSheetPresenter? = context.fleetSheet == nil ? nil : SettingsFleetSheetPresenter()
                var openFleet: (@MainActor () -> Void)?
                if let fleet {
                    openFleet = { fleet.open() }
                }
                let model = SettingsMachinesViewModel(
                    client: GoatCoreMachinesClient(client: context.client),
                    hostExecution: LiveHostExecutionMachineService(client: context.client, machines: context.machines),
                    // The routing choice is a device preference shared with the Environments sheet (lane S1b); mounted
                    // once a pull request feature reads it (`PullRequestRoutingSwitch`).
                    pullRequestRouting: PullRequestRoutingSwitch.showsSection(for: context.client)
                        ? DevicePullRequestRoutingStore { try await context.client.loadWorkspaceSnapshot().machines }
                        : nil,
                    canOpen: context.canOpenExternal,
                    onOpen: open, onOpenFleet: openFleet,
                    onSelectMachine: { id in
                        _ = try? await context.client.selectMachine(id: id)
                    }
                )
                return SettingsMachinesPageState(model: model, fleet: fleet)
            }
            return AnyView(SettingsStatefulPage(make()) { state in
                SettingsMachinesPage(model: state.model, fleet: state.fleet, fleetSheet: context.fleetSheet)
            })
        }
    }

    /// One machine's detail; Add route opens Add Environment once it is registered.
    @MainActor
    static func machineDetailModel(_ context: SettingsPageContext, environmentID: String,
                                   open: @escaping @MainActor (SettingsRouteRequest) -> Void) -> SettingsMachineDetailViewModel {
        let overrides = SettingsMachineDeviceOverridesStore.shared
        return SettingsMachineDetailViewModel(
            environmentID: environmentID, client: GoatCoreMachinesClient(client: context.client, overridesStore: overrides),
            canOpen: { name in
                if name == .settingsProviderAccounts && !context.hostedByNavigator {
                    return context.client.canLoadProviderAccounts
                }
                return context.canOpenExternal(name)
            }, onOpen: open,
            onRemoved: { DevicePullRequestRoutingStore.forget(environmentID: $0) },
            onSetAsHub: { hubID in
                overrides.setSelectedHubID(hubID)
            },
            memoryReachable: context.client.canLoadMemory,
            providerClient: context.client, scope: context.scope, scopeMachines: context.machines,
            overridesStore: overrides,
            skillsService: LiveSettingsSkillsService(client: context.client),
            dependentLabelsProvider: { envID in
                unwrapLiveClient(context.client)?.dependentFleetPeerLabels(forHubEnvironmentID: envID) ?? []
            }
        )
    }

    @MainActor
    private static func machineDetailBuilder(_ context: SettingsPageContext) -> Builder {
        { (request: SettingsRouteRequest, open: @escaping @MainActor (SettingsRouteRequest) -> Void) -> AnyView in
            AnyView(SettingsStatefulPage(machineDetailModel(context, environmentID: request.params["environmentId"] ?? "", open: open)) {
                SettingsMachineDetailPage(model: $0)
            })
        }
    }
}

/// Retains Server Controls + Skills models for the life of a pushed Server Controls destination.
private final class SettingsEnvironmentControlsPageState {
    let serverModel: SettingsServerControlsModel
    let skillsModel: SettingsSkillsModel?

    init(serverModel: SettingsServerControlsModel, skillsModel: SettingsSkillsModel?) {
        self.serverModel = serverModel
        self.skillsModel = skillsModel
    }
}

/// Re-syncs host appearance when the user turns "Sync computer theme" on (`P1-27`).
private struct SettingsAppearanceSyncHostView: View {
    @Bindable var model: SettingsAppearancePageModel
    let onOpen: (SettingsRouteRequest) -> Void

    var body: some View {
        SettingsAppearancePage(model: model, onOpen: onOpen)
            .onChange(of: model.syncHostTheme) { _, enabled in
                guard enabled else { return }
                Task { await model.loadHostAppearance() }
            }
    }
}

/// Loads current account status before displaying Delete account when navigated directly.
private struct SettingsAccountDeleteLoaderHost: View {
    @Environment(\.goatPalette) private var palette
    let machine: SettingsMachineRecord
    let service: any SettingsAccountServing
    let store: SettingsAccountDeletionStore
    @State private var model: SettingsAccountDeleteViewModel?
    @State private var error: String?

    var body: some View {
        Group {
            if let model {
                SettingsAccountDeletePage(model: model)
            } else if let error {
                ScrollView {
                    Text(error)
                        .font(.subheadline)
                        .foregroundStyle(palette.danger.color)
                        .padding(20)
                }
                .background(palette.screen.color)
                .navigationTitle(SettingsRouteName.settingsAccountDelete.title)
            } else {
                ProgressView()
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .background(palette.screen.color)
                    .navigationTitle(SettingsRouteName.settingsAccountDelete.title)
            }
        }
        .task {
            guard model == nil else { return }
            do {
                let status = try await service.loadStatus(machineID: machine.id)
                model = SettingsPageDestinations.accountDeleteModel(machine: machine, status: status, service: service, store: store)
            } catch {
                self.error = SettingsHostErrorText.message(error, fallback: SettingsAccountCopy.loadError)
            }
        }
    }
}

/// Legal as a full-screen modal with its own close (RN LEGAL_DOCUMENT_HEADER_OPTIONS). The model is made with the page: at the
/// root of a stack `onAppear` does not run while the page draws nothing, so a page that waits for it stays blank, without Close.
private struct SettingsLegalModalHost: View {
    @Environment(\.dismiss) private var dismiss
    let embedsStack: Bool

    var body: some View {
        if embedsStack {
            NavigationStack { page }
        } else {
            page
        }
    }

    private var page: some View {
        SettingsStatefulPage(SettingsLegalViewModel(
            onClose: { dismiss() },
            onOpenURL: { url in Task { await SettingsSystemLinks.open(url) } }
        )) { SettingsLegalPage(model: $0) }
    }
}

/// One document of trygoat.ai over the page that links to it. A page that does not load shows why, a retry and a contact.
struct LegalDocumentSheet: View {
    @Environment(\.dismiss) private var dismiss
    let document: LegalDocument

    var body: some View {
        NavigationStack {
            SettingsStatefulPage(SettingsLegalViewModel(
                document: document,
                onClose: { dismiss() },
                onOpenURL: { url in Task { await SettingsSystemLinks.open(url) } }
            )) { SettingsLegalPage(model: $0) }
        }
    }
}

/// Opens links outside the app (RN Linking.openURL).
enum SettingsSystemLinks {
    @MainActor
    static func open(_ url: URL) async -> Bool {
        #if canImport(UIKit)
        return await UIApplication.shared.open(url)
        #else
        return false
        #endif
    }
}

/// Copies report text to the pasteboard (RN tryCopyTextWithHaptic).
@MainActor
public final class SystemReportCopier: SettingsReportCopying {
    public init() {}

    public func copy(_ text: String) -> Bool {
        #if canImport(UIKit)
        UIPasteboard.general.string = text
        let ok = UIPasteboard.general.string == text
        if ok { GoatHaptics.shared.selectionTick() }
        return ok
        #else
        return false
        #endif
    }
}
