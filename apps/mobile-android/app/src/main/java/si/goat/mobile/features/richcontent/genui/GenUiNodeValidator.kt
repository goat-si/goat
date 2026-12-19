package si.goat.mobile.features.richcontent.genui

/**
 * Node-tree validator for all 22 declarative GenUI v1 node types.
 * Mirrors Rust `validate_node` (`crates/goat2-contracts/src/genui/validate.rs:225-570`) and
 * `GenUiNode` (`crates/goat2-contracts/src/genui/mod.rs:203-422`).
 */

internal class NodeCounter(var count: Int = 0)

private fun parseSelectOptions(raw: GenUiJsonValue?): List<GenUiSelectOption> {
    val items = (raw as? GenUiJsonValue.Arr)?.items
    if (items == null || items.isEmpty() || items.size > MAX_COLLECTION_ITEMS) {
        failValidation("invalid_options", "options must contain 1..=$MAX_COLLECTION_ITEMS items")
    }
    return items.mapIndexed { idx, entry ->
        val obj = (entry as? GenUiJsonValue.Obj)
            ?: failValidation("invalid_options", "option[$idx] must be an object")
        GenUiSelectOption(
            value = assertSafeText("option[$idx].value", obj.field("value")),
            label = assertSafeText("option[$idx].label", obj.field("label")),
            description = optionalSafeText("option[$idx].description", obj.field("description")),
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
    val obj = (raw as? GenUiJsonValue.Obj)
        ?: failValidation("invalid_node", "node must be an object")
    val id = assertIdentifier("node.id", obj.field("id"))
    val type = readJsonString(obj.field("type"))

    fun parseChildren(listRaw: GenUiJsonValue?): List<GenUiNode> {
        val list = (listRaw as? GenUiJsonValue.Arr)?.items
            ?: failValidation("invalid_children", "node $id requires children array")
        return list.map { child -> parseGenUiNode(child, depth + 1, counter, intents) }
    }

    return when (type) {
        "stack" -> GenUiNode.Stack(
            id = id,
            direction = optionalEnum("stack.direction", obj.field("direction"), GenUiDirection::fromWire),
            gap = optionalEnum("stack.gap", obj.field("gap"), GenUiSpacing::fromWire),
            align = optionalEnum("stack.align", obj.field("align"), GenUiAlign::fromWire),
            justify = optionalEnum("stack.justify", obj.field("justify"), GenUiJustify::fromWire),
            wrap = optionalBool("stack.wrap", obj.field("wrap")),
            children = parseChildren(obj.field("children")),
        )
        "grid" -> {
            // Contract rule (mod.rs:225): grid.columns is u8, rejecting float syntax (1.0, 2e0).
            val cols = readExactInt("grid.columns", obj.field("columns"))
            if (cols == null || cols < 1L || cols > MAX_GRID_COLUMNS.toLong()) {
                failValidation("invalid_grid_columns", "grid.columns must be integer 1..=$MAX_GRID_COLUMNS")
            }
            GenUiNode.Grid(
                id = id,
                columns = cols.toInt(),
                gap = optionalEnum("grid.gap", obj.field("gap"), GenUiSpacing::fromWire),
                children = parseChildren(obj.field("children")),
            )
        }
        "section" -> GenUiNode.Section(
            id = id,
            title = assertSafeText("section.title", obj.field("title")),
            collapsible = optionalBool("section.collapsible", obj.field("collapsible")),
            defaultCollapsed = optionalBool("section.defaultCollapsed", obj.field("defaultCollapsed")),
            children = parseChildren(obj.field("children")),
        )
        "divider" -> GenUiNode.Divider(
            id = id,
            label = optionalSafeText("divider.label", obj.field("label")),
        )
        "spacer" -> GenUiNode.Spacer(
            id = id,
            size = optionalEnum("spacer.size", obj.field("size"), GenUiSpacing::fromWire),
        )
        "tabs" -> {
            val stateKeyRaw = obj.field("stateKey")
            val stateKey = if (stateKeyRaw == null || stateKeyRaw is GenUiJsonValue.Null) {
                null
            } else {
                assertIdentifier("tabs.stateKey", stateKeyRaw)
            }
            val tabsArr = (obj.field("tabs") as? GenUiJsonValue.Arr)?.items
            if (tabsArr == null || tabsArr.isEmpty() || tabsArr.size > MAX_TABS) {
                failValidation("invalid_tabs", "tabs must contain 1..=$MAX_TABS tab items")
            }
            val tabs = tabsArr.mapIndexed { idx, entry ->
                val tabObj = (entry as? GenUiJsonValue.Obj)
                    ?: failValidation("invalid_tabs", "tabs[$idx] must be an object")
                GenUiTabItem(
                    id = assertIdentifier("tabs[$idx].id", tabObj.field("id")),
                    label = assertSafeText("tabs[$idx].label", tabObj.field("label")),
                    children = parseChildren(tabObj.field("children")),
                )
            }
            GenUiNode.Tabs(id = id, stateKey = stateKey, tabs = tabs)
        }
        "heading" -> {
            val levelRaw = obj.field("level")
            val level: Int? = if (levelRaw == null || levelRaw is GenUiJsonValue.Null) {
                null
            } else {
                // Contract rule (mod.rs:271): heading.level is Option<u8>, rejecting float syntax (1.0, 2e0).
                val exact = readExactInt("heading.level", levelRaw)
                if (exact == null || exact < 1L || exact > MAX_HEADING_LEVEL.toLong()) {
                    failValidation("invalid_heading_level", "heading.level must be 1..=$MAX_HEADING_LEVEL")
                }
                exact.toInt()
            }
            GenUiNode.Heading(
                id = id,
                text = assertSafeText("heading.text", obj.field("text")),
                level = level,
            )
        }
        "text" -> GenUiNode.Text(
            id = id,
            text = assertSafeText("text.text", obj.field("text")),
            style = optionalEnum("text.style", obj.field("style"), GenUiTextStyle::fromWire),
            tone = optionalEnum("text.tone", obj.field("tone"), GenUiTone::fromWire),
        )
        "badge" -> GenUiNode.Badge(
            id = id,
            label = assertSafeText("badge.label", obj.field("label")),
            tone = optionalEnum("badge.tone", obj.field("tone"), GenUiTone::fromWire),
        )
        "metric" -> GenUiNode.Metric(
            id = id,
            label = assertSafeText("metric.label", obj.field("label")),
            value = assertSafeText("metric.value", obj.field("value")),
            delta = optionalSafeText("metric.delta", obj.field("delta")),
            unit = optionalSafeText("metric.unit", obj.field("unit")),
        )
        "key_value" -> {
            val itemsArr = (obj.field("items") as? GenUiJsonValue.Arr)?.items
            if (itemsArr == null || itemsArr.size > MAX_COLLECTION_ITEMS) {
                failValidation("collection_too_large", "key_value.items exceeds limit")
            }
            val items = itemsArr.mapIndexed { idx, entry ->
                val itemObj = (entry as? GenUiJsonValue.Obj)
                    ?: failValidation("invalid_node", "key_value.items[$idx] must be an object")
                GenUiKeyValueItem(
                    key = assertSafeText("key_value.items[$idx].key", itemObj.field("key")),
                    value = assertSafeText("key_value.items[$idx].value", itemObj.field("value")),
                    mono = optionalBool("key_value.items[$idx].mono", itemObj.field("mono")),
                )
            }
            GenUiNode.KeyValue(id = id, items = items)
        }
        "table" -> {
            val colsArr = (obj.field("columns") as? GenUiJsonValue.Arr)?.items
            val rowsArr = (obj.field("rows") as? GenUiJsonValue.Arr)?.items
            if (colsArr == null || colsArr.isEmpty() || colsArr.size > MAX_TABLE_COLUMNS) {
                failValidation("invalid_table_columns", "table.columns must contain 1..=$MAX_TABLE_COLUMNS entries")
            }
            if (rowsArr == null || rowsArr.size > MAX_COLLECTION_ITEMS) {
                failValidation("collection_too_large", "table.rows exceeds limit")
            }
            val columns = colsArr.mapIndexed { idx, col ->
                val colObj = (col as? GenUiJsonValue.Obj)
                    ?: failValidation("invalid_table_columns", "table.columns[$idx] must be an object")
                GenUiTableColumn(
                    key = assertIdentifier("table.columns[$idx].key", colObj.field("key")),
                    label = assertSafeText("table.columns[$idx].label", colObj.field("label")),
                    align = optionalEnum("table.columns[$idx].align", colObj.field("align"), GenUiAlign::fromWire),
                    numeric = optionalBool("table.columns[$idx].numeric", colObj.field("numeric")),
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
                caption = optionalSafeText("table.caption", obj.field("caption")),
            )
        }
        "code" -> {
            val langRaw = obj.field("language")
            val language = if (langRaw == null || langRaw is GenUiJsonValue.Null) {
                null
            } else {
                assertIdentifier("code.language", langRaw)
            }
            GenUiNode.Code(
                id = id,
                code = assertSafeText("code.code", obj.field("code")),
                language = language,
                copyable = optionalBool("code.copyable", obj.field("copyable")),
            )
        }
        "progress" -> {
            val valueNum = readFiniteDouble("progress.value", obj.field("value"))
            if (valueNum == null || valueNum < 0.0) {
                failValidation("invalid_progress", "progress.value must be finite >= 0")
            }
            val maxRaw = obj.field("max")
            val max: Double? = if (maxRaw == null || maxRaw is GenUiJsonValue.Null) {
                null
            } else {
                val maxNum = readFiniteDouble("progress.max", maxRaw)
                if (maxNum == null || maxNum <= 0.0) {
                    failValidation("invalid_progress", "progress.max must be finite > 0")
                }
                maxNum
            }
            GenUiNode.Progress(
                id = id,
                value = valueNum,
                max = max,
                label = optionalSafeText("progress.label", obj.field("label")),
            )
        }
        "callout" -> GenUiNode.Callout(
            id = id,
            title = optionalSafeText("callout.title", obj.field("title")),
            body = assertSafeText("callout.body", obj.field("body")),
            tone = optionalEnum("callout.tone", obj.field("tone"), GenUiTone::fromWire),
        )
        "list" -> {
            val itemsArr = (obj.field("items") as? GenUiJsonValue.Arr)?.items
            if (itemsArr == null || itemsArr.size > MAX_COLLECTION_ITEMS) {
                failValidation("collection_too_large", "list.items exceeds limit")
            }
            val items = itemsArr.mapIndexed { idx, entry ->
                val itemObj = (entry as? GenUiJsonValue.Obj)
                    ?: failValidation("invalid_node", "list.items[$idx] must be an object")
                GenUiListItem(
                    text = assertSafeText("list.items[$idx].text", itemObj.field("text")),
                    checked = optionalBool("list.items[$idx].checked", itemObj.field("checked")),
                )
            }
            GenUiNode.ListNode(
                id = id,
                style = optionalEnum("list.style", obj.field("style"), GenUiListStyle::fromWire),
                items = items,
            )
        }
        "button" -> {
            val intentId = assertIdentifier("button.intentId", obj.field("intentId"))
            if (!intents.containsKey(intentId)) {
                failValidation("unknown_intent", "button $id references unknown intent $intentId")
            }
            GenUiNode.Button(
                id = id,
                label = assertSafeText("button.label", obj.field("label")),
                intentId = intentId,
                variant = optionalEnum("button.variant", obj.field("variant"), GenUiButtonVariant::fromWire),
                disabled = optionalBool("button.disabled", obj.field("disabled")),
            )
        }
        "text_input" -> {
            val submitRaw = obj.field("submitIntentId")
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
                label = assertSafeText("text_input.label", obj.field("label")),
                stateKey = assertIdentifier("text_input.stateKey", obj.field("stateKey")),
                placeholder = optionalSafeText("text_input.placeholder", obj.field("placeholder")),
                multiline = optionalBool("text_input.multiline", obj.field("multiline")),
                submitIntentId = submitIntentId,
            )
        }
        "select" -> GenUiNode.Select(
            id = id,
            label = assertSafeText("select.label", obj.field("label")),
            stateKey = assertIdentifier("select.stateKey", obj.field("stateKey")),
            options = parseSelectOptions(obj.field("options")),
        )
        "toggle" -> GenUiNode.Toggle(
            id = id,
            label = assertSafeText("toggle.label", obj.field("label")),
            stateKey = assertIdentifier("toggle.stateKey", obj.field("stateKey")),
            description = optionalSafeText("toggle.description", obj.field("description")),
        )
        "slider" -> {
            val min = readFiniteDouble("slider.min", obj.field("min"))
            val max = readFiniteDouble("slider.max", obj.field("max"))
            if (min == null || max == null || min >= max) {
                failValidation("invalid_slider_range", "slider requires finite min < max")
            }
            val stepRaw = obj.field("step")
            val step: Double? = if (stepRaw == null || stepRaw is GenUiJsonValue.Null) {
                null
            } else {
                val stepNum = readFiniteDouble("slider.step", stepRaw)
                if (stepNum == null || stepNum <= 0.0) {
                    failValidation("invalid_slider_step", "slider.step must be finite > 0")
                }
                stepNum
            }
            GenUiNode.Slider(
                id = id,
                label = assertSafeText("slider.label", obj.field("label")),
                stateKey = assertIdentifier("slider.stateKey", obj.field("stateKey")),
                min = min,
                max = max,
                step = step,
                unit = optionalSafeText("slider.unit", obj.field("unit")),
            )
        }
        "radio_group" -> GenUiNode.RadioGroup(
            id = id,
            label = assertSafeText("radio_group.label", obj.field("label")),
            stateKey = assertIdentifier("radio_group.stateKey", obj.field("stateKey")),
            options = parseSelectOptions(obj.field("options")),
        )
        else -> failValidation("unknown_node_type", "unsupported node type: $type")
    }
}
