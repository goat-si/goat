import Foundation

// Pure-Swift SwiftPM fallback & test helper extension for GenUI intents, bindings, and all 22 node types.
// In live iOS builds (`canImport(GoatClientCore)`), `GenUiValidator.parse` routes 100% through Rust
// `wire_rich_ffi.rs::rich_validate_genui_card_json`.
extension GenUiValidator {
    static func intent(_ raw: Any?) throws -> GenUiIntent {
        guard let object = raw as? [String: Any] else { throw reject("invalid_intent", "intent must be an object") }
        let kind = object["kind"] as? String
        switch kind {
        case "send_prompt": return .sendPrompt(promptTemplate: try safeText("send_prompt.promptTemplate", object["promptTemplate"]))
        case "submit_form":
            guard let fields = object["fields"] as? [Any], fields.count <= maxStateEntries else { throw reject("invalid_intent", "submit_form.fields must be an array within bounds") }
            return .submitForm(title: try optionalSafeText("submit_form.title", object["title"]), fields: try fields.enumerated().map { try identifier("submit_form.fields[\($0.offset)]", $0.element) })
        case "set_state": return .setState(stateKey: try identifier("set_state.stateKey", object["stateKey"]), value: try stateValue("set_state.value", object["value"]))
        case "reset_state": return .resetState
        case "copy_text": return .copyText(textTemplate: try safeText("copy_text.textTemplate", object["textTemplate"]))
        case "open_file":
            let path = try relativePath(object["relativePath"])
            var line: Int?
            if let rawLine = present(object["line"]) {
                guard let v = integer(rawLine), v >= 1, v <= 1_000_000 else { throw reject("invalid_line", "open_file.line must be a positive integer") }
                line = v
            }
            return .openFile(relativePath: path, line: line)
        case "run_command_proposal":
            return .runCommandProposal(commandTemplate: try safeText("run_command_proposal.commandTemplate", object["commandTemplate"]), rationale: try optionalSafeText("run_command_proposal.rationale", object["rationale"]))
        case "dismiss": return .dismiss
        default: throw reject("unknown_intent_kind", "unsupported intent kind: \(kind ?? String(describing: object["kind"] ?? "undefined"))")
        }
    }

    static func binding(_ raw: Any?) throws -> GenUiStateBinding {
        guard let object = raw as? [String: Any] else { throw reject("invalid_binding", "binding must be an object") }
        let kind = object["kind"] as? String
        switch kind {
        case "value":
            return .value(nodeId: try identifier("binding.nodeId", object["nodeId"]), stateKey: try identifier("binding.stateKey", object["stateKey"]), defaultValue: try present(object["defaultValue"]).map { try stateValue("binding.defaultValue", $0) })
        case "visibility", "disabled":
            guard let op = try optionalEnum("binding.op", object["op"], GenUiConditionOp.self) else { throw reject("invalid_binding", "condition binding requires op") }
            let nodeId = try identifier("binding.nodeId", object["nodeId"]), stateKey = try identifier("binding.stateKey", object["stateKey"])
            let compareTo = try present(object["compareTo"]).map { try stateValue("binding.compareTo", $0) }
            return kind == "visibility" ? .visibility(nodeId: nodeId, stateKey: stateKey, op: op, compareTo: compareTo) : .disabled(nodeId: nodeId, stateKey: stateKey, op: op, compareTo: compareTo)
        case "text_template": return .textTemplate(nodeId: try identifier("binding.nodeId", object["nodeId"]), template: try safeText("binding.template", object["template"]))
        case "computed":
            guard let op = try optionalEnum("binding.op", object["op"], GenUiComputedOp.self) else { throw reject("invalid_binding", "computed binding requires op") }
            guard let sources = object["sourceKeys"] as? [Any], !sources.isEmpty, sources.count <= 16 else { throw reject("invalid_computed_sources", "computed.sourceKeys must contain 1..=16 keys") }
            return .computed(targetKey: try identifier("binding.targetKey", object["targetKey"]), op: op, sourceKeys: try sources.enumerated().map { try identifier("binding.sourceKeys[\($0.offset)]", $0.element) }, separator: try optionalSafeText("binding.separator", object["separator"]))
        default: throw reject("unknown_binding_kind", "unsupported binding kind: \(kind ?? "undefined")")
        }
    }

    /// Bytes, because String equality merges two encodings of one accent that the Rust contract keeps apart.
    private static func requireUnique(_ values: [String], _ code: String, _ field: String) throws {
        guard Set(values.map { Array($0.utf8) }).count == values.count else { throw reject(code, "\(field) must be unique in its list") }
    }

    static func selectOptions(_ raw: Any?) throws -> [GenUiSelectOption] {
        guard let list = raw as? [Any], !list.isEmpty, list.count <= maxCollectionItems else { throw reject("invalid_options", "options must contain 1..=100 items") }
        let options = try list.enumerated().map { idx, entry in
            guard let object = entry as? [String: Any] else { throw reject("invalid_options", "option[\(idx)] must be an object") }
            return GenUiSelectOption(value: try safeText("option[\(idx)].value", object["value"]), label: try safeText("option[\(idx)].label", object["label"]), description: try optionalSafeText("option[\(idx)].description", object["description"]))
        }
        try requireUnique(options.map(\.value), "duplicate_option_value", "option.value")
        return options
    }

    static func node(_ raw: Any?, depth: Int, counter: inout Int, intents: [String: GenUiIntent]) throws -> GenUiNode {
        if depth > maxDepth { throw reject("max_depth_exceeded", "node depth exceeds \(maxDepth)") }
        counter += 1
        if counter > maxNodes { throw reject("max_nodes_exceeded", "node count exceeds \(maxNodes)") }
        guard let object = raw as? [String: Any] else { throw reject("invalid_node", "node must be an object") }
        let id = try identifier("node.id", object["id"])
        func children(_ value: Any?) throws -> [GenUiNode] {
            guard let list = value as? [Any] else { throw reject("invalid_children", "node \(id) requires children array") }
            let nodes = try list.map { try node($0, depth: depth + 1, counter: &counter, intents: intents) }
            try requireUnique(nodes.map(\.id), "duplicate_node_id", "node.id")
            return nodes
        }
        switch object["type"] as? String {
        case "stack":
            return .stack(id: id, direction: try optionalEnum("stack.direction", object["direction"], GenUiDirection.self), gap: try optionalEnum("stack.gap", object["gap"], GenUiSpacing.self), align: try optionalEnum("stack.align", object["align"], GenUiAlign.self), justify: try optionalEnum("stack.justify", object["justify"], GenUiJustify.self), wrap: try optionalBool("stack.wrap", object["wrap"]), children: try children(object["children"]))
        case "grid":
            guard let cols = integer(object["columns"]), (1...4).contains(cols) else { throw reject("invalid_grid_columns", "grid.columns must be integer 1..=4") }
            return .grid(id: id, columns: cols, gap: try optionalEnum("grid.gap", object["gap"], GenUiSpacing.self), children: try children(object["children"]))
        case "section":
            return .section(id: id, title: try safeText("section.title", object["title"]), collapsible: try optionalBool("section.collapsible", object["collapsible"]), defaultCollapsed: try optionalBool("section.defaultCollapsed", object["defaultCollapsed"]), children: try children(object["children"]))
        case "divider": return .divider(id: id, label: try optionalSafeText("divider.label", object["label"]))
        case "spacer": return .spacer(id: id, size: try optionalEnum("spacer.size", object["size"], GenUiSpacing.self))
        case "tabs":
            let stateKey = try present(object["stateKey"]).map { try identifier("tabs.stateKey", $0) }
            guard let list = object["tabs"] as? [Any], !list.isEmpty, list.count <= 12 else { throw reject("invalid_tabs", "tabs must contain 1..=12 tab items") }
            let tabs = try list.enumerated().map { idx, entry -> GenUiTabItem in
                guard let tab = entry as? [String: Any] else { throw reject("invalid_tabs", "tabs[\(idx)] must be an object") }
                return GenUiTabItem(id: try identifier("tabs[\(idx)].id", tab["id"]), label: try safeText("tabs[\(idx)].label", tab["label"]), children: try children(tab["children"]))
            }
            try requireUnique(tabs.map(\.id), "duplicate_tab_id", "tab.id")
            return .tabs(id: id, stateKey: stateKey, tabs: tabs)
        case "heading":
            var level: Int?
            if let raw = present(object["level"]) {
                guard let v = integer(raw), (1...3).contains(v) else { throw reject("invalid_heading_level", "heading.level must be 1..=3") }
                level = v
            }
            return .heading(id: id, text: try safeText("heading.text", object["text"]), level: level)
        case "text": return .text(id: id, text: try safeText("text.text", object["text"]), style: try optionalEnum("text.style", object["style"], GenUiTextStyle.self), tone: try optionalEnum("text.tone", object["tone"], GenUiTone.self))
        case "badge": return .badge(id: id, label: try safeText("badge.label", object["label"]), tone: try optionalEnum("badge.tone", object["tone"], GenUiTone.self))
        case "metric": return .metric(id: id, label: try safeText("metric.label", object["label"]), value: try safeText("metric.value", object["value"]), delta: try optionalSafeText("metric.delta", object["delta"]), unit: try optionalSafeText("metric.unit", object["unit"]))
        case "key_value":
            guard let list = object["items"] as? [Any], list.count <= maxCollectionItems else { throw reject("collection_too_large", "key_value.items exceeds limit") }
            return .keyValue(id: id, items: try list.enumerated().map { idx, entry in
                guard let item = entry as? [String: Any] else { throw reject("invalid_node", "key_value.items[\(idx)] must be an object") }
                return GenUiKeyValueItem(key: try safeText("key_value.items[\(idx)].key", item["key"]), value: try safeText("key_value.items[\(idx)].value", item["value"]), mono: try optionalBool("key_value.items[\(idx)].mono", item["mono"]))
            })
        case "table":
            guard let rawCols = object["columns"] as? [Any], !rawCols.isEmpty, rawCols.count <= 12 else { throw reject("invalid_table_columns", "table.columns must contain 1..=12 entries") }
            guard let rawRows = object["rows"] as? [Any], rawRows.count <= maxCollectionItems else { throw reject("collection_too_large", "table.rows exceeds limit") }
            let cols = try rawCols.enumerated().map { idx, entry -> GenUiTableColumn in
                guard let col = entry as? [String: Any] else { throw reject("invalid_table_columns", "table.columns[\(idx)] must be an object") }
                return GenUiTableColumn(key: try identifier("table.columns[\(idx)].key", col["key"]), label: try safeText("table.columns[\(idx)].label", col["label"]), align: try optionalEnum("table.columns[\(idx)].align", col["align"], GenUiAlign.self), numeric: try optionalBool("table.columns[\(idx)].numeric", col["numeric"]))
            }
            try requireUnique(cols.map(\.key), "duplicate_column_key", "table.column.key")
            let rows = try rawRows.enumerated().map { rIdx, entry -> [String] in
                guard let row = entry as? [Any], row.count <= cols.count else { throw reject("invalid_table_row", "table.rows[\(rIdx)] invalid length") }
                return try row.enumerated().map { try safeText("table.rows[\(rIdx)][\($0.offset)]", $0.element) }
            }
            return .table(id: id, columns: cols, rows: rows, caption: try optionalSafeText("table.caption", object["caption"]))
        case "code": return .code(id: id, code: try safeText("code.code", object["code"]), language: try present(object["language"]).map { try identifier("code.language", $0) }, copyable: try optionalBool("code.copyable", object["copyable"]))
        case "progress":
            guard let value = number(object["value"]), value.isFinite, value >= 0 else { throw reject("invalid_progress", "progress.value must be finite >= 0") }
            var maxVal: Double?
            if let raw = present(object["max"]) {
                guard let parsed = number(raw), parsed.isFinite, parsed > 0 else { throw reject("invalid_progress", "progress.max must be finite > 0") }
                maxVal = parsed
            }
            return .progress(id: id, value: value, max: maxVal, label: try optionalSafeText("progress.label", object["label"]))
        case "callout": return .callout(id: id, title: try optionalSafeText("callout.title", object["title"]), body: try safeText("callout.body", object["body"]), tone: try optionalEnum("callout.tone", object["tone"], GenUiTone.self))
        case "list":
            guard let list = object["items"] as? [Any], list.count <= maxCollectionItems else { throw reject("collection_too_large", "list.items exceeds limit") }
            return .list(id: id, style: try optionalEnum("list.style", object["style"], GenUiListStyle.self), items: try list.enumerated().map { idx, entry in
                guard let item = entry as? [String: Any] else { throw reject("invalid_node", "list.items[\(idx)] must be an object") }
                return GenUiListItem(text: try safeText("list.items[\(idx)].text", item["text"]), checked: try optionalBool("list.items[\(idx)].checked", item["checked"]))
            })
        case "button":
            let intentId = try identifier("button.intentId", object["intentId"])
            if intents[intentId] == nil { throw reject("unknown_intent", "button \(id) references unknown intent \(intentId)") }
            return .button(id: id, label: try safeText("button.label", object["label"]), intentId: intentId, variant: try optionalEnum("button.variant", object["variant"], GenUiButtonVariant.self), disabled: try optionalBool("button.disabled", object["disabled"]))
        case "text_input":
            let submitIntentId = try present(object["submitIntentId"]).map { try identifier("text_input.submitIntentId", $0) }
            if let submitIntentId, intents[submitIntentId] == nil { throw reject("unknown_intent", "text_input \(id) references unknown intent \(submitIntentId)") }
            return .textInput(id: id, label: try safeText("text_input.label", object["label"]), stateKey: try identifier("text_input.stateKey", object["stateKey"]), placeholder: try optionalSafeText("text_input.placeholder", object["placeholder"]), multiline: try optionalBool("text_input.multiline", object["multiline"]), submitIntentId: submitIntentId)
        case "select": return .select(id: id, label: try safeText("select.label", object["label"]), stateKey: try identifier("select.stateKey", object["stateKey"]), options: try selectOptions(object["options"]))
        case "toggle": return .toggle(id: id, label: try safeText("toggle.label", object["label"]), stateKey: try identifier("toggle.stateKey", object["stateKey"]), description: try optionalSafeText("toggle.description", object["description"]))
        case "slider":
            guard let min = number(object["min"]), let max = number(object["max"]), min.isFinite, max.isFinite, min < max else { throw reject("invalid_slider_range", "slider requires finite min < max") }
            var step: Double?
            if let raw = present(object["step"]) {
                guard let parsed = number(raw), parsed.isFinite, parsed > 0 else { throw reject("invalid_slider_step", "slider.step must be finite > 0") }
                step = parsed
            }
            return .slider(id: id, label: try safeText("slider.label", object["label"]), stateKey: try identifier("slider.stateKey", object["stateKey"]), min: min, max: max, step: step, unit: try optionalSafeText("slider.unit", object["unit"]))
        case "radio_group": return .radioGroup(id: id, label: try safeText("radio_group.label", object["label"]), stateKey: try identifier("radio_group.stateKey", object["stateKey"]), options: try selectOptions(object["options"]))
        case let type: throw reject("unknown_node_type", "unsupported node type: \(type ?? "undefined")")
        }
    }
}
