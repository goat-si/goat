import Foundation

/// Shared parser for `screen_cell` wire items and `screen_run` `dynamic_tool` calls (RN `screenCellPresentation.ts`).
public enum ThreadScreenCellParser {
    public static func parseScreenCellItem(_ item: [String: Any], hostTitle: String) -> ThreadScreenCellData {
        parseCore(
            item: item,
            inputRecord: (item["input"] as? [String: Any]) ?? item,
            outputRecord: (item["output"] as? [String: Any]) ?? item,
            hostTitle: hostTitle, fallbackLifecycle: nil
        )
    }

    public static func parseDynamicToolScreenCell(
        _ item: [String: Any], toolName: String, hostTitle: String, lifecycle: ThreadFeedLifecycle
    ) -> ThreadScreenCellData? {
        let t = toolName.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard t == "screen_run" || t == "screen.run" || t == "goat_screen_run"
            || t.hasSuffix("_screen_run") || t.hasSuffix(".screen_run") || t.hasSuffix("screen.run") else { return nil }
        let rawIn = item["input"] as? [String: Any], inputRec = (rawIn?["arguments"] as? [String: Any]) ?? rawIn
        let rawOut = item["output"] as? [String: Any], outputRec = (rawOut?["structuredContent"] as? [String: Any]) ?? rawOut
        // The host clears a screen call's input and output and keeps what it may show in outputMeta.screenRun; a call that just
        // started has neither (turn_item/sanitize.rs, redact_screen_tool).
        let isHostScreenCall = t.hasSuffix("goat_screen_run")
            && (lifecycle == .inProgress || (item["outputMeta"] as? [String: Any])?["screenRun"] is [String: Any])
        // Match RN `screenCellPresentation.ts:436-445`: only bare `screen_run` matches unconditionally;
        // `goat_screen_run` / `mcp__goat__goat_screen_run` require structured screen-cell fields.
        let hasPayload = t == "screen_run" || isHostScreenCall
            || (outputRec?["screenRun"] is [String: Any]) || (outputRec?["cellStatus"] is String)
            || (outputRec?["images"] is [Any]) || (inputRec?["action"] is String)
            || (inputRec?["kind"] as? String) == "screen_cell" || (outputRec?["kind"] as? String) == "screen_cell"
        guard hasPayload else { return nil }
        return parseCore(item: item, inputRecord: inputRec, outputRecord: outputRec, hostTitle: hostTitle, fallbackLifecycle: lifecycle)
    }

    private static func parseCore(
        item: [String: Any], inputRecord: [String: Any]?, outputRecord: [String: Any]?,
        hostTitle: String, fallbackLifecycle: ThreadFeedLifecycle?
    ) -> ThreadScreenCellData {
        let run = (outputRecord?["screenRun"] as? [String: Any]) ?? (item["screenRun"] as? [String: Any])
            ?? ((item["outputMeta"] as? [String: Any])?["screenRun"] as? [String: Any])
        let rawAction = ((inputRecord?["action"] as? String) ?? (run?["action"] as? String) ?? (item["action"] as? String) ?? "run")
            .trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let action = rawAction.isEmpty ? "run" : rawAction
        let customTitle = [hostTitle, inputRecord?["title"] as? String, run?["title"] as? String, outputRecord?["title"] as? String]
            .compactMap { sanitizeText($0, maxLen: 120) }.first
        let rawStatus = (run?["status"] as? String) ?? (outputRecord?["cellStatus"] as? String) ?? (item["cellStatus"] as? String)
        let status = normalizeStatus(rawStatus, itemStatus: item["status"] as? String, lifecycle: fallbackLifecycle)
        let (targetLabel, targetKind) = extractTarget(inputRecord, outputRecord, run, item)
        let calls = (run?["calls"] as? [[String: Any]]) ?? (outputRecord?["calls"] as? [[String: Any]]) ?? []
        let actLabel = calls.reversed().compactMap { ($0["method"] as? String).flatMap { verbLabel($0, targetKind: targetKind, running: status == .running) } }.first
            ?? verbLabel(action, targetKind: targetKind, running: status == .running)
        let durMs = ((run?["durationMs"] as? NSNumber) ?? (outputRecord?["durationMs"] as? NSNumber) ?? (item["durationMs"] as? NSNumber))?.intValue
        let posDur = durMs.flatMap { $0 > 0 ? $0 : nil }
        let rawCount = ((run?["actionCount"] as? NSNumber) ?? (outputRecord?["actionCount"] as? NSNumber))?.intValue
        let engChoice = (item["engineChoice"] as? [String: Any]) ?? (outputRecord?["engineChoice"] as? [String: Any])
        let engRaw = (engChoice?["engine"] as? String) ?? (item["engine"] as? String) ?? (outputRecord?["engine"] as? String)
        return ThreadScreenCellData(
            title: customTitle ?? fallbackTitle(action), usesActionFallbackTitle: customTitle == nil,
            targetLabel: targetLabel, targetKind: targetKind, activityLabel: actLabel,
            actionCount: (rawCount ?? 0) > 0 ? rawCount : (calls.isEmpty ? nil : calls.count),
            action: action, status: status, durationMs: posDur, durationLabel: posDur.map(formatDuration),
            images: extractImages(outputRecord?["images"] ?? item["images"]),
            receipts: extractReceipts(outputRecord, run, item),
            diagnosticNote: resolveDiagnostic(status: status, rawStatus: rawStatus, outputRecord: outputRecord, item: item),
            engineLabel: formatEngine(engRaw)?.label,
            engineReason: sanitizeText(engChoice?["reason"] as? String, maxLen: 160),
            iconHash: extractIconHash(run)
        )
    }

    /// The icon of the target the row names: the last labelled target, else the last labelled call subject
    /// (RN `extractTargetFromScreenRun`, `screenCellPresentation.ts:252-289`).
    private static func extractIconHash(_ run: [String: Any]?) -> String? {
        let targets = (run?["targets"] as? [[String: Any]]) ?? []
        let subjects = ((run?["calls"] as? [[String: Any]]) ?? []).compactMap { $0["subject"] as? [String: Any] }
        for list in [targets, subjects] {
            guard let named = list.last(where: { sanitizeText($0["label"] as? String, maxLen: 60) != nil }) else { continue }
            return WorkLogSurfaceIconLoader.cleanHash(named["iconHash"] as? String)
        }
        return nil
    }

    private static func fallbackTitle(_ action: String) -> String {
        switch action {
        case "open": "Open page"; case "observe", "inspect": "Inspect page"; case "input": "Interact with page"
        case "launch": "Launch app"; case "click": "Click"; case "type": "Type"; case "navigate": "Navigate"
        case "capture": "Capture screen"; case "scroll": "Scroll"; default: "Run browser step"
        }
    }

    private static func normalizeStatus(_ raw: String?, itemStatus: String?, lifecycle: ThreadFeedLifecycle?) -> ThreadScreenCellStatus {
        switch raw?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "completed", "succeeded", "ok": return .completed
        case "running", "in_progress", "pending": return .running
        case "failed", "error", "deadline", "timeout", "resource_exhausted": return .failed
        case "blocked", "denied", "refused", "permission_denied": return .blocked
        case "stopped", "cancelled", "canceled", "aborted": return .cancelled
        default: break
        }
        if let lifecycle {
            switch lifecycle {
            case .inProgress: return .running; case .failed: return .failed
            case .declined: return .blocked; case .stopped: return .cancelled; case .completed, .idle: return .completed
            }
        }
        switch itemStatus?.lowercased() {
        case "pending", "running", "waiting": return .running; case "failed": return .failed
        case "cancelled", "interrupted": return .cancelled; default: return .completed
        }
    }

    private static func formatEngine(_ raw: String?) -> (label: String, kind: ThreadScreenCellTargetKind)? {
        switch raw?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "aside", "ego", "builtin", "browser", "chromium": return ("Browser", .browser)
        case "desktop", "native", "os": return ("Desktop", .desktop)
        case "safari": return ("Safari", .app); case "chrome": return ("Chrome", .app)
        case "firefox": return ("Firefox", .app); case "arc": return ("Arc", .app)
        default: return nil
        }
    }

    private static func extractTarget(
        _ inputRec: [String: Any]?, _ outputRec: [String: Any]?, _ run: [String: Any]?, _ item: [String: Any]
    ) -> (String?, ThreadScreenCellTargetKind?) {
        if let targets = run?["targets"] as? [[String: Any]] {
            for entry in targets.reversed() {
                if let label = sanitizeText(entry["label"] as? String, maxLen: 60) {
                    let k = (entry["kind"] as? String)?.lowercased() ?? ""
                    return (label, k == "phone" ? .phone : (k == "app" ? .app : .site))
                }
            }
        }
        for c in [outputRec?["url"], inputRec?["url"], outputRec?["siteOrigin"], inputRec?["siteOrigin"]] {
            if let host = ThreadScreenCellSanitizer.extractSafeHostname(c as? String) { return (host, .site) }
        }
        for c in [outputRec?["appName"], inputRec?["appName"], outputRec?["app"], inputRec?["app"], outputRec?["targetLabel"], inputRec?["targetLabel"]] {
            if let label = sanitizeText(c as? String, maxLen: 60) { return (label, .app) }
        }
        for c in [item["engine"], inputRec?["engine"], outputRec?["engine"]] {
            if let eng = formatEngine(c as? String) { return (eng.label, eng.kind) }
        }
        return (nil, nil)
    }

    private static func verbLabel(_ token: String, targetKind: ThreadScreenCellTargetKind?, running: Bool) -> String? {
        let isBrowser = targetKind == .site || targetKind == .browser
        switch token.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "open_tab", "navigate_tab", "navigate", "open": return running ? "Navigating" : "Navigated"
        case "read_page", "tab_status": return running ? "Reading" : "Read"
        case "click", "right_click", "hover", "drag": return running ? "Clicking" : "Clicked"
        case "type_text", "type", "phone_type": return running ? "Typing" : "Typed"
        case "scroll": return running ? "Scrolling" : "Scrolled"
        case "launch_app", "launch", "phone_open_app": return running ? "Opening app" : "Opened app"
        case "phone_tap", "tap": return running ? "Tapping" : "Tapped"
        case "phone_swipe", "swipe": return running ? "Swiping" : "Swiped"
        case "observe", "screenshot", "phone_observe", "phone_describe": return running ? (isBrowser ? "Reading" : "Observing") : (isBrowser ? "Read" : "Observed")
        default: return nil
        }
    }

    private static func formatDuration(_ ms: Int) -> String {
        if ms < 1000 { return "\(ms) ms" }
        if ms < 60_000 { return String(format: "%.1f s", Double(ms) / 1000.0) }
        let mins = ms / 60_000, secs = Int((Double(ms % 60_000) / 1000.0).rounded())
        return secs > 0 ? "\(mins)m \(secs)s" : "\(mins)m"
    }

    public static func extractImages(_ raw: Any?) -> [ThreadScreenCellImage] {
        guard let list = raw as? [[String: Any]] else { return [] }
        var seen: Set<String> = [], images: [ThreadScreenCellImage] = []
        for e in list where images.count < 4 {
            guard let id = (e["attachmentId"] as? String)?.feedTrimmedNonEmpty, id.count <= 128,
                  id.allSatisfy({ $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "." || $0 == "_" || $0 == "-") }),
                  seen.insert(id).inserted else { continue }
            let m = ((e["mimeType"] as? String) ?? "image/png").lowercased()
            images.append(ThreadScreenCellImage(
                attachmentID: id, mimeType: (m == "image/jpeg" || m == "image/jpg") ? "image/jpeg" : "image/png",
                width: max(1, (e["width"] as? NSNumber)?.intValue ?? 1280), height: max(1, (e["height"] as? NSNumber)?.intValue ?? 800),
                byteLen: (e["byteLen"] as? NSNumber)?.intValue
            ))
        }
        return images
    }

    private static func extractReceipts(_ outputRec: [String: Any]?, _ run: [String: Any]?, _ item: [String: Any]) -> [ThreadScreenCellReceipt] {
        let raw = (outputRec?["receipts"] as? [[String: Any]]) ?? (run?["receipts"] as? [[String: Any]]) ?? (item["receipts"] as? [[String: Any]])
            ?? (run?["calls"] as? [[String: Any]]) ?? (outputRec?["calls"] as? [[String: Any]]) ?? []
        return raw.prefix(16).compactMap { e in
            let act = sanitizeText((e["method"] as? String) ?? (e["action"] as? String) ?? (e["op"] as? String), maxLen: 64)
            let target = sanitizeText(((e["subject"] as? [String: Any])?["label"] as? String) ?? (e["target"] as? String) ?? (e["surface"] as? String), maxLen: 80)
            guard let resolved = act ?? target else { return nil }
            return ThreadScreenCellReceipt(
                action: resolved, target: target,
                status: sanitizeText((e["verdict"] as? String) ?? (e["status"] as? String) ?? (e["outcome"] as? String), maxLen: 32),
                detail: sanitizeText((e["summary"] as? String) ?? (e["error"] as? String) ?? (e["message"] as? String), maxLen: 120)
            )
        }
    }

    private static func resolveDiagnostic(status: ThreadScreenCellStatus, rawStatus: String?, outputRecord: [String: Any]?, item: [String: Any]) -> String? {
        let low = rawStatus?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() ?? ""
        let fallback: String? = (low == "deadline" || low == "timeout") ? "Step timed out before finishing."
            : (low == "resource_exhausted" ? "Step reached its resource limit." : (status == .blocked ? "Step was blocked by permissions or focus."
                : (status == .failed ? "Step could not be completed." : (status == .cancelled ? "Step was cancelled." : nil))))
        guard let fallback else { return nil }
        let errObj = (outputRecord?["error"] as? [String: Any]) ?? (item["error"] as? [String: Any])
        for c in [outputRecord?["error"] as? String, errObj?["message"] as? String, item["error"] as? String, outputRecord?["reason"] as? String, outputRecord?["diagnostic"] as? String, outputRecord?["failureMessage"] as? String, outputRecord?["message"] as? String] {
            if let safe = ThreadScreenCellSanitizer.sanitizeText(c, maxLen: 160, stripStackFrame: true) { return safe }
        }
        return fallback
    }

    private static func sanitizeText(_ raw: String?, maxLen: Int) -> String? {
        ThreadScreenCellSanitizer.sanitizeText(raw, maxLen: maxLen)
    }
}

/// The parser's own words stay English in the feed, and are translated here, where a row is drawn.
enum ThreadScreenCellWords {
    private static let notes: [GoatL10nSourceText] = [
        "Step timed out before finishing.", "Step reached its resource limit.", "Step was blocked by permissions or focus.",
        "Step could not be completed.", "Step was cancelled.",
    ]

    /// "Clicked", or the fallback title "Open page".
    static func action(_ word: String) -> String {
        GoatL10n.sourceTextInContext("screen-action", GoatL10nSourceText(stringLiteral: word))
    }

    static func note(_ text: String) -> String {
        notes.first { $0.template == text }.map { GoatL10n.sourceText($0) } ?? text
    }

    /// The names the app gives to an engine. Any other name is an app's or a site's own.
    static func surface(_ label: String) -> String {
        switch label {
        case "Browser": GoatL10n.sourceText("Browser")
        case "Desktop": GoatL10n.sourceText("Desktop")
        default: label
        }
    }

    /// RN `compactDurationLabel` (`screenCellText.ts:264-270`): "420 ms" reads "420ms", "2.4 s" reads "2.4s", and "2m 5s" stays.
    static func duration(_ text: String) -> String {
        if text.hasSuffix(" ms"), let count = Int(text.dropLast(3)) { return ThreadWorkLogL10n.milliseconds(count) }
        if text.hasSuffix(" s") { return ThreadWorkLogL10n.seconds(String(text.dropLast(2)), nil) }
        return text.split(separator: " ").map { part -> String in
            guard let count = Int(part.dropLast()) else { return String(part) }
            return switch part.last {
            case "m": ThreadWorkLogL10n.minutes(count, nil)
            case "s": ThreadWorkLogL10n.seconds("\(count)", nil)
            default: String(part)
            }
        }.joined(separator: " ")
    }
}

extension ThreadScreenCellData {
    var shownTargetLabel: String? {
        targetKind == .browser || targetKind == .desktop ? targetLabel.map(ThreadScreenCellWords.surface) : targetLabel
    }
    var shownDiagnosticNote: String? { diagnosticNote.map(ThreadScreenCellWords.note) }
    var shownEngineLabel: String? { engineLabel.map(ThreadScreenCellWords.surface) }
}
