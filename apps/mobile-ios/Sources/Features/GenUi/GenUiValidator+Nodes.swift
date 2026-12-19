import Foundation

// Intents, bindings and the 22 node types of RN `validate.ts` (`parseIntent`, `parseBinding`, `parseNode`).
extension GenUiValidator {
    static func intent(_ raw: Any?) throws -> GenUiIntent {
        guard let object = raw as? [String: Any] else { throw reject("invalid_intent", "intent must be an object") }
        let kind = object["kind"] as? String
        switch kind {
        case "send_prompt":
            return .sendPrompt(promptTemplate: try safeText("send_prompt.promptTemplate", object["promptTemplate"]))
        case "submit_form":
            guard let fields = object["fields"] as? [Any], fields.count <= maxStateEntries else {
                throw reject("invalid_intent", "submit_form.fields must be an array within bounds")
            }
            let title = try optionalSafeText("submit_form.title", object["title"])
            return .submitForm(title: title, fields: try fields.enumerated().map { try identifier("submit_form.fields[\($0.offset)]", $0.element) })
        case "set_state":
            return .setState(stateKey: try identifier("set_state.stateKey", object["stateKey"]),
                             value: try stateValue("set_state.value", object["value"]))
        case "reset_state":
            return .resetState
        case "copy_text":
            return .copyText(textTemplate: try safeText("copy_text.textTemplate", object["textTemplate"]))
        case "open_file":
            let path = try relativePath(object["relativePath"])
            var line: Int?
            if let rawLine = present(object["line"]) {
                guard let value = integer(rawLine), value >= 1, value <= 1_000_000 else {
                    throw reject("invalid_line", "open_file.line must be a positive integer")
                }
                line = value
            }
            return .openFile(relativePath: path, line: line)
        case "run_command_proposal":
            let rationale = try optionalSafeText("run_command_proposal.rationale", object["rationale"])
            return .runCommandProposal(commandTemplate: try safeText("run_command_proposal.commandTemplate", object["commandTemplate"]),
                                       rationale: rationale)
        case "dismiss":
            return .dismiss
        default:
            throw reject("unknown_intent_kind", "unsupported intent kind: \(kind ?? String(describing: object["kind"] ?? "undefined"))")
        }
    }

    static func binding(_ raw: Any?) throws -> GenUiStateBinding {
        guard let object = raw as? [String: Any] else { throw reject("invalid_binding", "binding must be an object") }
        let kind = object["kind"] as? String
        switch kind {
        case "value":
            let defaultValue = try present(object["defaultValue"]).map { try stateValue("binding.defaultValue", $0) }
            return .value(nodeId: try identifier("binding.nodeId", object["nodeId"]),
                          stateKey: try identifier("binding.stateKey", object["stateKey"]), defaultValue: defaultValue)
        case "visibility", "disabled":
            guard let op = try optionalEnum("binding.op", object["op"], GenUiConditionOp.self) else {
                throw reject("invalid_binding", "condition binding requires op")
            }
            let compareTo = try present(object["compareTo"]).map { try stateValue("binding.compareTo", $0) }
            let nodeId = try identifier("binding.nodeId", object["nodeId"])
            let stateKey = try identifier("binding.stateKey", object["stateKey"])
            return kind == "visibility"
                ? .visibility(nodeId: nodeId, stateKey: stateKey, op: op, compareTo: compareTo)
                : .disabled(nodeId: nodeId, stateKey: stateKey, op: op, compareTo: compareTo)
        case "text_template":
            return .textTemplate(nodeId: try identifier("binding.nodeId", object["nodeId"]),
                                 template: try safeText("binding.template", object["template"]))
        case "computed":
            guard let op = try optionalEnum("binding.op", object["op"], GenUiComputedOp.self) else {
                throw reject("invalid_binding", "computed binding requires op")
            }
            guard let sources = object["sourceKeys"] as? [Any], !sources.isEmpty, sources.count <= 16 else {
                throw reject("invalid_computed_sources", "computed.sourceKeys must contain 1..=16 keys")
            }
            let separator = try optionalSafeText("binding.separator", object["separator"])
            return .computed(targetKey: try identifier("binding.targetKey", object["targetKey"]), op: op,
                             sourceKeys: try sources.enumerated().map { try identifier("binding.sourceKeys[\($0.offset)]", $0.element) },
                             separator: separator)
        default:
            throw reject("unknown_binding_kind", "unsupported binding kind: \(kind ?? "undefined")")
        }
    }

    static func selectOptions(_ raw: Any?) throws -> [GenUiSelectOption] {
        guard let list = raw as? [Any], !list.isEmpty, list.count <= maxCollectionItems else {
            throw reject("invalid_options", "options must contain 1..=100 items")
        }
        return try list.enumerated().map { index, entry in
            guard let object = entry as? [String: Any] else { throw reject("invalid_options", "option[\(index)] must be an object") }
            let description = try optionalSafeText("option[\(index)].description", object["description"])
            return GenUiSelectOption(value: try safeText("option[\(index)].value", object["value"]),
                                     label: try safeText("option[\(index)].label", object["label"]), description: description)
        }
    }

    static func node(_ raw: Any?, depth: Int, counter: inout Int, intents: [String: GenUiIntent]) throws -> GenUiNode {
        if depth > maxDepth { throw reject("max_depth_exceeded", "node depth exceeds \(maxDepth)") }
        counter += 1
        if counter > maxNodes { throw reject("max_nodes_exceeded", "node count exceeds \(maxNodes)") }
        guard let object = raw as? [String: Any] else { throw reject("invalid_node", "node must be an object") }
        let id = try identifier("node.id", object["id"])
        func children(_ value: Any?) throws -> [GenUiNode] {
            guard let list = value as? [Any] else { throw reject("invalid_children", "node \(id) requires children array") }
            return try list.map { try node($0, depth: depth + 1, counter: &counter, intents: intents) }
        }
        let type = object["type"] as? String
        switch type {
        case let type? where ["stack", "grid", "section", "divider", "spacer", "tabs"].contains(type):
            return try layoutNode(type, id: id, object, children: children)
        case let type? where ["heading", "text", "badge", "metric", "key_value", "table", "code", "progress", "callout", "list"].contains(type):
            return try displayNode(type, id: id, object)
        case let type? where ["button", "text_input", "select", "toggle", "slider", "radio_group"].contains(type):
            return try interactiveNode(type, id: id, object, intents: intents)
        default:
            throw reject("unknown_node_type", "unsupported node type: \(type ?? "undefined")")
        }
    }

    private static func layoutNode(_ type: String, id: String, _ object: [String: Any],
                                   children: (Any?) throws -> [GenUiNode]) throws -> GenUiNode {
        switch type {
        case "stack":
            let direction = try optionalEnum("stack.direction", object["direction"], GenUiDirection.self)
            let gap = try optionalEnum("stack.gap", object["gap"], GenUiSpacing.self)
            let align = try optionalEnum("stack.align", object["align"], GenUiAlign.self)
            let justify = try optionalEnum("stack.justify", object["justify"], GenUiJustify.self)
            let wrap = try optionalBool("stack.wrap", object["wrap"])
            return .stack(id: id, direction: direction, gap: gap, align: align, justify: justify, wrap: wrap,
                          children: try children(object["children"]))
        case "grid":
            guard let columns = integer(object["columns"]), (1...4).contains(columns) else {
                throw reject("invalid_grid_columns", "grid.columns must be integer 1..=4")
            }
            let gap = try optionalEnum("grid.gap", object["gap"], GenUiSpacing.self)
            return .grid(id: id, columns: columns, gap: gap, children: try children(object["children"]))
        case "section":
            let collapsible = try optionalBool("section.collapsible", object["collapsible"])
            let defaultCollapsed = try optionalBool("section.defaultCollapsed", object["defaultCollapsed"])
            return .section(id: id, title: try safeText("section.title", object["title"]), collapsible: collapsible,
                            defaultCollapsed: defaultCollapsed, children: try children(object["children"]))
        case "divider":
            return .divider(id: id, label: try optionalSafeText("divider.label", object["label"]))
        case "spacer":
            return .spacer(id: id, size: try optionalEnum("spacer.size", object["size"], GenUiSpacing.self))
        default: // tabs
            let stateKey = try present(object["stateKey"]).map { try identifier("tabs.stateKey", $0) }
            guard let list = object["tabs"] as? [Any], !list.isEmpty, list.count <= 12 else {
                throw reject("invalid_tabs", "tabs must contain 1..=12 tab items")
            }
            let tabs = try list.enumerated().map { index, entry -> GenUiTabItem in
                guard let tab = entry as? [String: Any] else { throw reject("invalid_tabs", "tabs[\(index)] must be an object") }
                return GenUiTabItem(id: try identifier("tabs[\(index)].id", tab["id"]),
                                    label: try safeText("tabs[\(index)].label", tab["label"]),
                                    children: try children(tab["children"]))
            }
            return .tabs(id: id, stateKey: stateKey, tabs: tabs)
        }
    }
}
