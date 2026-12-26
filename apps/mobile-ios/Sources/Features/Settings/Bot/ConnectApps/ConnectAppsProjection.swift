import Foundation

/// The states an app can show. The raw values match the names the shared core uses.
enum ConnectAppsState: String, CaseIterable, Sendable {
    case notConnected = "not_connected"
    case connecting
    case connected
    case needsSignIn = "needs_sign_in"
    case failed
    case cancelled
    case pendingApproval = "pending_approval"
    case needsReconsent = "needs_reconsent"

    /// The person has something to do before a bot can use the app. A sign-in is asked for by account (asksToSignIn).
    var needsAttention: Bool { [.failed, .pendingApproval, .needsReconsent].contains(self) }
}

enum ConnectAppsTopic: String, CaseIterable, Sendable {
    case productivity, communication, developer, design, device
}

/// The one thing a tap on the row's button does.
enum ConnectAppsAction: Equatable, Sendable {
    case connect, install, setUpClient, signInAgain, retry
    case reviewApproval, reviewAccess, confirmAI, turnOn
    case openChannels
    case addOnComputer, details
}

/// How a sign-in starts. A computer with GOAT's own Google client sends another auth mode, and the same row turns one-tap.
enum ConnectAppsSignInMode: Equatable, Sendable {
    case oneTap, ownClient, unavailable
}

/// Why an app shows no button that would finish it here.
enum ConnectAppsNote: Equatable, Sendable {
    case turnedOff, finishOnComputer, approvalExpired
    /// Nobody can connect it yet.
    case needsProviderApproval, notReleased
    /// Another AI would get its data now than the one the person agreed to.
    case aiChanged
}

/// What this phone is doing with an app right now. The computer does not report it.
enum ConnectAppsActivity: Equatable, Sendable {
    case connecting, cancelled, failed
}

struct ConnectApp: Identifiable, Equatable, Sendable {
    let id: String
    let name: String
    /// Catalog id, or the connector's own id. Picks the icon, the description and the topic.
    let brandID: String
    let summary: String
    let connector: SettingsBotConnector?
    let topic: ConnectAppsTopic?
    let isFeatured: Bool
    let isMacOnly: Bool
    let isChannel: Bool
    let signInMode: ConnectAppsSignInMode
    /// A Google client of the person's own is in use, so a wrong one can be replaced.
    var canChangeClient = false
    /// What the computer says, without this phone's own activity.
    let hostState: ConnectAppsState
    let state: ConnectAppsState
    let action: ConnectAppsAction
    let note: ConnectAppsNote?
    /// An account is signed out. The app can still be connected, because its other accounts work.
    var needsReauth = false

    /// Turning an app off ends the reminder.
    var asksToSignIn: Bool { needsReauth && connector?.enabled == true }

    var isInstalled: Bool { connector != nil || (isChannel && hostState == .connected) }

    /// The signed-in address, else a name the person gave. The computer's placeholder "default" is not a name.
    var accountName: String? {
        guard let accounts = connector?.accounts, !accounts.isEmpty else { return nil }
        let account = accounts.first { $0.isDefault } ?? accounts[0]
        if let email = account.email { return email }
        return account.givenName
    }

    /// Nobody can connect it now. An app that is connected already is not one of these.
    var isUnavailable: Bool { note == .needsProviderApproval || note == .notReleased }
}

extension SettingsConnectorAccount {
    /// Nil when the computer only repeats its own id because the provider sent no name.
    var givenName: String? { label == id || label.lowercased() == "default" ? nil : label }
}

struct ConnectAppsInput: Equatable, Sendable {
    var connectors: [SettingsBotConnector] = []
    var builtIns: [SettingsConnectorBuiltIn] = []
    var catalog: SettingsConnectorCatalog = .empty
    var approvals: [SettingsConnectorApproval] = []
    var activity: [String: ConnectAppsActivity] = [:]
    var appsToConfirm: Set<String> = []
    var opensChannels = true
}

struct ConnectAppsSection: Identifiable, Equatable, Sendable {
    enum Kind: String, Sendable { case attention, recommended, featured, more }
    let kind: Kind
    let apps: [ConnectApp]
    var id: String { kind.rawValue }
}

/// Everything the Connect Apps screen shows, as typed values without words. `make` is the only entry point, so the shared
/// core can take over by replacing this file.
struct ConnectAppsProjection: Equatable, Sendable {
    let apps: [ConnectApp]
    let recommendedIDs: [String]
    let connectedCount: Int
    let showsReauthDot: Bool
    let topics: [ConnectAppsTopic]

    static let empty = ConnectAppsProjection(apps: [], recommendedIDs: [], connectedCount: 0, showsReauthDot: false, topics: [])

    static func make(_ input: ConnectAppsInput) -> ConnectAppsProjection {
        let entries = input.catalog.entries.filter { $0.availability == "ready" }
        var used: Set<String> = []
        var apps: [ConnectApp] = []
        for connector in input.connectors {
            let entry = entries.first { $0.id == connector.catalogPresetID } ?? entries.first { $0.id == connector.id }
            if let entry { used.insert(entry.id) }
            if isClosed(connector, in: input.catalog), !hasSomethingToDisconnect(connector) { continue }
            apps.append(installed(connector, entry: entry, input: input))
        }
        for entry in entries where !used.contains(entry.id) && !input.catalog.isClosedGoogleApp(connectorID: entry.id, presetID: nil) {
            if let platform = entry.channelPlatform {
                apps.append(channel(platform, name: entry.displayName, entry: entry, input: input))
            } else {
                apps.append(available(entry, input: input))
            }
        }
        let platforms = Set(entries.compactMap(\.channelPlatform))
        for item in input.builtIns where !platforms.contains(item.platform) {
            apps.append(channel(item.platform, name: item.displayName, entry: nil, input: input))
        }
        let present = Set(apps.compactMap(\.topic))
        return ConnectAppsProjection(
            apps: apps,
            recommendedIDs: input.catalog.recommendedIDs.isEmpty ? localRecommended : input.catalog.recommendedIDs,
            connectedCount: apps.count { $0.hostState == .connected },
            showsReauthDot: apps.contains(where: \.asksToSignIn),
            topics: ConnectAppsTopic.allCases.filter(present.contains)
        )
    }

    // MARK: Closed Google apps

    private static func isClosed(_ connector: SettingsBotConnector, in catalog: SettingsConnectorCatalog) -> Bool {
        catalog.isClosedGoogleApp(connectorID: connector.id, presetID: connector.catalogPresetID)
    }

    /// A Google app nobody can connect is not listed as a placeholder (App Review 2.1(a)). One that was connected stays, so that the
    /// person can sign out of it.
    private static func hasSomethingToDisconnect(_ connector: SettingsBotConnector) -> Bool {
        !connector.accounts.isEmpty || ["connected", "needs_reconsent", "expired"].contains(connector.onboardingState)
    }

    // MARK: One app

    private static func installed(
        _ connector: SettingsBotConnector, entry: SettingsConnectorCatalogEntry?, input: ConnectAppsInput
    ) -> ConnectApp {
        let brandID = entry?.id ?? connector.catalogPresetID ?? connector.id
        let mode = signInMode(
            oauth: connector.oauthSupported, authMode: entry?.authMode, brandID: brandID,
            hasClient: entry?.managedOAuthClient == true || input.catalog.ownClientIDs.contains(connector.id)
        )
        let ownsClient = entry?.managedOAuthClient != true
            && signInMode(oauth: connector.oauthSupported, authMode: entry?.authMode, brandID: brandID, hasClient: false) == .ownClient
        let approval = input.approvals.contains { approval in
            guard approval.connectorID == connector.id, case .install = approval.details else { return false }
            return true
        }
        var host = hostRule(connector, mode: mode, hasApproval: approval)
        let isClosed = isClosed(connector, in: input.catalog)
        let reason = unavailable(entry) ?? (isClosed ? .notReleased : nil)
        if host.state == .connected, input.appsToConfirm.contains(connector.id) {
            // No answer counts while the computer cannot hold anyone to it. Signing out is still possible.
            host = Rule(.needsReconsent, isClosed ? .details : .confirmAI, .aiChanged)
        } else if host.state != .connected, let reason {
            // What already works keeps working. Everything else would end at a sign-in nobody can finish.
            host = Rule(.notConnected, .details, reason)
        } else if reason != nil {
            host = Rule(.connected, .details)
        }
        var state = host.state
        var action = host.action
        let canRetry = !state.isSettled && (reason == nil || host.note != reason)
        switch input.activity[connector.id] {
        case .connecting where state != .pendingApproval && state != .needsReconsent: state = .connecting
        case .cancelled where canRetry: (state, action) = (.cancelled, .retry)
        case .failed where canRetry: (state, action) = (.failed, .retry)
        default: break
        }
        return ConnectApp(
            id: connector.id, name: shortName(connector.displayName), brandID: brandID, summary: entry?.summary ?? "", connector: connector,
            topic: topic(entry?.topic, brandID: brandID), isFeatured: isFeatured(entry, in: input.catalog),
            isMacOnly: entry?.macOSOnly ?? false, isChannel: false, signInMode: mode,
            canChangeClient: ownsClient && host.action != .setUpClient, hostState: host.state, state: state,
            action: action, note: host.note, needsReauth: host.needsReauth
        )
    }

    /// The row says elsewhere that an app needs a Mac.
    private static func shortName(_ name: String) -> String { name.hasSuffix(" (macOS)") ? String(name.dropLast(8)) : name }

    private struct Rule {
        let state: ConnectAppsState, action: ConnectAppsAction, note: ConnectAppsNote?, needsReauth: Bool
        init(_ state: ConnectAppsState, _ action: ConnectAppsAction, _ note: ConnectAppsNote? = nil, needsReauth: Bool = false) {
            self.state = state; self.action = action; self.note = note; self.needsReauth = needsReauth
        }
    }

    /// One rule after the other. The order matters: a failed check after a sign-in must not read as "sign in again", and
    /// an app the computer switched off after a denied or failed install cannot be switched on from here.
    /// Signed-out accounts follow signedOutAccountRule in crates/goat2-client-core/tests/fixtures/connect_apps_projection.json.
    private static func hostRule(_ connector: SettingsBotConnector, mode: ConnectAppsSignInMode, hasApproval: Bool) -> Rule {
        let state = connector.onboardingState, health = connector.health
        let canSignIn = mode != .unavailable
        let needsReauth = canSignIn && !connector.signedOutAccounts.isEmpty
        let allSignedOut = canSignIn && connector.isEveryAccountSignedOut
        let signedOut = connector.enabled ? Rule(.needsSignIn, .signInAgain, needsReauth: true) : Rule(.needsSignIn, .turnOn, .turnedOff, needsReauth: true)
        if state == "pending_approval" {
            return hasApproval ? Rule(.pendingApproval, .reviewApproval) : Rule(.pendingApproval, .details, .approvalExpired)
        }
        if state == "needs_reconsent" || health == "needs_reconsent" {
            // Allowing the tools cannot help while nobody is signed in.
            if allSignedOut { return signedOut }
            return connector.surfaceHash == nil ? Rule(.needsReconsent, .details, .finishOnComputer) : Rule(.needsReconsent, .reviewAccess)
        }
        if state == "auth_in_progress" || state == "verifying" { return Rule(.connecting, .details) }
        if state == "failed" { return Rule(.failed, .details, .finishOnComputer) }
        if state == "disabled" { return Rule(.notConnected, .details, .finishOnComputer) }
        if allSignedOut { return signedOut }
        if !connector.enabled { return Rule(.notConnected, .turnOn, .turnedOff, needsReauth: needsReauth) }
        if ["refused", "unreachable", "degraded", "stopped"].contains(health) {
            return canSignIn ? Rule(.failed, .retry, needsReauth: needsReauth) : Rule(.failed, .details, .finishOnComputer)
        }
        if state == "expired" || (health == "needs_auth" && !connector.accounts.isEmpty) {
            return canSignIn ? signedOut : Rule(.needsSignIn, .details, .finishOnComputer)
        }
        if state == "connected", health == "healthy" {
            return Rule(.connected, needsReauth ? .signInAgain : .details, needsReauth: needsReauth)
        }
        switch mode {
        case .oneTap: return Rule(.notConnected, needsReauth ? .signInAgain : .connect, needsReauth: needsReauth)
        case .ownClient: return Rule(.notConnected, .setUpClient, needsReauth: needsReauth)
        case .unavailable: return Rule(.notConnected, .details, .finishOnComputer)
        }
    }

    private static func available(_ entry: SettingsConnectorCatalogEntry, input: ConnectAppsInput) -> ConnectApp {
        let reason = unavailable(entry)
        let canInstall = input.catalog.phoneCanInstall && !entry.macOSOnly && entry.oauthSupported && reason == nil
        let mode = signInMode(oauth: entry.oauthSupported, authMode: entry.authMode, brandID: entry.id, hasClient: entry.managedOAuthClient)
        var state = ConnectAppsState.notConnected
        switch input.activity[entry.id] {
        case .connecting: state = .connecting
        case .failed where canInstall: state = .failed
        default: break
        }
        return ConnectApp(
            id: entry.id, name: shortName(entry.displayName), brandID: entry.id, summary: entry.summary, connector: nil,
            topic: topic(entry.topic, brandID: entry.id), isFeatured: isFeatured(entry, in: input.catalog),
            isMacOnly: entry.macOSOnly, isChannel: false, signInMode: mode, hostState: .notConnected, state: state,
            action: reason != nil ? .details : canInstall ? .install : .addOnComputer, note: reason ?? (canInstall ? nil : .finishOnComputer)
        )
    }

    /// A reason this version does not know still means that nobody can connect the app.
    private static func unavailable(_ entry: SettingsConnectorCatalogEntry?) -> ConnectAppsNote? {
        guard let reason = entry?.unavailableReason else { return nil }
        return reason == "needs_provider_approval" ? .needsProviderApproval : .notReleased
    }

    private static func channel(
        _ platform: String, name: String, entry: SettingsConnectorCatalogEntry?, input: ConnectAppsInput
    ) -> ConnectApp {
        let connected = input.builtIns.first { $0.platform == platform }?.connected ?? false
        let state: ConnectAppsState = connected ? .connected : .notConnected
        let reason = connected ? nil : unavailable(entry)
        let opens = reason == nil && input.opensChannels
        return ConnectApp(
            id: "channel:" + platform, name: name, brandID: platform, summary: entry?.summary ?? "", connector: nil,
            topic: topic(entry?.topic, brandID: platform), isFeatured: isFeatured(entry, in: input.catalog),
            isMacOnly: false, isChannel: true, signInMode: .unavailable, hostState: state, state: state,
            action: opens ? .openChannels : .details, note: reason ?? (opens ? nil : .finishOnComputer)
        )
    }

    private static func signInMode(oauth: Bool, authMode: String?, brandID: String, hasClient: Bool) -> ConnectAppsSignInMode {
        guard oauth else { return .unavailable }
        if hasClient { return .oneTap }
        if let authMode { return authMode == "oauth_byo_client_id" ? .ownClient : .oneTap }
        return ConnectAppsGoogle.isWorkspaceApp(brandID) ? .ownClient : .oneTap
    }

    // MARK: Topics and picks for computers that send none

    private static let localTopics: [String: ConnectAppsTopic] = [
        "gmail": .communication, "slack": .communication, "discord": .communication, "telegram": .communication,
        "google-calendar": .productivity, "google-drive": .productivity, "google-docs": .productivity,
        "google-sheets": .productivity, "google-slides": .productivity, "notion": .productivity,
        "linear": .developer, "github": .developer, "sentry": .developer, "supabase": .developer, "cloudflare": .developer,
        "figma": .design, "apple-apps": .device,
    ]
    private static let localRecommended = ["google-calendar", "gmail", "notion", "slack", "google-drive"]
    private static let localFeatured: Set<String> = ["google-drive", "linear", "figma", "slack", "telegram"]

    /// A topic this version does not know stays under All.
    private static func topic(_ sent: String?, brandID: String) -> ConnectAppsTopic? {
        if let sent { return ConnectAppsTopic(rawValue: sent) }
        return localTopics[brandID]
    }

    private static func isFeatured(_ entry: SettingsConnectorCatalogEntry?, in catalog: SettingsConnectorCatalog) -> Bool {
        guard let entry else { return false }
        return catalog.entries.contains(where: \.featured) ? entry.featured : localFeatured.contains(entry.id)
    }
}

private extension ConnectAppsState {
    /// A cancelled or failed try does not replace what is still true about the app.
    var isSettled: Bool { [.connected, .pendingApproval, .needsReconsent].contains(self) }
}

// MARK: - What the screen lists

extension ConnectAppsProjection {
    static let recommendedLimit = 4

    /// Every app exactly once.
    var sections: [ConnectAppsSection] {
        let attention = apps.filter { $0.hostState.needsAttention || $0.hostState == .needsSignIn && $0.connector?.enabled == true || $0.asksToSignIn }
        var placed = Set(attention.map(\.id))
        let recommended = recommendedIDs
            .compactMap { id in apps.first { $0.brandID == id && $0.hostState == .notConnected && !$0.isUnavailable && !placed.contains($0.id) } }
            .prefix(Self.recommendedLimit)
        placed.formUnion(recommended.map(\.id))
        let featured = apps.filter { $0.isFeatured && !placed.contains($0.id) }
        placed.formUnion(featured.map(\.id))
        let more = apps.filter { !placed.contains($0.id) }
        return [
            ConnectAppsSection(kind: .attention, apps: attention), ConnectAppsSection(kind: .recommended, apps: Array(recommended)),
            ConnectAppsSection(kind: .featured, apps: featured), ConnectAppsSection(kind: .more, apps: more),
        ].filter { !$0.apps.isEmpty }
    }

    /// Connected apps first, then the other apps already on the computer.
    var installed: [ConnectApp] {
        let present = apps.filter(\.isInstalled)
        return present.filter { $0.hostState == .connected } + present.filter { $0.hostState != .connected }
    }

    /// `words` gives the text an app is found by, in the person's language.
    func matching(_ query: String, topic: ConnectAppsTopic?, words: (ConnectApp) -> [String]) -> [ConnectApp] {
        apps.filter { app in
            (topic == nil || app.topic == topic) && ConnectAppsSearch.matches(query, in: words(app))
        }
    }
}

/// Text search that also finds a word while its last Hangul syllable is still being typed.
enum ConnectAppsSearch {
    static func matches(_ query: String, in words: [String]) -> Bool {
        let wanted = key(query)
        return wanted.isEmpty || words.contains { key($0).contains(wanted) }
    }

    /// Lowercase, without accents or spaces, with every Hangul syllable written as its letters.
    static func key(_ text: String) -> String {
        let folded = text.precomposedStringWithCanonicalMapping
            .folding(options: [.caseInsensitive, .diacriticInsensitive, .widthInsensitive], locale: nil)
            .precomposedStringWithCanonicalMapping
        var out = String.UnicodeScalarView()
        for scalar in folded.unicodeScalars where !CharacterSet.whitespacesAndNewlines.contains(scalar) {
            guard (0xAC00...0xD7A3).contains(scalar.value) else { out.append(scalar); continue }
            let index = Int(scalar.value - 0xAC00)
            out.append(initials[index / 588])
            out.append(contentsOf: vowels[(index % 588) / 28])
            out.append(contentsOf: finals[index % 28])
        }
        return String(out)
    }

    private static let initials = Array("ㄱㄲㄴㄷㄸㄹㅁㅂㅃㅅㅆㅇㅈㅉㅊㅋㅌㅍㅎ".unicodeScalars)
    private static let vowels = "ㅏ ㅐ ㅑ ㅒ ㅓ ㅔ ㅕ ㅖ ㅗ ㅗㅏ ㅗㅐ ㅗㅣ ㅛ ㅜ ㅜㅓ ㅜㅔ ㅜㅣ ㅠ ㅡ ㅡㅣ ㅣ".split(separator: " ").map { Array($0.unicodeScalars) }
    private static let finals = [[]] + "ㄱ ㄲ ㄱㅅ ㄴ ㄴㅈ ㄴㅎ ㄷ ㄹ ㄹㄱ ㄹㅁ ㄹㅂ ㄹㅅ ㄹㅌ ㄹㅍ ㄹㅎ ㅁ ㅂ ㅂㅅ ㅅ ㅆ ㅇ ㅈ ㅊ ㅋ ㅌ ㅍ ㅎ"
        .split(separator: " ").map { Array($0.unicodeScalars) }
}
