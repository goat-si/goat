import Foundation

extension LiveGoatCoreClient {
    /// thread_pull_request (ThreadPullRequestStatus). The phone may watch a link but not add or remove one: the host
    /// refuses both on phone connections (phone_policy.rs LocalUiOnly).
    static func parseThreadLinkedPullRequests(
        _ root: [String: Any],
        environmentID: String,
        projectID: String,
        canWatch: Bool = true
    ) -> [ThreadLinkedPullRequestRecord] {
        let container = (root["threadPullRequest"] as? [String: Any]) ?? root
        let rows: [[String: Any]] = {
            if let list = container["linkedPullRequests"] as? [[String: Any]] { return list }
            if let list = container["pullRequests"] as? [[String: Any]] { return list }
            if let single = container["pullRequest"] as? [String: Any] { return [single] }
            return []
        }()
        let links = rows.filter { ($0["url"] as? String)?.isEmpty == false }
        let places = LinkedPullRequestStack.places(links.map(LinkedPullRequestStack.Layer.init))
        return zip(links, places).map { row, place in
            // The list screen reads the same summary, so both show the same checks, review and author.
            let entry = parsePullRequestEntry(row, environmentID: environmentID, environmentLabel: "", defaultProjectID: projectID)
            let state: PrState? = (row["state"] as? String).flatMap { raw in
                PrState.allCases.first { $0.rawValue.lowercased() == raw.lowercased() }
            }
            return ThreadLinkedPullRequestRecord(
                environmentId: environmentID,
                projectId: (row["projectId"] as? String) ?? projectID,
                repository: (row["repository"] as? String) ?? "",
                number: (row["number"] as? Int) ?? 0,
                host: row["host"] as? String,
                url: (row["url"] as? String) ?? "",
                title: row["title"] as? String,
                state: state,
                isDraft: (row["isDraft"] as? Bool) ?? false,
                mergeability: entry?.mergeability ?? .unknown,
                author: entry?.author,
                checksState: entry?.checksState ?? .empty,
                reviewDecision: entry?.reviewDecision ?? .none,
                additions: (row["additions"] as? Int) ?? 0,
                deletions: (row["deletions"] as? Int) ?? 0,
                updatedAtMs: (entry?.updatedAtMs).flatMap { $0 > 0 ? $0 : nil },
                stack: entry?.stack ?? place.stack,
                depth: (row["depth"] as? Int) ?? place.depth,
                source: (row["source"] as? String) ?? "manual",
                isWatching: (row["isWatching"] as? Bool) ?? (row["watching"] as? Bool) ?? false,
                canLink: false,
                canWatch: canWatch,
                canEdit: false
            )
        }
    }
}

/// The host sends no stack with a linked pull request. One whose base is another's head sits on top of it
/// (packages/client-runtime/src/threadPullRequests.ts resolveThreadPullRequestChains).
enum LinkedPullRequestStack {
    struct Layer {
        let repository: String
        let head: String
        let base: String

        init(repository: String, head: String, base: String) {
            self.repository = repository
            self.head = head
            self.base = base
        }

        init(_ row: [String: Any]) {
            let host = (row["host"] as? String) ?? ""
            repository = "\(host)/\((row["repository"] as? String) ?? "")".lowercased()
            head = (row["headBranch"] as? String) ?? ""
            base = (row["baseBranch"] as? String) ?? ""
        }
    }

    struct Place: Equatable {
        var depth = 0
        var stack: PullRequestStackPosition?
    }

    static func places(_ layers: [Layer]) -> [Place] {
        func key(_ layer: Layer, _ branch: String) -> String { "\(layer.repository):\(branch)" }
        // Two links with one head name no clear parent.
        var byHead: [String: Int?] = [:]
        for (index, layer) in layers.enumerated() where !layer.head.isEmpty {
            let head = key(layer, layer.head)
            byHead[head] = .some(byHead[head] == nil ? index : nil)
        }
        func parent(_ index: Int) -> Int? {
            guard !layers[index].base.isEmpty, let found = byHead[key(layers[index], layers[index].base)], let found, found != index else { return nil }
            return found
        }
        var depths = [Int](repeating: 0, count: layers.count)
        var roots = Array(layers.indices)
        for index in layers.indices {
            var (current, seen) = (index, Set([index]))
            while let next = parent(current) {
                // Branches that point at each other are no stack.
                guard seen.insert(next).inserted else { (current, seen) = (index, [index]); break }
                current = next
            }
            roots[index] = current
            depths[index] = seen.count - 1
        }
        return layers.indices.map { index in
            let stack = layers.indices.filter { roots[$0] == roots[index] }
            guard stack.count > 1 else { return Place() }
            return Place(depth: depths[index], stack: PullRequestStackPosition(position: depths[index] + 1, total: stack.count))
        }
    }
}
