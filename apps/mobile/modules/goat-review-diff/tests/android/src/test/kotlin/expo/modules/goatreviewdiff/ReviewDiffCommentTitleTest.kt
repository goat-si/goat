package expo.modules.goatreviewdiff

import org.junit.Assert.assertEquals
import org.junit.Test

/** Comment cards show the section title JS sends, like the JS comment card; English is only a fallback. */
class ReviewDiffCommentTitleTest {
  private fun commentRow(sectionTitle: String, rangeLabel: String) = DiffRow(
    kind = "comment", id = "c1", fileId = "f1", filePath = "a.kt", previousPath = null,
    changeType = "modified", additions = 0, deletions = 0, text = "", content = "",
    change = "context", oldLineNumber = null, newLineNumber = null,
    wordDiffRanges = emptyList(), commentText = "Check bounds", commentRangeLabel = rangeLabel,
    commentSectionTitle = sectionTitle,
  )

  @Test
  fun usesSectionTitleFromJs() {
    assertEquals("작업 트리 · L3 to L5", commentRow("작업 트리", "L3 to L5").commentTitle)
    assertEquals("Working tree", commentRow("Working tree", "").commentTitle)
  }

  @Test
  fun fallsBackToEnglishWhenJsSendsNoSectionTitle() {
    assertEquals("Comment on +1", commentRow("", "+1").commentTitle)
    assertEquals("Comment on +1", commentRow("  ", "+1").commentTitle)
    assertEquals("Comment on line", commentRow("", "").commentTitle)
  }
}
