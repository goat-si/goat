package si.goat.mobile.features.richcontent.genui

/**
 * Node-tree validator for all 22 declarative GenUI v1 node types.
 * Mirrors RN `parseNode` (`packages/goat2-client/src/genui/validate.ts:327-646`) and
 * Rust `validate_node` (`crates/goat2-contracts/src/genui/validate.rs:225-570`).
 */

internal class NodeCounter(var count: Int = 0)

private fun parseSelectOptions(raw: GenUiJsonValue?): List<GenUiSelectOption> {
    val items = (raw as? GenUiJsonValue.Arr)?.items
    if (items == null || items.isEmpty() || items.size > MAX_COLLECTION_ITEMS) {
        failValidation("invalid_options", "options must contain 1..=$MAX_COLLECTION_ITEMS items")
    }
    return items.mapIndexed { idx, entry ->
        val obj = (entry as? GenUiJsonValue.Obj)?.entries
            ?: failValidation("invalid_options", "option[$idx] must be an object")
        GenUiSelectOption(
            value = assertSafeText("option[$idx].value", obj["value"]),
            label = assertSafeText("option[$idx].label", obj["label"]),
            description = optionalSafeText("option[$idx].description", obj["description"]),
        )
    }
}

internal fun parseGenUiNode(
    raw: GenUiJsonValue?,
    depth: Int,
    counter: NodeCounter,
    intents: Map<String, GenUiIntent>,
): GenUiNode {
    if (depth > MAX_DEPTH) {
        failValidation("max_depth_exceeded", "node depth exceeds $MAX_DEPTH")
    }
    counter.count += 1
    if (counter.count > MAX_NODES) {
        failValidation("max_nodes_exceeded", "node count exceeds $MAX_NODES")
    }
    val obj = (raw as? GenUiJsonValue.Obj)?.entries
        ?: failValidation("invalid_node", "node must be an object")
    val id = assertIdentifier("node.id", obj["id"])
    val type = (obj["type"] as? GenUiJsonValue.Str)?.value

    fun parseChildren(listRaw: GenUiJsonValue?): List<GenUiNode> {
        val list = (listRaw as? GenUiJsonValue.Arr)?.items
            ?: failValidation("invalid_children", "node $id requires children array")
        return list.map { child -> parseGenUiNode(child, depth + 1, counter, intents) }
    }

    return when (type) {
        "stack" -> GenUiNode.Stack(
            id = id,
            direction = optionalEnum("stack.direction", obj["direction"], GenUiDirection::fromWire),
            gap = optionalEnum("stack.gap", obj["gap"], GenUiSpacing::fromWire),
            align = optionalEnum("stack.align", obj["align"], GenUiAlign::fromWire),
            justify = optionalEnum("stack.justify", obj["justify"], GenUiJustify::fromWire),
            wrap = optionalBool("stack.wrap", obj["wrap"]),
            children = parseChildren(obj["children"]),
        )
        "grid" -> {
            val cols = (obj["columns"] as? GenUiJsonValue.Num)?.exactInt
            if (cols == null || cols < 1L || cols > MAX_GRID_COLUMNS.toLong()) {
                failValidation("invalid_grid_columns", "grid.columns must be integer 1..=$MAX_GRID_COLUMNS")
            }
            GenUiNode.Grid(
                id = id,
                columns = cols.toInt(),
                gap = optionalEnum("grid.gap", obj["gap"], GenUiSpacing::fromWire),
                children = parseChildren(obj["children"]),
            )
        }
        "section" -> GenUiNode.Section(
            id = id,
            title = assertSafeText("section.title", obj["title"]),
            collapsible = optionalBool("section.collapsible", obj["collapsible"]),
            defaultCollapsed = optionalBool("section.defaultCollapsed", obj["defaultCollapsed"]),
            children = parseChildren(obj["children"]),
        )
        "divider" -> GenUiNode.Divider(
            id = id,
            label = optionalSafeText("divider.label", obj["label"]),
        )
        "spacer" -> GenUiNode.Spacer(
            id = id,
            size = optionalEnum("spacer.size", obj["size"], GenUiSpacing::fromWire),
        )
        "tabs" -> {
            val stateKeyRaw = obj["stateKey"]
            val stateKey = if (stateKeyRaw == null || stateKeyRaw is GenUiJsonValue.Null) {
                null
            } else {
                assertIdentifier("tabs.stateKey", stateKeyRaw)
            }
            val tabsArr = (obj["tabs"] as? GenUiJsonValue.Arr)?.items
            if (tabsArr == null || tabsArr.isEmpty() || tabsArr.size > MAX_TABS) {
                failValidation("invalid_tabs", "tabs must contain 1..=$MAX_TABS tab items")
            }
            val tabs = tabsArr.mapIndexed { idx, entry ->
                val tabObj = (entry as? GenUiJsonValue.Obj)?.entries
                    ?: failValidation("invalid_tabs", "tabs[$idx] must be an object")
                GenUiTabItem(
                    id = assertIdentifier("tabs[$idx].id", tabObj["id"]),
                    label = assertSafeText("tabs[$idx].label", tabObj["label"]),
                    children = parseChildren(tabObj["children"]),
                )
            }
            GenUiNode.Tabs(id = id, stateKey = stateKey, tabs = tabs)
        }
        "heading" -> {
            val levelRaw = obj["level"]
            val level: Int? = if (levelRaw == null || levelRaw is GenUiJsonValue.Null) {
                null
            } else {
                val exact = (levelRaw as? GenUiJsonValue.Num)?.exactInt
                if (exact == null || exact < 1L || exact > MAX_HEADING_LEVEL.toLong()) {
                    failValidation("invalid_heading_level", "heading.level must be 1..=$MAX_HEADING_LEVEL")
                }
                exact.toInt()
            }
            GenUiNode.Heading(
                id = id,
                text = assertSafeText("heading.text", obj["text"]),
                level = level,
            )
        }
        "text" -> GenUiNode.Text(
            id = id,
            text = assertSafeText("text.text", obj["text"]),
            style = optionalEnum("text.style", obj["style"], GenUiTextStyle::fromWire),
            tone = optionalEnum("text.tone", obj["tone"], GenUiTone::fromWire),
        )
        "badge" -> GenUiNode.Badge(
            id = id,
            label = assertSafeText("badge.label", obj["label"]),
            tone = optionalEnum("badge.tone", obj["tone"], GenUiTone::fromWire),
        )
        "metric" -> GenUiNode.Metric(
            id = id,
            label = assertSafeText("metric.label", obj["label"]),
            value = assertSafeText("metric.value", obj["value"]),
            delta = optionalSafeText("metric.delta", obj["delta"]),
            unit = optionalSafeText("metric.unit", obj["unit"]),
        )
        "key_value" -> {
            val itemsArr = (obj["items"] as? GenUiJsonValue.Arr)?.items
            if (itemsArr == null || itemsArr.size > MAX_COLLECTION_ITEMS) {
                failValidation("collection_too_large", "key_value.items exceeds limit")
            }
            val items = itemsArr.mapIndexed { idx, entry ->
                val itemObj = (entry as? GenUiJsonValue.Obj)?.entries
                    ?: failValidation("invalid_node", "key_value.items[$idx] must be an object")
                GenUiKeyValueItem(
                    key = assertSafeText("key_value.items[$idx].key", itemObj["key"]),
                    value = assertSafeText("key_value.items[$idx].value", itemObj["value"]),
                    mono = optionalBool("key_value.items[$idx].mono", itemObj["mono"]),
                )
            }
            GenUiNode.KeyValue(id = id, items = items)
        }
        "table" -> {
            val colsArr = (obj["columns"] as? GenUiJsonValue.Arr)?.items
            val rowsArr = (obj["rows"] as? GenUiJsonValue.Arr)?.items
            if (colsArr == null || colsArr.isEmpty() || colsArr.size > MAX_TABLE_COLUMNS) {
                failValidation("invalid_table_columns", "table.columns must contain 1..=$MAX_TABLE_COLUMNS entries")
            }
            if (rowsArr == null || rowsArr.size > MAX_COLLECTION_ITEMS) {
                failValidation("collection_too_large", "table.rows exceeds limit")
            }
            val columns = colsArr.mapIndexed { idx, col ->
                val colObj = (col as? GenUiJsonValue.Obj)?.entries
                    ?: failValidation("invalid_table_columns", "table.columns[$idx] must be an object")
                GenUiTableColumn(
                    key = assertIdentifier("table.columns[$idx].key", colObj["key"]),
                    label = assertSafeText("table.columns[$idx].label", colObj["label"]),
                    align = optionalEnum("table.columns[$idx].align", colObj["align"], GenUiAlign::fromWire),
                    numeric = optionalBool("table.columns[$idx].numeric", colObj["numeric"]),
                )
            }
            val rows = rowsArr.mapIndexed { rIdx, rowVal ->
                val rowItems = (rowVal as? GenUiJsonValue.Arr)?.items
                if (rowItems == null || rowItems.size > columns.size) {
                    failValidation("invalid_table_row", "table.rows[$rIdx] invalid length")
                }
                rowItems.mapIndexed { cIdx, cell -> assertSafeText("table.rows[$rIdx][$cIdx]", cell) }
            }
            GenUiNode.Table(
                id = id,
                columns = columns,
                rows = rows,
                caption = optionalSafeText("table.caption", obj["caption"]),
            )
        }
        "code" -> {
            val langRaw = obj["language"]
            val language = if (langRaw == null || langRaw is GenUiJsonValue.Null) {
                null
            } else {
                assertIdentifier("code.language", langRaw)
            }
            GenUiNode.Code(
                id = id,
                code = assertSafeText("code.code", obj["code"]),
                language = language,
                copyable = optionalBool("code.copyable", obj["copyable"]),
            )
        }
        "progress" -> {
            val valueNum = (obj["value"] as? GenUiJsonValue.Num)?.value
            if (valueNum == null || !valueNum.isFinite() || valueNum < 0.0) {
                failValidation("invalid_progress", "progress.value must be finite >= 0")
            }
            val maxRaw = obj["max"]
            val max: Double? = if (maxRaw == null || maxRaw is GenUiJsonValue.Null) {
                null
            } else {
                val maxNum = (maxRaw as? GenUiJsonValue.Num)?.value
                if (maxNum == null || !maxNum.isFinite() || maxNum <= 0.0) {
                    failValidation("invalid_progress", "progress.max must be finite > 0")
                }
                maxNum
            }
            GenUiNode.Progress(
                id = id,
                value = valueNum,
                max = max,
                label = optionalSafeText("progress.label", obj["label"]),
            )
        }
        "callout" -> GenUiNode.Callout(
            id = id,
            title = optionalSafeText("callout.title", obj["title"]),
            body = assertSafeText("callout.body", obj["body"]),
            tone = optionalEnum("callout.tone", obj["tone"], GenUiTone::fromWire),
        )
        "list" -> {
            val itemsArr = (obj["items"] as? GenUiJsonValue.Arr)?.items
            if (itemsArr == null || itemsArr.size > MAX_COLLECTION_ITEMS) {
                failValidation("collection_too_large", "list.items exceeds limit")
            }
            val items = itemsArr.mapIndexed { idx, entry ->
                val itemObj = (entry as? GenUiJsonValue.Obj)?.entries
                    ?: failValidation("invalid_node", "list.items[$idx] must be an object")
                GenUiListItem(
                    text = assertSafeText("list.items[$idx].text", itemObj["text"]),
                    checked = optionalBool("list.items[$idx].checked", itemObj["checked"]),
                )
            }
            GenUiNode.ListNode(
                id = id,
                style = optionalEnum("list.style", obj["style"], GenUiListStyle::fromWire),
                items = items,
            )
        }
        "button" -> {
            val intentId = assertIdentifier("button.intentId", obj["intentId"])
            if (!intents.containsKey(intentId)) {
                failValidation("unknown_intent", "button $id references unknown intent $intentId")
            }
            GenUiNode.Button(
                id = id,
                label = assertSafeText("button.label", obj["label"]),
                intentId = intentId,
                variant = optionalEnum("button.variant", obj["variant"], GenUiButtonVariant::fromWire),
                disabled = optionalBool("button.disabled", obj["disabled"]),
            )
        }
        "text_input" -> {
            val submitRaw = obj["submitIntentId"]
            val submitIntentId = if (submitRaw == null || submitRaw is GenUiJsonValue.Null) {
                null
            } else {
                assertIdentifier("text_input.submitIntentId", submitRaw)
            }
            if (submitIntentId != null && !intents.containsKey(submitIntentId)) {
                failValidation("unknown_intent", "text_input $id references unknown intent $submitIntentId")
            }
            GenUiNode.TextInput(
                id = id,
                label = assertSafeText("text_input.label", obj["label"]),
                stateKey = assertIdentifier("text_input.stateKey", obj["stateKey"]),
                placeholder = optionalSafeText("text_input.placeholder", obj["placeholder"]),
                multiline = optionalBool("text_input.multiline", obj["multiline"]),
                submitIntentId = submitIntentId,
            )
        }
        "select" -> GenUiNode.Select(
            id = id,
            label = assertSafeText("select.label", obj["label"]),
            stateKey = assertIdentifier("select.stateKey", obj["stateKey"]),
            options = parseSelectOptions(obj["options"]),
        )
        "toggle" -> GenUiNode.Toggle(
            id = id,
            label = assertSafeText("toggle.label", obj["label"]),
            stateKey = assertIdentifier("toggle.stateKey", obj["stateKey"]),
            description = optionalSafeText("toggle.description", obj["description"]),
        )
        "slider" -> {
            val min = (obj["min"] as? GenUiJsonValue.Num)?.value
            val max = (obj["max"] as? GenUiJsonValue.Num)?.value
            if (min == null || max == null || !min.isFinite() || !max.isFinite() || min >= max) {
                failValidation("invalid_slider_range", "slider requires finite min < max")
            }
            val stepRaw = obj["step"]
            val step: Double? = if (stepRaw == null || stepRaw is GenUiJsonValue.Null) {
                null
            } else {
                val stepNum = (stepRaw as? GenUiJsonValue.Num)?.value
                if (stepNum == null || !stepNum.isFinite() || stepNum <= 0.0) {
                    failValidation("invalid_slider_step", "slider.step must be finite > 0")
                }
                stepNum
            }
            GenUiNode.Slider(
                id = id,
                label = assertSafeText("slider.label", obj["label"]),
                stateKey = assertIdentifier("slider.stateKey", obj["stateKey"]),
                min = min,
                max = max,
                step = step,
                unit = optionalSafeText("slider.unit", obj["unit"]),
            )
        }
        "radio_group" -> GenUiNode.RadioGroup(
            id = id,
            label = assertSafeText("radio_group.label", obj["label"]),
            stateKey = assertIdentifier("radio_group.stateKey", obj["stateKey"]),
            options = parseSelectOptions(obj["options"]),
        )
        else -> failValidation("unknown_node_type", "unsupported node type: $type")
    }
}
