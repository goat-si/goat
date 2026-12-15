import Foundation

extension SmokeMain {
  static func boardSmoke() throws {
    let root = "crates/goat2-contracts/tests/fixtures/"
    func fixture(_ path: String) throws -> [String: Any] {
      let data = try Data(contentsOf: URL(fileURLWithPath: root + path + "/basic.json"))
      return try JSONSerialization.jsonObject(with: data) as! [String: Any]
    }
    func json(_ value: Any) throws -> String {
      String(decoding: try JSONSerialization.data(withJSONObject: value), as: UTF8.self)
    }
    var read = try fixture("board_read_result")
    var events = read["events"] as! [[String: Any]]
    events[0]["kind"] = "ask"
    read["events"] = events
    var plan = try fixture("board_plan_read_result")
    var innerPlan = plan["plan"] as! [String: Any]
    innerPlan["outcomes"] = ["one", "two", "three"].map { ["id": $0, "text": $0] }
    plan["plan"] = innerPlan
    let scope: [String: Any] = ["accountGeneration": 1.0, "environmentId": "env-1", "machineId": "mac-1", "boardId": read["boardId"]!, "epoch": read["epoch"]!]
    let snapshot: [String: Any] = ["read": read, "members": try fixture("board_members_result"), "plan": plan, "summary": try fixture("board_summary"), "lastReadSeq": 13]
    let bridge = GoatBoardBridge()
    let attached = bridge.attachBoard(scope: scope, snapshotJson: try json(snapshot))
    expect(attached["ok"] as? Bool == true, "board snapshot attached: \(attached)")
    let patch = attached["value"] as! [String: Any]
    let summary = patch["summary"] as! [String: Any]
    expect(patch["full"] as? Bool == true && (summary["goal"] as? [String: Any])?["title"] as? String == "Ship the board", "board full patch and goal")
    expect((patch["outcomes"] as? [[String: Any]])?.count == 3 && (patch["attention"] as? [[String: Any]])?.count == 1, "board outcomes and attention")
    for key in ["scope", "fromRevision", "revision", "removedOutcomeIds", "removedAttentionRootIds", "events", "removedEventIds", "receipts", "members", "removedMemberIds"] {
      expect(patch[key] != nil, "board patch has \(key)")
    }
    var update = try fixture("board_update")
    var event = update["event"] as! [String: Any]
    event["seq"] = 15; event["eventId"] = "bev_15"; event["rootEventId"] = "bev_15"; event.removeValue(forKey: "replyTo")
    update["event"] = event
    expect(bridge.applyBoard(scope: scope, updateJson: try json(update))["ok"] as? Bool == true, "board event applied")
    let drained = bridge.drainBoard(scope: scope, fromRevision: 0)
    expect((drained["value"] as? [String: Any])?["full"] as? Bool == true, "drain zero returns full patch")
    event["seq"] = 17; event["eventId"] = "bev_17"; update["event"] = event
    let gap = bridge.applyBoard(scope: scope, updateJson: try json(update))
    expect((gap["rejection"] as? [String: Any])?["code"] as? String == "revision_gap", "board gap rejected")
    expect(bridge.markRead(scope: scope, seq: 15)["ok"] as? Bool == true, "board mark read")
    expect(bridge.detachBoard(scope: scope)["value"] as? Bool == true, "board detached")
  }
}
