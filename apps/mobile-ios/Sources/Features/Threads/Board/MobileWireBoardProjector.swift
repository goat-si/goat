import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

// MARK: - RS-9 Mobile Wire Board Projector (`wire_project_board_read_result_json` / `wire_project_board_update_json`)

enum MobileWireProjectedBoardUpdate: Sendable, Equatable {
    case event(ThreadBoardPost)
    case member(ThreadBoardMember)
    case receipt(eventID: String, isResolved: Bool)
    case plan(goal: ThreadBoardGoal?, outcomes: [ThreadBoardOutcome])
    case channels([String])
    case summary(ownerThreadID: String?, title: String?, highWater: Int)
    case resync(boardID: String, requiresFullReload: Bool)
}

/// Thin Swift facade over Rust `LANE-RS-9` `wire_project_board_read_result_json` and
/// `wire_project_board_update_json` (`crates/goat2-client-ffi/src/mobile_wire_ffi.rs`).
enum MobileWireBoardProjector {
    static func projectBoardReadResult(
        rawJSON: String,
        threadID: String,
        fallbackTitle: String = "Thread board",
        initialHighWater: Int = 0,
        existingMembers: [ThreadBoardMember] = []
    ) -> (snapshot: ThreadBoardSnapshot, epoch: String?)? {
        let rawOrig = LiveGoatCoreClientProjections.parseJSONObject(rawJSON)
        let untrustedIDs = extractUntrustedEventIDs(from: rawOrig?["events"] as? [[String: Any]])
        #if canImport(GoatClientCore)
        let root: [String: Any]
        if let projectedJSON = try? GoatClientCore.wireProjectBoardReadResultJson(json: rawJSON),
           let parsed = LiveGoatCoreClientProjections.parseJSONObject(projectedJSON) {
            root = parsed
        } else if let rawOrig {
            root = rawOrig
        } else {
            return nil
        }
        #else
        guard let root = rawOrig else { return nil }
        #endif
        let boardID = (root["boardId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        guard !boardID.isEmpty else { return nil }
        let epoch = (root["epoch"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
        let parsedMembers = ((root["members"] as? [[String: Any]]) ?? []).compactMap(decodeMember)
        let members = ThreadBoardViewModel.deduplicateLatest(parsedMembers.isEmpty ? existingMembers : parsedMembers)
        let membersByID = Dictionary(members.map { ($0.id, $0) }, uniquingKeysWith: { _, latest in latest })
        let resolvedIDs = Set(
            ((root["resolvedReceipts"] as? [[String: Any]]) ?? []).compactMap { receipt -> String? in
                guard let id = receipt["eventId"] as? String, !id.isEmpty,
                      ((receipt["state"] as? String)?.lowercased() ?? "resolved") == "resolved" else { return nil }
                return id
            }
        )
        let posts = ThreadBoardAttention.linked(
            ((root["events"] as? [[String: Any]]) ?? []).compactMap {
                decodeEvent($0, membersByID: membersByID, resolvedEventIDs: resolvedIDs, untrustedEventIDs: untrustedIDs)
            },
            members: members
        )
        let hw = max(
            initialHighWater,
            LiveGoatCoreClientProjections.uint64Value(root["highWater"]).map(Int.init) ?? 0,
            posts.map(\.seq).max() ?? 0
        )
        let snapshot = ThreadBoardSnapshot(
            boardID: boardID,
            threadID: threadID,
            title: fallbackTitle,
            members: members,
            posts: posts,
            channels: ["main"],
            isReadOnly: false,
            canResolve: true,
            highWaterSeq: hw
        )
        return (snapshot, (epoch?.isEmpty == false) ? epoch : nil)
    }

    static func projectBoardUpdate(
        rawJSON: String,
        membersByID: [String: ThreadBoardMember] = [:]
    ) -> (boardID: String, update: MobileWireProjectedBoardUpdate)? {
        let rawOrig = LiveGoatCoreClientProjections.parseJSONObject(rawJSON)
        #if canImport(GoatClientCore)
        if let projectedJSON = try? GoatClientCore.wireProjectBoardUpdateJson(json: rawJSON),
           let root = LiveGoatCoreClientProjections.parseJSONObject(projectedJSON) {
            return decodeProjectedUpdateRoot(root, rawFallbackRoot: rawOrig, membersByID: membersByID)
        }
        #endif
        guard let rawOrig else { return nil }
        return decodeProjectedUpdateRoot(rawOrig, rawFallbackRoot: nil, membersByID: membersByID)
    }

    private static func decodeProjectedUpdateRoot(
        _ root: [String: Any],
        rawFallbackRoot: [String: Any]?,
        membersByID: [String: ThreadBoardMember]
    ) -> (boardID: String, update: MobileWireProjectedBoardUpdate)? {
        guard let update = root["update"] as? [String: Any] else { return nil }
        let kind = ((update["updateType"] as? String) ?? (update["type"] as? String) ?? "").lowercased()
        let boardID = (root["boardId"] as? String)
            ?? (update["board_id"] as? String)
            ?? (update["boardId"] as? String)
            ?? ((update["event"] as? [String: Any])?["boardId"] as? String)
            ?? ((update["plan"] as? [String: Any])?["boardId"] as? String)
            ?? ""
        guard !boardID.isEmpty else { return nil }

        switch kind {
        case "event":
            guard let eventObj = update["event"] as? [String: Any] else { return nil }
            let rawEvent = ((rawFallbackRoot?["update"] as? [String: Any])?["event"] as? [String: Any])
            let untrustedIDs = extractUntrustedEventIDs(from: rawEvent.map { [$0] })
            guard let post = decodeEvent(
                eventObj,
                membersByID: membersByID,
                resolvedEventIDs: [],
                untrustedEventIDs: untrustedIDs
            ) else { return nil }
            return (boardID, .event(post))
        case "member":
            guard let membershipObj = update["membership"] as? [String: Any],
                  let member = decodeMember(membershipObj) else { return nil }
            // The update carries no title; the one already found stays.
            return (boardID, .member(member.threadTitle == nil ? member.titled(membersByID[member.id]?.threadTitle) : member))
        case "receipt":
            guard let receiptObj = update["receipt"] as? [String: Any],
                  let eventID = receiptObj["eventId"] as? String, !eventID.isEmpty else { return nil }
            return (boardID, .receipt(eventID: eventID, isResolved: (receiptObj["state"] as? String)?.lowercased() == "resolved"))
        case "plan":
            guard let planObj = update["plan"] as? [String: Any] else { return nil }
            let parsed = decodePlan(planObj)
            return (boardID, .plan(goal: parsed.goal, outcomes: parsed.outcomes))
        case "channels":
            let names = ((update["channels"] as? [[String: Any]]) ?? [])
                .compactMap { $0["name"] as? String }
                .filter { !$0.isEmpty }
            guard !names.isEmpty else { return nil }
            return (boardID, .channels(names))
        case "summary":
            let rawSummary = (update["summary"] as? [String: Any])
                ?? ((rawFallbackRoot?["update"] as? [String: Any])?["summary"] as? [String: Any])
            let ownerThread = (rawSummary?["ownerThreadId"] as? String).flatMap { $0.isEmpty ? nil : $0 }
            let title = (rawSummary?["title"] as? String).flatMap { $0.isEmpty ? nil : $0 }
            let hw = LiveGoatCoreClientProjections.uint64Value(
                update["high_water"] ?? update["highWater"] ?? rawSummary?["highWater"]
            ).map(Int.init) ?? 0
            return (boardID, .summary(ownerThreadID: ownerThread, title: title, highWater: hw))
        case "resync":
            let requiresReload = (update["requires_full_reload"] as? Bool)
                ?? (update["requiresFullReload"] as? Bool)
                ?? true
            return (boardID, .resync(boardID: boardID, requiresFullReload: requiresReload))
        default:
            return nil
        }
    }

    static func extractUntrustedEventIDs(from rawEvents: [[String: Any]]?) -> Set<String> {
        Set((rawEvents ?? []).compactMap { ev -> String? in
            guard ((ev["provenance"] as? [String: Any])?["kind"] as? String)?.lowercased() == "untrusted_data",
                  let id = (ev["eventId"] as? String) ?? (ev["id"] as? String), !id.isEmpty else { return nil }
            return id
        })
    }

    static func decodePlan(_ planObj: [String: Any]) -> (goal: ThreadBoardGoal?, outcomes: [ThreadBoardOutcome]) {
        let goal: ThreadBoardGoal?
        if let g = planObj["goal"] as? [String: Any] {
            let title = (g["title"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            let line = ((g["line"] as? String) ?? (g["summary"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            goal = (!title.isEmpty || !line.isEmpty) ? ThreadBoardGoal(title: title, summary: line) : nil
        } else {
            let title = (planObj["goalTitle"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            let line = (planObj["goalLine"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            goal = (!title.isEmpty || !line.isEmpty) ? ThreadBoardGoal(title: title, summary: line) : nil
        }
        let outcomes: [ThreadBoardOutcome] = ((planObj["outcomes"] as? [[String: Any]]) ?? []).compactMap { o in
            guard let id = (o["id"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !id.isEmpty,
                  let text = (o["text"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !text.isEmpty else { return nil }
            return ThreadBoardOutcome(id: id, text: text, status: .waiting, channel: (o["channel"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines))
        }
        return (goal, outcomes)
    }

    static func decodeEvent(
        _ ev: [String: Any],
        membersByID: [String: ThreadBoardMember],
        resolvedEventIDs: Set<String>,
        untrustedEventIDs: Set<String> = []
    ) -> ThreadBoardPost? {
        guard let id = (ev["eventId"] as? String) ?? (ev["id"] as? String), !id.isEmpty else { return nil }
        let rawKind = ((ev["kind"] as? String) ?? "progress").lowercased()
        let kind: ThreadBoardPostKind = switch rawKind {
        case "ask", "question", "decision_ref": .question
        case "emergency", "urgent", "blocked": .urgent
        case "instruction": .instruction
        case "answer": .answer
        case "done": .done
        default: .update
        }
        let seq = LiveGoatCoreClientProjections.uint64Value(ev["seq"]).map(Int.init) ?? (ev["seq"] as? Int) ?? 0
        let authorID: String
        let authorName: String
        var isAuthorDepartedOrDone = false
        if let authorObj = ev["author"] as? [String: Any],
           let principalKind = (authorObj["kind"] as? String)?.lowercased() {
            switch principalKind {
            case "person": (authorID, authorName) = ("person", "You")
            case "system": (authorID, authorName) = ("system", "System")
            case "member":
                let memberID = (authorObj["memberId"] as? String) ?? (authorObj["member_id"] as? String) ?? "member"
                authorID = memberID
                if let member = membersByID[memberID] {
                    authorName = member.displayName
                    isAuthorDepartedOrDone = !member.isActive || member.status == .departed
                } else {
                    authorName = ThreadBoardFormatting.shortBoardID(memberID)
                }
            default: (authorID, authorName) = (principalKind, principalKind)
            }
        } else {
            authorID = (ev["authorMemberId"] as? String) ?? (ev["from"] as? String) ?? (rawKind == "system" ? "system" : "agent")
            if let member = membersByID[authorID] {
                authorName = member.displayName
                isAuthorDepartedOrDone = !member.isActive || member.status == .departed
            } else {
                authorName = (ev["authorAlias"] as? String)
                    ?? (rawKind == "system" ? "System" : ThreadBoardFormatting.shortBoardID(authorID))
            }
        }
        let isResolved = (ev["isResolved"] as? Bool) == true || resolvedEventIDs.contains(id) || (ev["resolved"] as? Bool) == true
        let isExternalUntrusted = untrustedEventIDs.contains(id)
            || ((ev["provenance"] as? [String: Any])?["kind"] as? String)?.lowercased() == "untrusted_data"
        return ThreadBoardPost(
            id: id,
            seq: seq,
            authorID: authorID,
            authorName: authorName,
            kind: kind,
            body: (ev["text"] as? String) ?? (ev["body"] as? String) ?? "",
            channel: (ev["channel"] as? String) ?? "main",
            isUrgent: (ev["urgent"] as? Bool) ?? (kind == .urgent),
            isResolved: isResolved,
            isAuthorDepartedOrDone: isAuthorDepartedOrDone,
            isExternalUntrusted: isExternalUntrusted,
            createdAt: (ev["createdAt"] as? String).flatMap(LiveThreadRuntimeStore.parseRFC3339),
            replyToEventID: (ev["replyTo"] as? String).flatMap { $0.isEmpty ? nil : $0 },
            rootEventID: (ev["rootEventId"] as? String).flatMap { $0.isEmpty || $0 == id ? nil : $0 },
            isEmergency: rawKind == "emergency" || rawKind == "urgent"
        )
    }

    static func decodeMember(_ obj: [String: Any]) -> ThreadBoardMember? {
        guard let id = (obj["memberId"] as? String) ?? (obj["id"] as? String), !id.isEmpty else { return nil }
        // RN `memberLabel` ignores the owner's alias. Without one the member is named by its thread, never by its raw id.
        let alias = (obj["origin"] as? String) == "owner" ? "" : (obj["alias"] as? String) ?? ""
        let isActive = (obj["active"] as? Bool) ?? ((obj["leftAt"] == nil) || (obj["leftAt"] is NSNull))
        let isMuted = (obj["muted"] as? Bool) ?? false
        let rawStatus = ((obj["status"] as? String) ?? "waiting").lowercased()
        let status: ThreadBoardMemberStatus = !isActive ? .departed : (isMuted ? .muted : (rawStatus == "working" ? .working : (rawStatus == "done" ? .done : (rawStatus == "muted" ? .muted : .waiting))))
        return ThreadBoardMember(
            id: id,
            alias: alias,
            threadTitle: obj["threadTitle"] as? String,
            hostName: obj["hostName"] as? String,
            status: status,
            isActive: isActive,
            lastReadSeq: LiveGoatCoreClientProjections.uint64Value(obj["lastReadSeq"]).map(Int.init) ?? 0,
            threadKey: (obj["threadKey"] as? String).flatMap { $0.isEmpty ? nil : $0 }
        )
    }
}
