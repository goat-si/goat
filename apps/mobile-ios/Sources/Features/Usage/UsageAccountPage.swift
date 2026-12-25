import Foundation
import Observation
import SwiftUI

/// RN UsageLimitsPooled.tsx:148-167. Absent environmentIds represents all environments.
func usageAccountRequest(account: UsageLimitAccount, environmentIDs: [String]?, canOpen: Bool) -> SettingsRouteRequest? {
    guard canOpen else { return nil }
    var params = ["accountKey": account.id]
    if let ids = environmentIDs { params["environmentIds"] = ids.joined(separator: ",") }
    if let window = account.windows.first, let kind = window.kind {
        params["windowId"] = window.id
        params["windowKind"] = kind
    }
    return SettingsRouteRequest(.settingsUsageAccount, params: params)
}

/// A row is interactive only when the account route is available.
@MainActor
func usageAccountAction(account: UsageLimitAccount, environmentIDs: [String]?, canOpen: Bool,
                        onOpen: @escaping (SettingsRouteRequest) -> Void) -> (() -> Void)? {
    guard let request = usageAccountRequest(account: account, environmentIDs: environmentIDs, canOpen: canOpen) else { return nil }
    return { onOpen(request) }
}

/// RN packages/shared/src/quotaVerdict.ts:41-69 and usageLimits.ts:205-218,254-257.
func freshUsageAccount(_ account: UsageLimitAccount, now: Date) -> UsageLimitAccount {
    var result = account
    if account.windows.isEmpty, account.status == .unknown, account.unreadableReason == nil, let note = account.note, !note.isEmpty {
        // An own computer's report carries the host's `statusDetail` in its note.
        result.unreadableReason = note
        result.note = nil
    }
    result.windows = account.windows.filter { window in
        // `!(now < reset)` means `reset <= now`. Foundation's concrete `Date <=` and `>=` are back-deployed before
        // macOS / iOS 27.2, and on a 27.2 build whose Foundation lacks the symbol the thunk calls address 0
        // (EXC_BAD_ACCESS in this filter on macOS 27.2 26B5091g). `<` is Comparable's own requirement.
        if let reset = window.resetsAt, !(now < reset) { return false }
        guard let observed = window.observedAt ?? account.checkedAt else { return true }
        let age = now.timeIntervalSince(observed)
        return (age.isFinite && age <= 300) || (window.exhausted ?? (window.usedPercent >= 100))
    }
    let hasTimedReading = account.checkedAt != nil || account.windows.contains { $0.observedAt != nil || $0.resetsAt != nil }
    if !account.windows.isEmpty && hasTimedReading && result.status != .paused && result.status != .reauth {
        let exhausted = result.windows.filter { $0.exhausted ?? ($0.usedPercent >= 100) }
        result.status = result.windows.isEmpty ? .unknown : exhausted.isEmpty ? .ready : .blocked
        result.releaseAt = exhausted.isEmpty || exhausted.contains(where: { $0.resetsAt == nil })
            ? nil : exhausted.compactMap(\.resetsAt).max()
    }
    return result
}

/// Whether a report checked at next replaces one checked at previous (nil outer: none seen yet; an undated
/// report is the oldest).
private func isNewer(_ next: Date?, than previous: Date??) -> Bool {
    guard let previous else { return true }
    guard let next else { return false }
    return previous.map { next > $0 } ?? true
}

/// Pools same-key accounts for the Remaining board and its account route.
func pooledUsageAccounts(_ environments: [UsageEnvironmentRecord], now: Date = Date()) -> [UsageLimitAccount] {
    var accounts: [UsageLimitAccount] = []
    // The shown balance is the newest report that carries reset credits, chosen apart from the windows
    // (usageLimits.ts:170-218 balanceSources, usageCreditSource.ts:23-34). An undated report is the oldest.
    var creditCheckedAt: [String: Date?] = [:]
    // The plan comes from the newest dated report that names one (usageLimits.ts:197-204, 249).
    var planCheckedAt: [String: Date?] = [:]
    for report in environments.flatMap(\.limits) {
        let account = freshUsageAccount(report, now: now)
        guard let index = accounts.firstIndex(where: { $0.id == account.id }) else {
            accounts.append(account)
            if account.resetCredits != nil { creditCheckedAt[account.id] = .some(account.checkedAt) }
            if account.plan?.isEmpty == false { planCheckedAt[account.id] = .some(account.checkedAt) }
            continue
        }
        if let credits = account.resetCredits {
            // Manage rights and redemption routing stay with a report that can actually redeem
            // (`creditReportWins` prefers a manageable source), while balance/expiry follows the newest report.
            let existing = accounts[index].resetCredits
            let existingCanManage = existing?.canManage ?? false
            let newer = isNewer(account.checkedAt, than: creditCheckedAt[account.id])
            if let existing {
                var merged = existing
                if newer {
                    merged.availableCount = credits.availableCount
                    merged.expiresIn = credits.expiresIn
                    merged.nextExpiresAt = credits.nextExpiresAt
                    creditCheckedAt[account.id] = .some(account.checkedAt)
                }
                if credits.canManage && (!existingCanManage || newer) {
                    merged.canManage = true
                    merged.environmentID = credits.environmentID
                    merged.providerInstanceID = credits.providerInstanceID
                    merged.nextCreditID = credits.nextCreditID
                    merged.options = credits.options
                } else if !existingCanManage && newer {
                    merged.environmentID = credits.environmentID
                    merged.providerInstanceID = credits.providerInstanceID
                    merged.nextCreditID = credits.nextCreditID
                    merged.options = credits.options
                }
                accounts[index].resetCredits = merged
            } else {
                accounts[index].resetCredits = credits
                creditCheckedAt[account.id] = .some(account.checkedAt)
            }
        }
        if let plan = account.plan, !plan.isEmpty, isNewer(account.checkedAt, than: planCheckedAt[account.id]) {
            accounts[index].plan = plan
            planCheckedAt[account.id] = .some(account.checkedAt)
        }
        // A computer that could not read the account never hides another computer's reading.
        let isNewest = account.checkedAt.map { next in accounts[index].checkedAt.map { next > $0 } ?? true } ?? false
        let wasUnreadable = accounts[index].unreadableReason != nil, isUnreadable = account.unreadableReason != nil
        if wasUnreadable != isUnreadable ? wasUnreadable : isNewest {
            // The fresher report wins the windows and its own limits fields (usageLimits.ts:213, 254-257).
            accounts[index].windows = account.windows
            accounts[index].unreadableReason = account.unreadableReason
            accounts[index].note = account.note
            accounts[index].checkedAt = account.checkedAt
            accounts[index].status = account.status
            accounts[index].releaseAt = account.releaseAt
            accounts[index].zeroSpendCap = account.zeroSpendCap
        }
        for label in account.signedInLabels where !accounts[index].signedInLabels.contains(label) {
            accounts[index].signedInLabels.append(label)
        }
    }
    return accounts
}

/// Resolves the account against the current snapshot, rather than retaining a stale row.
/// RN UsageLimitsPooled.tsx:384-405,416-419.
@Observable @MainActor
final class UsageAccountViewModel {
    let request: SettingsRouteRequest
    private let service: (any UsageServiceProtocol)?
    private(set) var snapshot: UsageSnapshot
    private(set) var loading = false
    private(set) var error: String?
    private(set) var creditStatus: String?
    private(set) var creditIsError = false
    private(set) var redeeming = false

    init(request: SettingsRouteRequest, service: (any UsageServiceProtocol)? = nil, initialSnapshot: UsageSnapshot = .noEnvironments) {
        self.request = request
        self.service = service
        self.snapshot = initialSnapshot
    }

    var account: UsageLimitAccount? { account(at: Date()) }

    func account(at now: Date) -> UsageLimitAccount? {
        let ids = request.params["environmentIds"].map { Set($0.split(separator: ",").map(String.init)) }
        let environments = snapshot.environments.filter { environment in ids.map { $0.contains(environment.id) } ?? true }
        // RN rebuilds the selected board and resolves its group (UsageLimitsPooled.tsx:392-405).
        return pooledUsageAccounts(environments, now: now).first { $0.id == request.params["accountKey"] }
    }

    var window: UsageLimitWindow? { window(of: account) }

    func window(of account: UsageLimitAccount?) -> UsageLimitWindow? {
        guard let id = request.params["windowId"], let kind = request.params["windowKind"] else { return nil }
        return account?.windows.first { $0.id == id && $0.kind == kind }
    }

    func refresh() async {
        guard let service, !loading else { return }
        loading = true
        defer { loading = false }
        do {
            snapshot = try await service.loadUsage(window: usageRangeWindow(.sevenDays, now: Date(), timeZone: .current))
            error = nil
        } catch {
            self.error = error.localizedDescription
        }
    }

    func redeemCredit(creditID: String? = nil, locale: Locale? = nil) async {
        guard let service, let account, !redeeming else { return }
        redeeming = true
        creditStatus = nil
        creditIsError = false
        let targetAccountID = account.resetCredits?.providerInstanceID ?? account.id
        let envID = account.resetCredits?.environmentID
        let effectiveCreditID = creditID ?? account.resetCredits?.nextCreditID
        defer { redeeming = false }
        do {
            let result = try await service.consumeResetCredit(
                accountID: targetAccountID,
                environmentID: envID,
                creditID: effectiveCreditID
            )
            creditStatus = UsageFormatting.resetCreditFeedback(result, locale: locale)
            creditIsError = result.outcome != .reset
            if result.outcome == .reset {
                await refresh()
            }
        } catch {
            creditStatus = error.localizedDescription
            creditIsError = true
        }
    }
}

struct UsageAccountPage: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @State var model: UsageAccountViewModel
    var body: some View {
        // Freshness and countdowns move with the minute, as RN useNowMinuteMs (UsageLimitsSection.tsx:323).
        TimelineView(.everyMinute) { context in
            content(now: context.date)
        }
    }

    @ViewBuilder
    private func content(now: Date) -> some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        Group {
            if let account = model.account(at: now) {
                UsageAccountDetail(
                    account: account,
                    now: now,
                    selectedWindow: model.window(of: account),
                    creditStatus: model.creditStatus,
                    creditIsError: model.creditIsError,
                    redeeming: model.redeeming,
                    onRedeem: { creditID in Task { await model.redeemCredit(creditID: creditID, locale: effectiveLocale) } }
                )
            } else if model.loading {
                ProgressView()
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .background(palette.screen.color)
            } else if let error = model.error {
                ScrollView {
                    Text(GoatCoreErrorText.shown(error, locale: effectiveLocale))
                        .font(GoatTokens.Typography.body)
                        .foregroundStyle(palette.danger.color)
                        .multilineTextAlignment(.center)
                        .frame(maxWidth: .infinity)
                        .padding(.horizontal, 24)
                        .padding(.vertical, 48)
                }
                .background(palette.screen.color)
            } else {
                ScrollView {
                    Text(GoatL10n.sourceText("This account is no longer reporting limits on the selected environments."))
                        .font(GoatTokens.Typography.body)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .multilineTextAlignment(.center)
                        .frame(maxWidth: .infinity)
                        .padding(.horizontal, 24)
                        .padding(.vertical, 48)
                }
                .background(palette.screen.color)
            }
        }
        .navigationTitle(GoatL10n.string(.settingsAccount, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
        #if os(iOS)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .task { await model.refresh() }
        .refreshable { await model.refresh() }
    }
}

/// RN `startNewTask`: a bare draft takes the workspace's New thread destination (`NewTaskDraftModelCache`).
@MainActor
func startThreadFromUsage(_ navigator: GoatNavigator?) {
    guard let navigator else { return }
    let draft = GoatRoute.thread(.draft(GoatThreadDraft()))
    if navigator.registry.canDraw(draft) {
        navigator.selectDetail(draft)
    } else if navigator.canOpen(.newTaskProject) {
        navigator.navigate(.newTaskProject(defaultMachine: true))
    }
}

/// What a pushed Usage page keeps for its life.
@MainActor
private final class UsagePageState {
    let model: UsageViewModel
    let fleetLimits: UsageFleetLimitsFeed?

    init(model: UsageViewModel, fleetLimits: UsageFleetLimitsFeed?) {
        self.model = model
        self.fleetLimits = fleetLimits
    }
}

/// The Usage route. New thread needs the app navigator, which only the view environment has.
private struct UsageRoutePage: View {
    @Environment(GoatNavigator.self) private var navigator: GoatNavigator?
    let state: UsagePageState
    let open: @MainActor (SettingsRouteRequest) -> Void
    let canOpen: @MainActor (SettingsRouteName) -> Bool

    var body: some View {
        let model = state.model
        UsageScreenView(
            viewModel: model,
            onOpenConnections: { open(SettingsRouteRequest(.settingsEnvironments)) },
            onStartThread: { startThreadFromUsage(navigator) },
            onOpenUsageAccount: { open($0) },
            canOpenUsageAccount: { canOpen(.settingsUsageAccount) },
            onSelectMachine: { machine in
                model.selectPeer(UsagePeer(id: machine.id, name: machine.name, viaEnvironmentID: "", online: machine.status == .reporting))
            },
            onManageChatGPTUsage: {
                if let url = URL(string: "https://chatgpt.com/codex/settings/usage") {
                    Task { _ = await SettingsSystemLinks.open(url) }
                }
            }
        )
        .followingFleetLimits(state.fleetLimits)
    }
}

extension SettingsPageDestinations {
    @MainActor static func usageBuilders(
        service: any UsageServiceProtocol,
        fleetLimits: @escaping @MainActor () -> UsageFleetLimitsFeed? = { nil },
        canOpen: @escaping @MainActor (SettingsRouteName) -> Bool = { _ in true }
    ) -> [SettingsRouteName: Builder] {
        [
            .settingsUsage: { request, open in
                AnyView(SettingsStatefulPage(UsagePageState(
                    model: UsageViewModel(service: service, tabParam: request.params["tab"]),
                    fleetLimits: fleetLimits()
                )) { UsageRoutePage(state: $0, open: open, canOpen: canOpen) })
            },
            .settingsUsageAccount: { request, _ in
                AnyView(UsageAccountPage(model: UsageAccountViewModel(request: request, service: service)))
            },
        ]
    }
}
