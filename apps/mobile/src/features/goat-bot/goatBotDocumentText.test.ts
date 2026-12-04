import { describe, expect, it } from "vite-plus/test";

import {
  goatBotDocumentOutline,
  goatBotDocumentSummary,
  goatBotTableTsv,
} from "./goatBotDocumentText";

describe("goatBotTableTsv", () => {
  it("writes the header and body rows as tab-separated lines a spreadsheet splits into cells", () => {
    expect(goatBotTableTsv("| Name | Count |\n| --- | ---: |\n| a | 1 |\n| b | 2 |")).toBe(
      "Name\tCount\na\t1\nb\t2",
    );
  });

  it("copies a cell's words as drawn: links, emphasis, code, escaped pipes and line breaks", () => {
    const table = [
      "| Step | Result |",
      "| --- | --- |",
      "| **Read** | [notes](goat-thread://v1/t-1) and `a\\|b` |",
      "| Two<br>lines | x\tspaced  out |",
    ].join("\n");
    expect(goatBotTableTsv(table)).toBe("Step\tResult\nRead\tnotes and a|b\nTwo lines\tx spaced out");
  });

  it("keeps every row as wide as the header, and resolves a link the reply defines elsewhere", () => {
    const table = ["| A | B | C |", "|---|---|---|", "| 1 |", "| 1 | 2 | 3 | 4 |", "", "[x]: https://e.com"];
    expect(goatBotTableTsv(table.join("\n"))).toBe("A\tB\tC\n1\t\t\n1\t2\t3");
    expect(goatBotTableTsv("| L |\n| - |\n| [see][x] |\n\n[x]: https://e.com")).toBe("L\nsee");
  });

  it("copies text the grammar does not read as a table as written", () => {
    expect(goatBotTableTsv("just | words")).toBe("just | words");
  });
});

describe("goatBotDocumentOutline", () => {
  const section = (title: string) =>
    "## " + title + "\n\n" + "This section explains the finding in detail. ".repeat(6) + "\n\n";

  it("treats a long answer with a title and sections as a document, as the web chat does", () => {
    const doc =
      "# Quarterly report\n\n" +
      section("Summary") +
      "| Name | Count |\n| --- | ---: |\n| a | 1 |\n\n" +
      section("Next steps");
    const outline = goatBotDocumentOutline(doc);
    expect(outline).toEqual({ title: "Quarterly report", sections: 2, tables: 1 });
    expect(goatBotDocumentSummary(outline!)).toBe("2 sections · 1 table");
  });

  it("ignores short answers, answers without headings, and headings inside code fences", () => {
    expect(goatBotDocumentOutline("# Hi\n\n## A\n\nshort")).toBeNull();
    expect(goatBotDocumentOutline("plain text ".repeat(200))).toBeNull();
    expect(
      goatBotDocumentOutline("```md\n# not a title\n## nor a section\n```\n" + "text ".repeat(200)),
    ).toBeNull();
    // One section needs a table beside it to read as a document.
    expect(goatBotDocumentOutline(section("Only") + "words ".repeat(100))).toBeNull();
  });

  it("uses the first heading as the title when no single top heading exists", () => {
    const doc = section("**Findings**") + section("[Fixes](https://example.com)") + "Closing. ".repeat(4);
    const outline = goatBotDocumentOutline(doc);
    expect(outline).toEqual({ title: "Findings", sections: 2, tables: 0 });
    expect(goatBotDocumentSummary(outline!)).toBe("2 sections");
  });
});
