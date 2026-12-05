import { describe, expect, it } from "vite-plus/test";

import { goatBotTableTsv } from "./goatBotDocumentText";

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
