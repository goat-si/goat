import Foundation
import Observation
import SwiftUI

@Observable
@MainActor
public final class SettingsAppearancePageModel {
    let preferences: SettingsPreferences
    private let rustPreferences: RustPreferencesStore
    private let onOpen: (SettingsRouteRequest) -> Void
    private let hostAppearanceServing: (any SettingsHostAppearanceServing)?
    public private(set) var hostAppearance: SettingsHostAppearance?
    public private(set) var isResettingAgentTheme = false
    public private(set) var resetErrorMessage: String?

    public init(
        preferences: SettingsPreferences,
        hostAppearance: SettingsHostAppearance? = nil,
        hostAppearanceServing: (any SettingsHostAppearanceServing)? = nil,
        rustPreferences: RustPreferencesStore = .shared,
        onOpen: @escaping (SettingsRouteRequest) -> Void = { _ in }
    ) {
        self.preferences = preferences
        self.rustPreferences = rustPreferences
        self.hostAppearance = hostAppearance
        self.hostAppearanceServing = hostAppearanceServing
        self.onOpen = onOpen
    }

    public func open(_ request: SettingsRouteRequest) { onOpen(request) }

    public var themeMode: SettingsThemeMode { preferences.document.resolvedThemeMode }
    public var lightThemeID: GoatThemePaletteID { preferences.document.resolvedLightThemeID }
    public var darkThemeID: GoatThemePaletteID { preferences.document.resolvedDarkThemeID }
    public var themeOptions: [SettingsThemeOption] {
        GoatThemePaletteID.allCases.map { SettingsThemeOption(id: $0, label: $0.displayName) }
    }
    public var syncHostTheme: Bool { preferences.document.resolvedSyncHostTheme }
    public var showsAgentThemeReset: Bool { hostAppearance?.isCustomized == true }
    public var baseFontSize: Int { preferences.document.resolvedBaseFontSize }
    public var baseFontSizeLabel: String { SettingsAppearanceMath.pointsLabel(Double(baseFontSize), fractionDigits: 0) }
    public var mathRenderingEnabled: Bool { preferences.document.resolvedMathRenderingEnabled }
    public var terminalFontSizeCustom: Bool { preferences.document.isTerminalFontSizeCustom }
    public var terminalFontSize: Double { preferences.document.resolvedTerminalFontSize }
    public var terminalFontSizeLabel: String { SettingsAppearanceMath.pointsLabel(terminalFontSize, fractionDigits: 1) }
    public var codeFontSizeCustom: Bool { preferences.document.isCodeFontSizeCustom }
    public var codeFontSize: Int { preferences.document.resolvedCodeFontSize }
    public var codeFontSizeLabel: String { SettingsAppearanceMath.pointsLabel(Double(codeFontSize), fractionDigits: 0) }
    public var codeWordBreak: Bool { preferences.document.resolvedCodeWordBreak }

    public func setThemeMode(_ mode: SettingsThemeMode) {
        preferences.update { $0.themeMode = mode }
        rustPreferences.applyPatch(["theme": mode.rawValue])
    }

    /// RN createMobileThemeSelectionPatch writes both appearance ids and themeId for the active appearance.
    public func selectTheme(_ id: GoatThemePaletteID, appearance: SettingsThemeAppearance, active: SettingsThemeAppearance) {
        preferences.update { document in
            var light = document.resolvedLightThemeID
            var dark = document.resolvedDarkThemeID
            if appearance == .light { light = id } else { dark = id }
            document.lightThemeId = light.rawValue
            document.darkThemeId = dark.rawValue
            document.themeId = (active == .light ? light : dark).rawValue
        }
    }

    public func selectBoth(_ id: GoatThemePaletteID) {
        preferences.update {
            $0.lightThemeId = id.rawValue
            $0.darkThemeId = id.rawValue
            $0.themeId = id.rawValue
        }
    }

    public func setSyncHostTheme(_ enabled: Bool) {
        preferences.update { $0.syncHostTheme = enabled }
        rustPreferences.applyPatch(["syncHostTheme": enabled])
    }

    public func loadHostAppearance() async {
        guard let hostAppearanceServing else { return }
        hostAppearance = await hostAppearanceServing.current()
    }

    public func dismissResetError() {
        resetErrorMessage = nil
    }

    public func resetAgentTheme() async {
        guard !isResettingAgentTheme else { return }
        isResettingAgentTheme = true
        resetErrorMessage = nil
        defer { isResettingAgentTheme = false }
        if let reporting = hostAppearanceServing as? any SettingsHostAppearanceResetReporting {
            do {
                try await reporting.resetToDefaultThrowing()
                hostAppearance = await reporting.current()
            } catch {
                resetErrorMessage = SettingsHostErrorText.message(error)
            }
            return
        }
        await hostAppearanceServing?.resetToDefault()
        if let hostAppearanceServing {
            hostAppearance = await hostAppearanceServing.current()
        } else {
            hostAppearance = nil
        }
    }

    public func setBaseFontSize(_ value: Int) {
        preferences.update { $0.baseFontSize = SettingsAppearanceMath.clampBase(Double(value)) }
    }

    public func setMathRenderingEnabled(_ enabled: Bool) {
        preferences.update { $0.mathRenderingEnabled = enabled }
    }

    public func setTerminalFontCustom(_ enabled: Bool) {
        let resolved = preferences.document.resolvedTerminalFontSize
        preferences.update { $0.terminalFontSize = enabled ? resolved : nil }
    }

    public func setTerminalFontSize(_ value: Double) {
        preferences.update { $0.terminalFontSize = SettingsAppearanceMath.snapTerminal(value) }
    }

    public func setCodeFontCustom(_ enabled: Bool) {
        let resolved = preferences.document.resolvedCodeFontSize
        preferences.update { $0.codeFontSize = enabled ? resolved : nil }
    }

    public func setCodeFontSize(_ value: Int) {
        preferences.update { $0.codeFontSize = SettingsAppearanceMath.clampCode(Double(value)) }
    }

    public func setCodeWordBreak(_ enabled: Bool) {
        preferences.update { $0.codeWordBreak = enabled }
    }
}


// MARK: - The computer's look

/// A computer's appearance as the phone follows it while "Sync computer theme" is on (RN hostAppearance.ts). It lives
/// beside the phone's own mode and theme and is never written into them.
struct HostLook: Equatable, Sendable {
    /// An agent's change waiting for the person's Keep or Undo.
    struct Review: Equatable, Sendable {
        /// The computer's window (THEME_REVIEW_SECONDS), after which it puts the previous look back by itself.
        static let window: TimeInterval = 15

        let generation: Int
        /// The agent theme it applied, or nil when only the layout changed.
        let themeName: String?
        let deadline: Date

        func secondsLeft(at now: Date) -> Int {
            max(0, min(Int(Self.window), Int(deadline.timeIntervalSince(now).rounded(.up))))
        }
    }

    let themeID: String?
    let light: GoatColorPalette?
    let dark: GoatColorPalette?
    /// How its theme draws marks, for each appearance.
    let lightMarks: GoatMarkTheme?
    let darkMarks: GoatMarkTheme?
    let rowSlots: ThreadRowSlots?
    var review: Review?

    /// Reads a read_appearance answer or an appearance_updated frame. Nil when it carries no appearance.
    init?(json: String?, receivedAt: Date = .now) {
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(json) else { return nil }
        guard let settings = (root["appearance"] as? [String: Any]) ?? (root["themeMode"] == nil ? nil : root) else { return nil }
        let selected = (settings["themeId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        themeID = selected.isEmpty ? nil : selected

        // A custom theme counts only while it is the selected one, and only for an appearance it has colors for.
        let custom = (settings["environmentTheme"] as? [String: Any]).flatMap { selected.isEmpty || $0["id"] as? String != selected ? nil : $0 }
        func palette(_ mode: String) -> GoatColorPalette? {
            let variant = (custom?["variants"] as? [String: Any])?[mode] as? [String: Any]
            let own = custom?["appearance"] as? String == mode ? custom?["colors"] as? [String: Any] : nil
            return (variant ?? own).map { HostThemeColors.palette(roles: $0, isDark: mode == "dark") }
        }
        light = palette("light")
        dark = palette("dark")
        lightMarks = GoatMarkTheme.decode(theme: custom, isDark: false, over: (light ?? .light).screen)
        darkMarks = GoatMarkTheme.decode(theme: custom, isDark: true, over: (dark ?? .dark).screen)
        rowSlots = ThreadRowSlots((settings["layout"] as? [String: Any])?["sidebarRowSlots"])

        if let raw = settings["themeReview"] as? [String: Any], let generation = (raw["generation"] as? NSNumber)?.intValue {
            let applied = (raw["applied"] as? [String: Any])?["themeId"] as? String
            let name = applied != nil && applied == custom?["id"] as? String ? custom?["label"] as? String : nil
            // A review that arrives is open. When the two clocks disagree, count the window from its arrival.
            let left = (raw["expiresAt"] as? String).flatMap(Self.date)?.timeIntervalSince(receivedAt) ?? 0
            let remaining = left > 0 && left <= Review.window ? left : Review.window
            review = Review(generation: generation, themeName: name, deadline: receivedAt.addingTimeInterval(remaining))
        }
    }

    private static func date(_ value: String) -> Date? {
        (try? Date(value, strategy: .iso8601.year().month().day().time(includingFractionalSeconds: true)))
            ?? (try? Date(value, strategy: .iso8601))
    }
}

/// The looks of the paired computers and the one the app follows now (RN useHostAppearance.ts, HostAppearanceBridge.tsx).
@Observable
@MainActor
final class HostThemeStore {
    struct Focus: Equatable {
        var machineID: String?
        var isConnected: Bool
        /// "Sync computer theme" is on and the app is not in the background.
        var follows: Bool
    }

    private var looks: [String: HostLook] = [:]
    private var focusedMachineID: String?
    private struct ReviewKey: Hashable {
        let machineID: String
        let generation: Int
    }
    /// Answers on their way and refused ones, each kept with the computer and review it belongs to.
    private var answering: Set<ReviewKey> = []
    private var refusals: [ReviewKey: String] = [:]
    /// Counts pushed changes, so an answer that was on its way when one arrived never puts the older look back.
    @ObservationIgnored private var changes: [String: Int] = [:]
    @ObservationIgnored private let retryDelays: [Duration]

    init(retryDelays: [Duration] = [.zero, .seconds(2), .seconds(10), .seconds(30), .seconds(60)]) {
        self.retryDelays = retryDelays
    }

    var review: HostLook.Review? { focusedMachineID.flatMap { looks[$0]?.review } }
    var isAnswering: Bool { reviewKey.map(answering.contains) ?? false }
    var answerError: String? { reviewKey.flatMap { refusals[$0] } }

    private var reviewKey: ReviewKey? {
        guard let focusedMachineID, let review else { return nil }
        return ReviewKey(machineID: focusedMachineID, generation: review.generation)
    }

    /// The colors to draw with, or nil to keep the phone's own. A custom theme on the computer applies over the phone's
    /// theme; a built-in one applies only while no theme was ever picked on this phone.
    func palette(for scheme: ColorScheme, document: SettingsPreferenceDocument) -> GoatColorPalette? {
        guard document.resolvedSyncHostTheme, let look = focusedMachineID.flatMap({ looks[$0] }) else { return nil }
        if let custom = scheme == .dark ? look.dark : look.light { return custom }
        let own = (scheme == .dark ? document.darkThemeId : document.lightThemeId) ?? document.themeId
        guard own == nil, let builtIn = look.themeID.flatMap({ GoatThemePaletteID(rawValue: $0.lowercased()) }) else { return nil }
        return builtIn.palette(for: scheme)
    }

    /// How to draw marks, and where a thread row's parts go. Both are the app's own while the phone follows no computer.
    func marks(for scheme: ColorScheme, document: SettingsPreferenceDocument) -> GoatMarkTheme {
        guard document.resolvedSyncHostTheme, let look = focusedMachineID.flatMap({ looks[$0] }) else { return .plain }
        return (scheme == .dark ? look.darkMarks : look.lightMarks) ?? .plain
    }

    func rowSlots(document: SettingsPreferenceDocument) -> ThreadRowSlots? {
        document.resolvedSyncHostTheme ? focusedMachineID.flatMap { looks[$0]?.rowSlots } : nil
    }

    /// A change the computer pushed.
    func ingest(_ event: HostAppearanceUpdatedEvent) {
        changes[event.environmentID, default: 0] += 1
        apply(event.rawJSON, to: event.environmentID)
    }

    /// Follows a computer: reads its look once it is connected, and keeps the last one while it is away. A review can
    /// only be answered on a live connection, so it goes when the connection does. The tries go on for a while, because
    /// a computer can show as online through the hub before this phone's own connection to it is up.
    func follow(_ focus: Focus, read: (String) async throws -> String?) async {
        if focusedMachineID != focus.machineID { focusedMachineID = focus.machineID }
        guard let id = focus.machineID else { return }
        guard focus.isConnected else {
            looks[id]?.review = nil
            return
        }
        guard focus.follows else { return }
        for delay in retryDelays {
            if delay > .zero { try? await Task.sleep(for: delay) }
            if Task.isCancelled { return }
            let before = changes[id]
            guard let json = try? await read(id) else { continue }
            if !Task.isCancelled, changes[id] == before { apply(json, to: id) }
            return
        }
    }

    /// Keep or Undo. A refusal leaves the banner up with the reason, so the person can try again in time.
    func answer(keep: Bool, send: (_ machineID: String, _ generation: Int, _ keep: Bool) async throws -> String?) async {
        guard let key = reviewKey, !answering.contains(key) else { return }
        let id = key.machineID
        answering.insert(key)
        refusals[key] = nil
        defer { answering.remove(key) }
        let before = changes[id]
        do {
            let json = try await send(id, key.generation, keep)
            if looks[id]?.review?.generation == key.generation { looks[id]?.review = nil }
            if changes[id] == before { apply(json, to: id) }
        } catch {
            refusals[key] = SettingsHostErrorText.message(error)
        }
    }

    private func apply(_ json: String?, to machineID: String) {
        guard var look = HostLook(json: json) else { return }
        // The same review sent again keeps its first deadline.
        if let known = looks[machineID]?.review, known.generation == look.review?.generation { look.review = known }
        let stale = refusals.keys.filter { $0.machineID == machineID && $0.generation != look.review?.generation }
        for key in stale { refusals[key] = nil }
        if looks[machineID] != look { looks[machineID] = look }
    }
}

/// Maps a custom theme's color roles onto the app's palette (Android SettingsAppearanceBinding.kt customThemeTokens).
/// Unknown or unsafe values fall back to the stock color. Text, icons and signals that cannot be read on the theme's
/// surfaces fall back too, and primary controls stay neutral ink (DESIGN.md 2.2).
enum HostThemeColors {
    private static let minimumTextContrast = 4.5

    static func palette(roles: [String: Any], isDark: Bool) -> GoatColorPalette {
        let base = isDark ? GoatThemePaletteID.stock.darkPalette : GoatThemePaletteID.stock.lightPalette
        func role(_ name: String, _ fallback: GoatHexColor, over under: GoatHexColor) -> GoatHexColor {
            (roles[name] as? String).flatMap { color($0, over: under) } ?? fallback
        }
        let canvas = role("canvas", base.screen, over: base.screen)
        let surface = role("surface", isDark ? base.card : base.screen, over: canvas)
        let raised = role("surfaceRaised", isDark ? base.groupedCard : base.card, over: canvas)
        var border = role("border", base.border, over: canvas)
        var screen = isDark ? canvas : surface
        var card = isDark ? surface : raised
        // The theme's own surfaces are so far apart that no text can be read on all of them.
        let conflicts = !isReadable([screen, card, isDark ? raised : card])
        if conflicts {
            (screen, card, border) = (base.screen, base.card, base.border)
        }
        // Rows made from the border take less of it when it is so strong that no text could be read on them.
        func shaded(_ from: GoatHexColor, _ amount: Double, beside others: [GoatHexColor]) -> GoatHexColor {
            [amount, amount / 2, amount / 4].map { mix(from, border, $0) }.first { isReadable(others + [$0]) } ?? from
        }
        let grouped = conflicts ? base.groupedCard : isDark ? raised : shaded(screen, 0.25, beside: [screen, card])
        let selected = conflicts ? base.rowSelected : shaded(grouped, 0.5, beside: [screen, card, grouped])
        let surfaces = [screen, card, grouped, selected]
        func ink(_ name: String, _ fallback: GoatHexColor) -> GoatHexColor {
            readable(role(name, fallback, over: screen), on: surfaces, stock: fallback)
        }
        let text = ink("text", base.foreground)
        let muted = ink("textMuted", base.foregroundMuted)
        let warning = ink("warning", base.warning)
        let danger = ink("error", base.danger)
        let primary = readable(base.primary, on: surfaces, stock: base.primary)
        let terminal = role("terminalBackground", base.terminalCanvas, over: screen)
        return GoatColorPalette(
            screen: screen, card: card, groupedCard: grouped, border: border, sheet: screen,
            recessedTray: selected, rowSelected: selected,
            foreground: text, foregroundMuted: muted,
            primary: primary, primaryForeground: readable(base.primaryForeground, on: [primary], stock: base.primaryForeground),
            icon: text, iconMuted: ink("secondaryLabel", muted),
            focus: ink("focus", ink("accent", base.focus)), attention: warning,
            statusOnline: readable(base.statusOnline, on: surfaces, stock: base.statusOnline), warning: warning, danger: danger,
            prOpen: readable(base.prOpen, on: surfaces, stock: base.prOpen),
            prMerged: readable(base.prMerged, on: surfaces, stock: base.prMerged),
            prClosed: readable(base.prClosed, on: surfaces, stock: base.prClosed),
            prDraft: readable(base.prDraft, on: surfaces, stock: base.prDraft),
            diffAddForeground: base.diffAddForeground, diffAddSurface: base.diffAddSurface,
            diffRemoveForeground: base.diffRemoveForeground, diffRemoveSurface: base.diffRemoveSurface,
            diffHunkForeground: base.diffHunkForeground, diffHunkSurface: base.diffHunkSurface,
            terminalCanvas: terminal,
            terminalForeground: readable(role("terminalForeground", base.terminalForeground, over: terminal), on: [terminal], stock: base.terminalForeground),
            terminalMuted: readable(base.terminalMuted, on: [terminal], stock: base.terminalMuted)
        )
    }

    /// Black or white text can be read on all of them.
    private static func isReadable(_ surfaces: [GoatHexColor]) -> Bool {
        max(worst(black, on: surfaces), worst(white, on: surfaces)) >= minimumTextContrast
    }

    /// The wanted color when it can be read on every surface, else the most readable of the stock color, black and white.
    static func readable(_ wanted: GoatHexColor, on surfaces: [GoatHexColor], stock: GoatHexColor) -> GoatHexColor {
        if worst(wanted, on: surfaces) >= minimumTextContrast { return wanted }
        if worst(stock, on: surfaces) >= minimumTextContrast { return stock }
        return worst(black, on: surfaces) > worst(white, on: surfaces) ? black : white
    }

    private static let black = GoatHexColor(red: 0, green: 0, blue: 0)
    private static let white = GoatHexColor(red: 255, green: 255, blue: 255)

    private static func worst(_ ink: GoatHexColor, on surfaces: [GoatHexColor]) -> Double {
        surfaces.map { ink.contrastRatio(against: $0) }.min() ?? 21
    }

    private static func mix(_ from: GoatHexColor, _ to: GoatHexColor, _ amount: Double) -> GoatHexColor {
        func channel(_ a: UInt8, _ b: UInt8) -> UInt8 { UInt8((Double(a) + (Double(b) - Double(a)) * amount).rounded()) }
        return GoatHexColor(red: channel(from.red, to.red), green: channel(from.green, to.green), blue: channel(from.blue, to.blue))
    }

    /// A plain hex, rgb, hsl or oklch color laid over an opaque one. Variables, nesting and any other CSS are refused.
    static func color(_ raw: String, over under: GoatHexColor) -> GoatHexColor? {
        guard let (rgb, alpha) = components(raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()) else { return nil }
        func byte(_ value: Double) -> UInt8 { UInt8((min(1, max(0, value)) * 255).rounded()) }
        return mix(under, GoatHexColor(red: byte(rgb[0]), green: byte(rgb[1]), blue: byte(rgb[2])), min(1, max(0, alpha)))
    }

    private static func components(_ value: String) -> (rgb: [Double], alpha: Double)? {
        if value.hasPrefix("#") {
            var digits = Array(value.dropFirst())
            guard [3, 4, 6, 8].contains(digits.count), digits.allSatisfy({ $0.isASCII && $0.isHexDigit }) else { return nil }
            if digits.count <= 4 { digits = digits.flatMap { [$0, $0] } }
            let bytes = stride(from: 0, to: digits.count, by: 2).compactMap { Int(String(digits[$0...($0 + 1)]), radix: 16) }
            return (bytes.prefix(3).map { Double($0) / 255 }, bytes.count == 4 ? Double(bytes[3]) / 255 : 1)
        }
        guard value.hasSuffix(")"), let open = value.firstIndex(of: "(") else { return nil }
        let parts = value[value.index(after: open)...].dropLast().split { $0 == "," || $0 == "/" || $0.isWhitespace }.map(String.init)
        guard (3...4).contains(parts.count) else { return nil }
        func number(_ part: String, percentOf whole: Double) -> Double? {
            let percent = part.hasSuffix("%")
            let digits = percent ? String(part.dropLast()) : part
            guard digits.allSatisfy({ $0.isASCII && ($0.isNumber || "+-.".contains($0)) }), let parsed = Double(digits), abs(parsed) < 100_000 else { return nil }
            return percent ? parsed / 100 * whole : parsed
        }
        func hue(_ part: String) -> Double? { number(part.hasSuffix("deg") ? String(part.dropLast(3)) : part, percentOf: 360) }
        guard let alpha = parts.count == 4 ? number(parts[3], percentOf: 1) : 1 else { return nil }
        switch value[..<open] {
        case "rgb", "rgba":
            let rgb = parts.prefix(3).compactMap { number($0, percentOf: 255) }
            return rgb.count == 3 ? (rgb.map { $0 / 255 }, alpha) : nil
        case "hsl", "hsla":
            guard let degrees = hue(parts[0]), parts[1].hasSuffix("%"), parts[2].hasSuffix("%"),
                  let saturation = number(parts[1], percentOf: 1), let lightness = number(parts[2], percentOf: 1) else { return nil }
            let l = min(1, max(0, lightness))
            let reach = min(1, max(0, saturation)) * min(l, 1 - l)
            let turn = (degrees.truncatingRemainder(dividingBy: 360) + 360).truncatingRemainder(dividingBy: 360) / 30
            return ([0.0, 8, 4].map { offset in
                let k = (offset + turn).truncatingRemainder(dividingBy: 12)
                return l - reach * max(-1, min(k - 3, 9 - k, 1))
            }, alpha)
        case "oklch":
            guard let lightness = number(parts[0], percentOf: 1), let chroma = number(parts[1], percentOf: 0.4), let degrees = hue(parts[2]) else { return nil }
            let radians = degrees * .pi / 180
            let (l, a, b) = (min(1, max(0, lightness)), max(0, chroma) * cos(radians), max(0, chroma) * sin(radians))
            let long = pow(l + 0.3963377774 * a + 0.2158037573 * b, 3)
            let medium = pow(l - 0.1055613458 * a - 0.0638541728 * b, 3)
            let short = pow(l - 0.0894841775 * a - 1.2914855480 * b, 3)
            return ([
                4.0767416621 * long - 3.3077115913 * medium + 0.2309699292 * short,
                -1.2684380046 * long + 2.6097574011 * medium - 0.3413193965 * short,
                -0.0041960863 * long - 0.7034186147 * medium + 1.7076147010 * short,
            ].map { $0 <= 0.0031308 ? 12.92 * $0 : 1.055 * pow($0, 1 / 2.4) - 0.055 }, alpha)
        default:
            return nil
        }
    }
}
