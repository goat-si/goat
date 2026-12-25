import Foundation

/// Why an older page brought nothing although the machine says there is more.
enum ThreadOlderPageError: Error, LocalizedError, Equatable {
    case didNotAdvance
    case parentUnavailable
    case refusedLines

    /// For the log. The screen offers a retry in its own words.
    var errorDescription: String? {
        switch self {
        case .didNotAdvance: "read_page: the older page did not advance"
        case .parentUnavailable: "read_page: the thread this one was forked from cannot be read"
        case .refusedLines: "read_page: too many lines in a row are larger than one frame"
        }
    }
}

/// Reads the lines before the ones a thread holds.
extension LiveGoatCoreClient {
    /// Lines in a row that may be larger than one frame before the reader is asked to retry.
    private static let maxOversizedLines = 8
    /// Lines that rebuild a dropped window in one go, however small the pages are.
    private static let maxRestoredLines = 4_000
    /// Lines that close the gap a refresh left in one go.
    private static let maxGapLines = 2_000

    /// `isReader` is false for lines the app reads on its own. Those do not lift the limit on what a thread keeps.
    func loadOlderLines(
        threadID: String, machineID: String?, beforeSeq: UInt64, limit: Int, isReader: Bool
    ) async throws -> ThreadHistoryPageResult {
        let target = try resolveReadPageTarget(threadID: threadID, machineID: machineID)
        guard let socketID = lock.withLock({ socketIDByEnv[target.transportEnvironmentID] }) else {
            throw GoatCoreError.environmentOffline(environmentID: target.transportEnvironmentID)
        }
        let scoped = target.cacheScopedID
        if isReader {
            historyPages.beginReadingBack(scopedThreadID: scoped)
            if try await restoreWindow(target, socketID: socketID, downTo: beforeSeq), let page = historyPages.cachedParsedPage(scopedThreadID: scoped),
               let oldest = page.oldestSeq, oldest < beforeSeq {
                return try await buildHistoryPageResult(
                    target: target, threadID: threadID, machineID: machineID, page: page, loadedLineCount: Int(clamping: beforeSeq - oldest)
                )
            }
        }
        // A window that could not be rebuilt in one go continues where it ends, never beside a hole.
        let held = historyPages.readingPosition(scopedThreadID: scoped)?.oldestSeq
        let merged = try await readPage(target, socketID: socketID, before: isReader ? max(beforeSeq, held ?? 0) : beforeSeq, limit: limit)
        return try await buildHistoryPageResult(
            target: target, threadID: threadID, machineID: machineID, page: merged.page, loadedLineCount: merged.loadedLineCount
        )
    }

    /// Closes the gap between a refresh and the lines the reader had loaded. Best effort: what stays open closes while scrolling.
    /// True when it read anything. Without that a refresh would only ask for the same lines again.
    func closeGap(_ target: ReadPageTarget, socketID: String) async -> Bool {
        let scoped = target.cacheScopedID, start = historyPages.readingPosition(scopedThreadID: scoped)?.oldestSeq
        var limit = largestPage(environmentID: target.transportEnvironmentID)
        func didRead() -> Bool {
            !historyPages.hasGap(scopedThreadID: scoped) || historyPages.readingPosition(scopedThreadID: scoped)?.oldestSeq != start
        }
        var left = Self.maxGapLines
        while left > 0, historyPages.hasGap(scopedThreadID: scoped) {
            guard !Task.isCancelled, let oldest = historyPages.readingPosition(scopedThreadID: scoped)?.oldestSeq else { break }
            limit = min(limit, largestPage(environmentID: target.transportEnvironmentID))
            left -= limit
            do {
                _ = try await readPage(target, socketID: socketID, before: oldest, limit: limit)
            } catch {
                if ThreadOpenFailure(error).kind == .slow, limit > ThreadHistoryPageMerger.defaultPageLimit {
                    limit = ThreadHistoryPageMerger.defaultPageLimit
                    continue
                }
                GoatCoreLog.info("The lines between a refresh and older messages were not read: \(error.localizedDescription)")
                break
            }
        }
        return didRead()
    }

    /// The store dropped the lines on screen, to free memory or for other threads. Reads them again, because an older page beside
    /// the newest one would show a hole. True when it read anything.
    func restoreWindow(_ target: ReadPageTarget, socketID: String, downTo seq: UInt64) async throws -> Bool {
        let scoped = target.cacheScopedID
        var didRead = false
        if historyPages.readingPosition(scopedThreadID: scoped) == nil {
            let newest = try await readPagePatiently(environmentID: target.transportEnvironmentID, socketID: socketID, paramsJSON: buildReadPageParamsJSON(
                target: target, before: UInt64(LiveGoatCoreClientProjections.maxSafeWireInteger),
                limit: largestPage(environmentID: target.transportEnvironmentID), includeInherited: true
            ))
            _ = historyPages.mergeLatestPageParsed(scopedThreadID: scoped, pageJSON: newest, isReadingBack: true)
            didRead = true
        }
        var left = Self.maxRestoredLines
        while left > 0 {
            guard let place = historyPages.readingPosition(scopedThreadID: scoped), let oldest = place.oldestSeq, oldest > seq, place.hasOwnMore else { break }
            let limit = largestPage(environmentID: target.transportEnvironmentID)
            left -= limit
            _ = try await readPage(target, socketID: socketID, before: oldest, limit: limit)
            didRead = true
        }
        return didRead
    }

    /// Reads one older page and merges it into what the thread holds.
    @discardableResult
    func readPage(
        _ target: ReadPageTarget, socketID: String, before: UInt64, limit: Int
    ) async throws -> (page: ThreadParsedPage, loadedLineCount: Int) {
        let scoped = target.cacheScopedID
        let inherited = historyPages.inheritedPaginationState(scopedThreadID: scoped, beforeSeq: before)
        let size = max(1, min(limit, largestPage(environmentID: target.transportEnvironmentID)))
        let json = try await readAcceptablePage(target, socketID: socketID, before: before, limit: size, inherited: inherited)
        var merged = historyPages.prependOlderPageParsed(
            scopedThreadID: scoped, requestedBeforeSeq: before, olderPageJSON: json, includedInherited: inherited.includeInherited
        )
        noteReplayGap(target, before: before, pageJSON: json)
        if merged.outcome == .undecodable {
            let readable = try await readPastUndecodableLines(target, before: before, limit: limit)
            merged = historyPages.prependOlderPageParsed(scopedThreadID: scoped, requestedBeforeSeq: before, olderPageJSON: readable)
        }
        switch merged.outcome {
        case .merged: return (merged.page, merged.loadedLineCount)
        case .undecodable, .didNotAdvance: throw ThreadOlderPageError.didNotAdvance
        case .parentUnavailable: throw ThreadOlderPageError.parentUnavailable
        }
    }

    /// `history_backfill` skips lines the host cannot decode, where `read_page` answers with an empty page.
    func readPastUndecodableLines(_ target: ReadPageTarget, before: UInt64, limit: Int) async throws -> String? {
        var params: [String: Any] = [
            "threadId": target.wireThreadID, "fromSeq": 1, "beforeSeq": before,
            "limit": max(1, min(limit, largestPage(environmentID: target.transportEnvironmentID))),
        ]
        if let machine = target.remoteMachineWire { params["machine"] = machine }
        return try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID, method: "history_backfill", paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params)
        )
    }

    /// Asks for less while the answer is larger than one frame. A single line that no frame can carry is stepped over and marked,
    /// because nothing before it could be read otherwise. A parent's line cannot be stepped over: its position is the host's.
    private func readAcceptablePage(
        _ target: ReadPageTarget, socketID: String, before: UInt64, limit: Int, inherited: (includeInherited: Bool, cursor: [String: Any]?)
    ) async throws -> String? {
        var size = limit, position = inherited.includeInherited ? 1 : before
        var oversized: [UInt64] = []
        while true {
            do {
                let json = try await readPagePatiently(environmentID: target.transportEnvironmentID, socketID: socketID, paramsJSON: buildReadPageParamsJSON(
                    target: target, before: position, limit: size, includeInherited: inherited.includeInherited, inheritedCursor: inherited.cursor
                ))
                return oversized.isEmpty ? json : Self.marking(oversized, in: json, threadID: target.wireThreadID)
            } catch let refusal as LiveStructuredRPCError where refusal.reason == "payload_too_large" {
                if size > 1 {
                    size = size > 10 ? 10 : 1
                    continue
                }
                guard !inherited.includeInherited, position > 1 else { throw refusal }
                guard oversized.count < Self.maxOversizedLines else { throw ThreadOlderPageError.refusedLines }
                position -= 1
                oversized.append(position)
                GoatCoreLog.warning("Line \(position) of \(target.cacheScopedID) is larger than one frame and was stepped over")
                if position == 1 { return Self.marking(oversized, in: nil, threadID: target.wireThreadID) }
            }
        }
    }

    /// Puts a visible entry where a line is missing.
    private static func marking(_ seqs: [UInt64], in pageJSON: String?, threadID: String) -> String {
        var root = LiveGoatCoreClientProjections.parseJSONObject(pageJSON) ?? ["type": "page", "threadId": threadID, "hasMore": false]
        let text = GoatL10n.isKoreanLocale(GoatL10n.activeLocale)
            ? "이 항목은 너무 커서 휴대폰에서 불러올 수 없습니다." : "This item is too large to load on this phone."
        let kept = (root["lines"] as? [[String: Any]]) ?? []
        // The entry takes the time of the line before it, so it sorts where the missing line was.
        let time = kept.last?["at"]
        root["lines"] = kept + seqs.reversed().map { seq in
            var line: [String: Any] = ["v": 1, "seq": seq, "type": "item.completed", "item": [
                "id": "oversized-\(seq)", "type": "error", "status": "completed", "message": text,
            ]]
            line["at"] = time
            return line
        }
        return LiveGoatCoreClientProjections.encodeJSON(root)
    }
}
