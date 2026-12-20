package si.goat.mobile.features.notes

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class NoteMarkdownEngineTest {

    @Test
    fun parseAndToggleNoteCheckboxesSkipsCodeFences() {
        val md = """
            # Checklist

            - [ ] First task
            - [x] Second task
            ```md
            - [ ] Inside code block
            ```
            * [X] Third task
        """.trimIndent()

        val boxes = parseNoteCheckboxes(md)
        assertEquals(3, boxes.size)
        assertFalse(boxes[0].checked)
        assertEquals("First task", boxes[0].label)
        assertTrue(boxes[1].checked)
        assertEquals("Second task", boxes[1].label)
        assertTrue(boxes[2].checked)
        assertEquals("Third task", boxes[2].label)

        val toggledFirst = toggleNoteCheckbox(md, boxes[0].offset, boxes)
        assertTrue(toggledFirst.contains("- [x] First task"))
        assertTrue(toggledFirst.contains("- [ ] Inside code block"))

        val toggledSecond = toggleNoteCheckbox(md, boxes[1].offset, boxes)
        assertTrue(toggledSecond.contains("- [ ] Second task"))
    }

    @Test
    fun formattingToolbarCommandsWrapSelectionOrPrefixLine() {
        val bold = applyNoteFormatCommand("hello world", 6, 11, NoteFormatCommand.BOLD)
        assertEquals("hello **world**", bold.text)

        val italic = applyNoteFormatCommand("hello world", 0, 5, NoteFormatCommand.ITALIC)
        assertEquals("*hello* world", italic.text)

        val heading = applyNoteFormatCommand("Title", 5, 5, NoteFormatCommand.HEADING)
        assertEquals("# Title", heading.text)

        val bullet = applyNoteFormatCommand("Item", 0, 0, NoteFormatCommand.BULLET)
        assertEquals("- Item", bullet.text)

        val task = applyNoteFormatCommand("Todo", 4, 4, NoteFormatCommand.TASK)
        assertEquals("- [ ] Todo", task.text)
    }

    @Test
    fun undoRedoHistoryTracksTextSnapshots() {
        val history = NoteUndoHistory("v0")
        assertFalse(history.canUndo)
        assertFalse(history.canRedo)

        history.record("v1")
        history.record("v2")
        assertTrue(history.canUndo)
        assertEquals("v1", history.undo())
        assertTrue(history.canRedo)
        assertEquals("v0", history.undo())
        assertFalse(history.canUndo)
        assertEquals("v1", history.redo())
        history.record("v3")
        assertFalse(history.canRedo)
        assertEquals("v1", history.undo())
    }
}
