import Foundation

// Display and interactive node types of RN `validate.ts` `parseNode`.
extension GenUiValidator {
    static func displayNode(_ type: String, id: String, _ object: [String: Any]) throws -> GenUiNode {
        switch type {
        case "heading":
            var level: Int?
            if let raw = present(object["level"]) {
                guard let value = integer(raw), (1...3).contains(value) else {
                    throw reject("invalid_heading_level", "heading.level must be 1..=3")
                }
                level = value
            }
            return .heading(id: id, text: try safeText("heading.text", object["text"]), level: level)
        case "text":
            let style = try optionalEnum("text.style", object["style"], GenUiTextStyle.self)
            let tone = try optionalEnum("text.tone", object["tone"], GenUiTone.self)
            return .text(id: id, text: try safeText("text.text", object["text"]), style: style, tone: tone)
        case "badge":
            let tone = try optionalEnum("badge.tone", object["tone"], GenUiTone.self)
            return .badge(id: id, label: try safeText("badge.label", object["label"]), tone: tone)
        case "metric":
            let delta = try optionalSafeText("metric.delta", object["delta"])
            let unit = try optionalSafeText("metric.unit", object["unit"])
            return .metric(id: id, label: try safeText("metric.label", object["label"]),
                           value: try safeText("metric.value", object["value"]), delta: delta, unit: unit)
        case "key_value":
            guard let list = object["items"] as? [Any], list.count <= maxCollectionItems else {
                throw reject("collection_too_large", "key_value.items exceeds limit")
            }
            let items = try list.enumerated().map { index, entry -> GenUiKeyValueItem in
                guard let item = entry as? [String: Any] else { throw reject("invalid_node", "key_value.items[\(index)] must be an object") }
                let mono = try optionalBool("key_value.items[\(index)].mono", item["mono"])
                return GenUiKeyValueItem(key: try safeText("key_value.items[\(index)].key", item["key"]),
                                         value: try safeText("key_value.items[\(index)].value", item["value"]), mono: mono)
            }
            return .keyValue(id: id, items: items)
        case "table":
            guard let rawColumns = object["columns"] as? [Any], !rawColumns.isEmpty, rawColumns.count <= 12 else {
                throw reject("invalid_table_columns", "table.columns must contain 1..=12 entries")
            }
            guard let rawRows = object["rows"] as? [Any], rawRows.count <= maxCollectionItems else {
                throw reject("collection_too_large", "table.rows exceeds limit")
            }
            let columns = try rawColumns.enumerated().map { index, entry -> GenUiTableColumn in
                guard let column = entry as? [String: Any] else {
                    throw reject("invalid_table_columns", "table.columns[\(index)] must be an object")
                }
                let align = try optionalEnum("table.columns[\(index)].align", column["align"], GenUiAlign.self)
                let numeric = try optionalBool("table.columns[\(index)].numeric", column["numeric"])
                return GenUiTableColumn(key: try identifier("table.columns[\(index)].key", column["key"]),
                                        label: try safeText("table.columns[\(index)].label", column["label"]),
                                        align: align, numeric: numeric)
            }
            let rows = try rawRows.enumerated().map { rowIndex, entry -> [String] in
                guard let row = entry as? [Any], row.count <= columns.count else {
                    throw reject("invalid_table_row", "table.rows[\(rowIndex)] invalid length")
                }
                return try row.enumerated().map { try safeText("table.rows[\(rowIndex)][\($0.offset)]", $0.element) }
            }
            let caption = try optionalSafeText("table.caption", object["caption"])
            return .table(id: id, columns: columns, rows: rows, caption: caption)
        case "code":
            let language = try present(object["language"]).map { try identifier("code.language", $0) }
            let copyable = try optionalBool("code.copyable", object["copyable"])
            return .code(id: id, code: try safeText("code.code", object["code"]), language: language, copyable: copyable)
        case "progress":
            guard let value = number(object["value"]), value.isFinite, value >= 0 else {
                throw reject("invalid_progress", "progress.value must be finite >= 0")
            }
            var max: Double?
            if let raw = present(object["max"]) {
                guard let parsed = number(raw), parsed.isFinite, parsed > 0 else {
                    throw reject("invalid_progress", "progress.max must be finite > 0")
                }
                max = parsed
            }
            let label = try optionalSafeText("progress.label", object["label"])
            return .progress(id: id, value: value, max: max, label: label)
        case "callout":
            let title = try optionalSafeText("callout.title", object["title"])
            let tone = try optionalEnum("callout.tone", object["tone"], GenUiTone.self)
            return .callout(id: id, title: title, body: try safeText("callout.body", object["body"]), tone: tone)
        default: // list
            let style = try optionalEnum("list.style", object["style"], GenUiListStyle.self)
            guard let list = object["items"] as? [Any], list.count <= maxCollectionItems else {
                throw reject("collection_too_large", "list.items exceeds limit")
            }
            let items = try list.enumerated().map { index, entry -> GenUiListItem in
                guard let item = entry as? [String: Any] else { throw reject("invalid_node", "list.items[\(index)] must be an object") }
                let checked = try optionalBool("list.items[\(index)].checked", item["checked"])
                return GenUiListItem(text: try safeText("list.items[\(index)].text", item["text"]), checked: checked)
            }
            return .list(id: id, style: style, items: items)
        }
    }

    static func interactiveNode(_ type: String, id: String, _ object: [String: Any],
                                intents: [String: GenUiIntent]) throws -> GenUiNode {
        switch type {
        case "button":
            let intentId = try identifier("button.intentId", object["intentId"])
            if intents[intentId] == nil { throw reject("unknown_intent", "button \(id) references unknown intent \(intentId)") }
            let variant = try optionalEnum("button.variant", object["variant"], GenUiButtonVariant.self)
            let disabled = try optionalBool("button.disabled", object["disabled"])
            return .button(id: id, label: try safeText("button.label", object["label"]), intentId: intentId,
                           variant: variant, disabled: disabled)
        case "text_input":
            let placeholder = try optionalSafeText("text_input.placeholder", object["placeholder"])
            let multiline = try optionalBool("text_input.multiline", object["multiline"])
            let submitIntentId = try present(object["submitIntentId"]).map { try identifier("text_input.submitIntentId", $0) }
            if let submitIntentId, intents[submitIntentId] == nil {
                throw reject("unknown_intent", "text_input \(id) references unknown intent \(submitIntentId)")
            }
            return .textInput(id: id, label: try safeText("text_input.label", object["label"]),
                              stateKey: try identifier("text_input.stateKey", object["stateKey"]),
                              placeholder: placeholder, multiline: multiline, submitIntentId: submitIntentId)
        case "select":
            return .select(id: id, label: try safeText("select.label", object["label"]),
                           stateKey: try identifier("select.stateKey", object["stateKey"]), options: try selectOptions(object["options"]))
        case "toggle":
            let description = try optionalSafeText("toggle.description", object["description"])
            return .toggle(id: id, label: try safeText("toggle.label", object["label"]),
                           stateKey: try identifier("toggle.stateKey", object["stateKey"]), description: description)
        case "slider":
            guard let min = number(object["min"]), let max = number(object["max"]), min.isFinite, max.isFinite, min < max else {
                throw reject("invalid_slider_range", "slider requires finite min < max")
            }
            var step: Double?
            if let raw = present(object["step"]) {
                guard let parsed = number(raw), parsed.isFinite, parsed > 0 else {
                    throw reject("invalid_slider_step", "slider.step must be finite > 0")
                }
                step = parsed
            }
            let unit = try optionalSafeText("slider.unit", object["unit"])
            return .slider(id: id, label: try safeText("slider.label", object["label"]),
                           stateKey: try identifier("slider.stateKey", object["stateKey"]), min: min, max: max, step: step, unit: unit)
        default: // radio_group
            return .radioGroup(id: id, label: try safeText("radio_group.label", object["label"]),
                               stateKey: try identifier("radio_group.stateKey", object["stateKey"]),
                               options: try selectOptions(object["options"]))
        }
    }
}
