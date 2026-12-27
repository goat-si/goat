// GOAT 2 Native Apple Watch Companion app.
// Target: `GOAT2NativeWatchCompanion` (`si.goat.goat2.native.watchkitapp`, App Group `group.si.goat.goat2.native`).
// Wire-compatible with `WatchConnectivitySessionDriver` (`payload` context + `approvalReply` interactive reply).

#if os(watchOS)
import CryptoKit
import Foundation
import SwiftUI
import WatchConnectivity

private struct WatchContextEnvelope: Codable, Sendable {
    var v: Int
    var updatedAtMs: Int64
    var activeCount: Int
    var pendingApprovalCount: Int
    var truncated: Bool
    var items: [WatchCompanionItem]
}

private struct WatchCompanionItem: Codable, Identifiable, Sendable {
    var environmentId: String
    var threadId: String
    var title: String
    var project: String
    var phase: String
    var status: String
    var approvalId: String?
    var actionToken: String?
    var approvalText: String?
    var approvalTruncated: Bool?
    var requiresPhoneAuth: Bool?

    var id: String { "\(environmentId)::\(threadId)" }

    /// Fail-closed gate (P0-2): Watch may offer Approve ONLY when full non-truncated command
    /// details are present and iPhone biometric/auth review is not required.
    var canApproveOnWatch: Bool {
        guard phase == "waiting_for_approval",
              approvalId != nil,
              actionToken != nil,
              approvalTruncated != true,
              requiresPhoneAuth != true,
              let text = approvalText?.trimmingCharacters(in: .whitespacesAndNewlines),
              !text.isEmpty
        else { return false }
        return true
    }

    var shownTextHash: String? {
        guard let text = approvalText?.trimmingCharacters(in: .whitespacesAndNewlines), !text.isEmpty else { return nil }
        return SHA256.hash(data: Data(text.utf8)).map { String(format: "%02x", $0) }.joined()
    }
}

private final class WatchOutboundPayloadBox: @unchecked Sendable {
    let payload: [String: Any]
    init(_ payload: [String: Any]) {
        self.payload = payload
    }
}

private enum WatchSessionDispatcher {
    private static let queue = DispatchQueue(label: "si.goat.watch-companion")

    /// Sends a live approval/deny reply over interactive `WCSession.sendMessage`.
    /// P0-2: NEVER falls back to queued `transferUserInfo` for `.approve` (fail closed if iPhone is unreachable).
    static func sendApproval(
        _ box: WatchOutboundPayloadBox,
        isApprove: Bool,
        onStatus: @escaping @Sendable (String) -> Void
    ) {
        queue.async {
            guard WCSession.isSupported() else {
                onStatus("open_on_iphone")
                return
            }
            let session = WCSession.default
            if session.isReachable {
                session.sendMessage(
                    box.payload,
                    replyHandler: { response in
                        let status = response["status"] as? String ?? "sent"
                        onStatus(status)
                    },
                    errorHandler: { _ in
                        if isApprove {
                            onStatus("iphone_unreachable_review_on_iphone")
                        } else {
                            queue.async {
                                WCSession.default.transferUserInfo(box.payload)
                                onStatus("queued")
                            }
                        }
                    }
                )
            } else if isApprove {
                onStatus("iphone_unreachable_review_on_iphone")
            } else {
                session.transferUserInfo(box.payload)
                onStatus("queued")
            }
        }
    }
}

@MainActor
private final class WatchCompanionSessionStore: NSObject, ObservableObject {
    @Published var snapshot: WatchContextEnvelope?
    @Published var statusNote: String?

    override init() {
        super.init()
        if WCSession.isSupported() {
            let session = WCSession.default
            session.delegate = self
            session.activate()
            if let json = session.receivedApplicationContext["payload"] as? String {
                applyContextJSON(json)
            }
        }
    }

    func sendApproval(item: WatchCompanionItem, decision: String) {
        let isApprove = (decision == "approve")
        if isApprove && !item.canApproveOnWatch {
            statusNote = "review_on_iphone"
            return
        }
        guard let approvalId = item.approvalId,
              let actionToken = item.actionToken,
              WCSession.isSupported()
        else {
            statusNote = "review_on_iphone"
            return
        }
        var reply: [String: Any] = [
            "v": 1,
            "approvalId": approvalId,
            "actionToken": actionToken,
            "decision": decision,
            "environmentId": item.environmentId,
            "threadId": item.threadId,
            "nonce": UUID().uuidString.lowercased(),
            "issuedAtMs": Int64(Date().timeIntervalSince1970 * 1000),
        ]
        if isApprove {
            guard let hash = item.shownTextHash else {
                statusNote = "review_on_iphone"
                return
            }
            reply["shownTextHash"] = hash
        }
        let box = WatchOutboundPayloadBox(["approvalReply": reply])
        WatchSessionDispatcher.sendApproval(box, isApprove: isApprove) { [weak self] status in
            Task { @MainActor in
                self?.statusNote = status
            }
        }
    }

    fileprivate func applyContextJSON(_ json: String) {
        guard let data = json.data(using: .utf8),
              let decoded = try? JSONDecoder().decode(WatchContextEnvelope.self, from: data)
        else {
            return
        }
        snapshot = decoded
    }
}

extension WatchCompanionSessionStore: WCSessionDelegate {
    nonisolated func session(
        _ session: WCSession,
        activationDidCompleteWith activationState: WCSessionActivationState,
        error: (any Error)?
    ) {
        guard activationState == .activated,
              let json = session.receivedApplicationContext["payload"] as? String
        else {
            return
        }
        Task { @MainActor in
            self.applyContextJSON(json)
        }
    }

    nonisolated func session(_ session: WCSession, didReceiveApplicationContext applicationContext: [String: Any]) {
        guard let json = applicationContext["payload"] as? String else { return }
        Task { @MainActor in
            self.applyContextJSON(json)
        }
    }
}

private struct WatchApprovalDetailView: View {
    let item: WatchCompanionItem
    let onDecision: (String) -> Void
    @State private var confirmApprove = false

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 8) {
                Text(item.title)
                    .font(.headline)
                    .fixedSize(horizontal: false, vertical: true)
                Text("\(item.project) · \(item.status)")
                    .font(.caption2)
                    .foregroundStyle(.secondary)
                if let details = item.approvalText?.trimmingCharacters(in: .whitespacesAndNewlines), !details.isEmpty {
                    Text(details)
                        .font(.footnote)
                        .fixedSize(horizontal: false, vertical: true)
                        .accessibilityLabel("Approval details: \(details)")
                }
                if item.canApproveOnWatch {
                    Button("Approve…") {
                        confirmApprove = true
                    }
                    .buttonStyle(.borderedProminent)
                    Button("Deny", role: .destructive) {
                        onDecision("deny")
                    }
                    .buttonStyle(.bordered)
                } else {
                    Text("Review on iPhone")
                        .font(.footnote.weight(.semibold))
                        .foregroundStyle(.orange)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .confirmationDialog(
            "Confirm Approval",
            isPresented: $confirmApprove,
            titleVisibility: .visible
        ) {
            Button("Approve") { onDecision("approve") }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text(item.approvalText ?? "")
        }
    }
}

@main
struct GoatWatchCompanionApp: App {
    @StateObject private var store = WatchCompanionSessionStore()

    var body: some Scene {
        WindowGroup {
            NavigationStack {
                List {
                    if let statusNote = store.statusNote, !statusNote.isEmpty {
                        Text("Last reply: \(statusNote)")
                            .font(.caption2)
                            .foregroundStyle(.secondary)
                    }
                    if let items = store.snapshot?.items, !items.isEmpty {
                        ForEach(items) { item in
                            if item.phase == "waiting_for_approval" {
                                NavigationLink {
                                    WatchApprovalDetailView(item: item) { decision in
                                        store.sendApproval(item: item, decision: decision)
                                    }
                                } label: {
                                    VStack(alignment: .leading, spacing: 4) {
                                        Text(item.title)
                                            .font(.headline)
                                            .lineLimit(2)
                                        Text("\(item.project) · \(item.canApproveOnWatch ? "Tap to review" : "Review on iPhone")")
                                            .font(.caption2)
                                            .foregroundStyle(item.canApproveOnWatch ? Color.secondary : Color.orange)
                                    }
                                }
                            } else {
                                VStack(alignment: .leading, spacing: 4) {
                                    Text(item.title)
                                        .font(.headline)
                                        .lineLimit(2)
                                    Text("\(item.project) · \(item.status)")
                                        .font(.caption2)
                                        .foregroundStyle(.secondary)
                                }
                            }
                        }
                    } else {
                        Text("No active GOAT runs")
                            .font(.footnote)
                            .foregroundStyle(.secondary)
                    }
                }
                .navigationTitle("GOAT 2")
            }
        }
    }
}
#endif
