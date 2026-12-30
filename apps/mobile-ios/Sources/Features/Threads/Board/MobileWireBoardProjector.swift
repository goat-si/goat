import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

enum MobileWireProjectedBoardUpdate: Sendable, Equatable {
    case event(ThreadBoardPost)
    case member(ThreadBoardMember)
    case receipt(eventID: String, isResolved: Bool)
    case plan(goal: ThreadBoardGoal?, outcomes: [ThreadBoardOutcome])
    case channels([String])
    case summary(ownerThreadID: String?, highWater: Int)
    case resync(boardID: String, requiresFullReload: Bool)
}

/// Maps the boards Rust projects (`feed_projection/board.rs`). A build without the core has no board to show.
enum MobileWireBoardProjector {
    static func projectBoardReadResult(
        rawJSON: String,
        threadID: String,
        fallbackTitle: String = "Thread board",
        initialHighWater: Int = 0,
        isReadOnly: Bool = false
    ) -> (snapshot: ThreadBoardSnapshot, epoch: String?)? {
        guard let root = projectedRead(rawJSON), let boardID = nonEmpty(root["boardId"]) else { return nil }
        let members = ThreadBoardViewModel.deduplicateLatest(objects(root["members"]).compactMap(mapMember))
        let membersByID = Dictionary(members.map { ($0.id, $0) }, uniquingKeysWith: { _, latest in latest })
        let posts = ThreadBoardAttention.linked(objects(root["events"]).compactMap { mapEvent($0, membersByID: membersByID) }, members: members)
        let snapshot = ThreadBoardSnapshot(
            boardID: boardID,
            threadID: threadID,
            title: fallbackTitle,
            members: members,
            posts: posts,
            channels: ["main"],
            isReadOnly: isReadOnly,
            canResolve: !isReadOnly,
            highWaterSeq: max(initialHighWater, int(root["highWater"]) ?? 0, posts.map(\.seq).max() ?? 0)
        )
        return (snapshot, nonEmpty(root["epoch"]))
    }

    static func projectBoardUpdate(
        rawJSON: String,
        membersByID: [String: ThreadBoardMember] = [:]
    ) -> (boardID: String, update: MobileWireProjectedBoardUpdate)? {
        guard let root = projectedUpdate(rawJSON), let boardID = nonEmpty(root["boardId"]),
              let update = root["update"] as? [String: Any] else { return nil }
        switch update["updateType"] as? String {
        case "event":
            return (update["event"] as? [String: Any]).flatMap { mapEvent($0, membersByID: membersByID) }.map { (boardID, .event($0)) }
        case "member":
            guard let member = (update["membership"] as? [String: Any]).flatMap(mapMember) else { return nil }
            // The update carries no title; the one already found stays.
            return (boardID, .member(member.titled(membersByID[member.id]?.threadTitle)))
        case "receipt":
            guard let receipt = update["receipt"] as? [String: Any], let eventID = nonEmpty(receipt["eventId"]) else { return nil }
            return (boardID, .receipt(eventID: eventID, isResolved: receipt["state"] as? String == "resolved"))
        case "plan":
            guard let plan = (update["plan"] as? [String: Any]).map(mapPlan) else { return nil }
            return (boardID, .plan(goal: plan.goal, outcomes: plan.outcomes))
        case "channels":
            let names = channelNames(update)
            return names.isEmpty ? nil : (boardID, .channels(names))
        case "summary":
            return (boardID, .summary(ownerThreadID: nonEmpty(update["owner_thread_id"]), highWater: int(update["high_water"]) ?? 0))
        case "resync":
            return (boardID, .resync(boardID: boardID, requiresFullReload: update["requires_full_reload"] as? Bool ?? true))
        default:
            return nil
        }
    }

    // MARK: - One part of a board answer, projected as the update that carries the same part

    static func decodeEvent(_ event: [String: Any]) -> ThreadBoardPost? {
        (projectedPart("event", "event", event)?["event"] as? [String: Any]).flatMap { mapEvent($0, membersByID: [:]) }
    }

    static func decodePlan(_ plan: [String: Any]) -> (goal: ThreadBoardGoal?, outcomes: [ThreadBoardOutcome]) {
        (projectedPart("plan", "plan", plan)?["plan"] as? [String: Any]).map(mapPlan) ?? (nil, [])
    }

    static func isReadOnly(summary: [String: Any]) -> Bool {
        let summary = projectedPart("summary", "summary", summary)
        return summary?["read_only"] as? Bool == true || summary?["tombstoned"] as? Bool == true
    }

    static func decodeChannels(_ channels: [[String: Any]]) -> [String] {
        projectedPart("channels", "channels", channels).map(channelNames) ?? []
    }

    private static func projectedPart(_ type: String, _ key: String, _ part: Any) -> [String: Any]? {
        projectedUpdate(LiveGoatCoreClientProjections.encodeJSON(["type": type, key: part]))?["update"] as? [String: Any]
    }

    // MARK: - Rust

    private static func projectedRead(_ json: String) -> [String: Any]? {
        #if canImport(GoatClientCore)
        return (try? GoatClientCore.wireProjectBoardReadResultJson(json: json)).flatMap { LiveGoatCoreClientProjections.parseJSONObject($0) }
        #else
        return nil
        #endif
    }

    private static func projectedUpdate(_ json: String) -> [String: Any]? {
        #if canImport(GoatClientCore)
        return (try? GoatClientCore.wireProjectBoardUpdateJson(json: json)).flatMap { LiveGoatCoreClientProjections.parseJSONObject($0) }
        #else
        return nil
        #endif
    }

    // MARK: - Projected fields

    private static func mapPlan(_ plan: [String: Any]) -> (goal: ThreadBoardGoal?, outcomes: [ThreadBoardOutcome]) {
        let title = nonEmpty(plan["goalTitle"]) ?? "", line = nonEmpty(plan["goalLine"]) ?? ""
        let outcomes = objects(plan["outcomes"]).compactMap { outcome -> ThreadBoardOutcome? in
            guard let id = nonEmpty(outcome["id"]), let text = nonEmpty(outcome["text"]) else { return nil }
            return ThreadBoardOutcome(id: id, text: text, status: .waiting, channel: nonEmpty(outcome["channel"]))
        }
        return (title.isEmpty && line.isEmpty ? nil : ThreadBoardGoal(title: title, summary: line), outcomes)
    }

    private static func mapEvent(_ event: [String: Any], membersByID: [String: ThreadBoardMember]) -> ThreadBoardPost? {
        guard let id = nonEmpty(event["eventId"]) else { return nil }
        let rawKind = event["kind"] as? String
        let kind: ThreadBoardPostKind = switch rawKind {
        case "ask", "decision_ref": .question
        case "emergency", "blocked": .urgent
        case "instruction": .instruction
        case "answer": .answer
        case "done": .done
        default: .update
        }
        let author = event["author"] as? [String: Any]
        let authorID: String, authorName: String
        var isDeparted = false
        switch author?["kind"] as? String {
        case "person": (authorID, authorName) = ("person", "You")
        case "member":
            authorID = nonEmpty(author?["member_id"]) ?? "member"
            let member = membersByID[authorID]
            authorName = member?.displayName ?? ThreadBoardFormatting.shortBoardID(authorID)
            isDeparted = member.map { !$0.isActive || $0.status == .departed } ?? false
        default: (authorID, authorName) = ("system", "System")
        }
        return ThreadBoardPost(
            id: id,
            seq: int(event["seq"]) ?? 0,
            authorID: authorID,
            authorName: authorName,
            kind: kind,
            body: event["text"] as? String ?? "",
            channel: nonEmpty(event["channel"]) ?? "main",
            isUrgent: event["urgent"] as? Bool == true || kind == .urgent,
            isResolved: event["isResolved"] as? Bool == true,
            isAuthorDepartedOrDone: isDeparted,
            isExternalUntrusted: event["untrustedSource"] is String,
            createdAt: (event["createdAt"] as? String).flatMap(LiveThreadRuntimeStore.parseRFC3339),
            replyToEventID: nonEmpty(event["replyTo"]),
            rootEventID: nonEmpty(event["rootEventId"]).flatMap { $0 == id ? nil : $0 },
            isEmergency: rawKind == "emergency"
        )
    }

    private static func mapMember(_ member: [String: Any]) -> ThreadBoardMember? {
        guard let id = nonEmpty(member["memberId"]) else { return nil }
        let isActive = member["active"] as? Bool ?? false
        let status: ThreadBoardMemberStatus = if !isActive { .departed } else if member["muted"] as? Bool == true { .muted } else {
            switch member["status"] as? String {
            case "working": .working
            case "done": .done
            case "muted": .muted
            default: .waiting
            }
        }
        return ThreadBoardMember(
            id: id,
            // RN `memberLabel` ignores the owner's alias. Without one the member is named by its thread, never by its raw id.
            alias: member["origin"] as? String == "owner" ? "" : member["alias"] as? String ?? "",
            hostName: member["hostName"] as? String,
            status: status,
            isActive: isActive,
            lastReadSeq: int(member["lastReadSeq"]) ?? 0,
            threadKey: nonEmpty(member["threadKey"])
        )
    }

    private static func channelNames(_ update: [String: Any]) -> [String] {
        objects(update["channels"]).compactMap { $0["archived"] as? Bool == true ? nil : nonEmpty($0["name"]) }
    }

    private static func objects(_ value: Any?) -> [[String: Any]] { value as? [[String: Any]] ?? [] }

    private static func int(_ value: Any?) -> Int? { LiveGoatCoreClientProjections.uint64Value(value).map { Int(clamping: $0) } }

    private static func nonEmpty(_ value: Any?) -> String? {
        guard let text = (value as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !text.isEmpty else { return nil }
        return text
    }
}
