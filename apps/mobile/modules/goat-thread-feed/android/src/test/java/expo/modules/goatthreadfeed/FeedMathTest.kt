package expo.modules.goatthreadfeed

import org.junit.Assert.assertEquals
import org.junit.Test

class FeedMathTest {
  private fun math(text: String) = FeedMarkdown.inline(text).filter { it.kind.name == "MATH" }.map { it.text }

  @Test fun closedRunsKeepAuthoredSource() {
    val cases = listOf(
      "\$12\\mu\$", "\$1 - p_{\\text{peer}}\$", "\$48 \\times 0.25 = \\mathbf{12\\text{건}}\$",
      "\$25 \\to 0\\text{–}5\$", "\$1/B\$", "\$B \\approx 3\$", "\\(x_i\\)", "\\[x^2\\]",
      "\$\$\\lambda_{\\text{board}} = \\frac{12 + 5 + 5}{3} \\approx \\mathbf{7.3\\text{턴 / 10분}} \\quad (\\text{PR 담당 라우팅 + 팬아웃 시 } \\frac{12 + 1 + 1}{3} \\approx \\mathbf{4.7\\text{턴 / 10분}})\$\$",
    )
    for (source in cases) {
      for (i in 0 until source.length) assertEquals(emptyList<String>(), math(source.take(i)))
      assertEquals(listOf(source), math(source))
    }
    assertEquals(cases, math(cases.joinToString(" ")))
  }

  @Test fun literalsCannotStealAFollowingFormula() {
    for (literal in listOf("\$5 ~ \$10", "\$loop \$cxc-loop \$goat:release \$HOME", "\\\$x\\\$", "`\$12\\mu\$`", "\$5-\$10", "\$HOME/\$PATH", "\$5 `code`")) {
      assertEquals(emptyList<String>(), math(literal))
      assertEquals(listOf("\$1/B\$"), math("$literal \$1/B\$"))
    }
    assertEquals(emptyList<String>(), math("\$x `b\$ c` d\$"))
    assertEquals(1, FeedMarkdown.parse("```tex\n\$x\$\n```").filterIsInstance<MarkdownBlock.Code>().size)
  }
}
