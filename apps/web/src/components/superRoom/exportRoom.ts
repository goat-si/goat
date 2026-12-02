import type { SuperRoomView } from "@goat/contracts";
import { downloadPlanAsTextFile } from "../../proposedPlan";
import { roomAddresses } from "./roomAddresses";

export async function roomMarkdown(
  title: string,
  user: string,
  read: (before?: number) => Promise<SuperRoomView>,
) {
  const pages: string[] = [];
  let before: number | undefined;
  for (;;) {
    const page = await read(before);
    const first = page.messages[0];
    if (!first) break;
    if (before !== undefined && first.seq >= before) throw new Error("Invalid room history cursor");
    const addresses = roomAddresses(page.providers, page.members);
    pages.push(
      page.messages
        .map((m) => {
          const name = m.author ? addresses.name(m.author) : user;
          const timestamp = m.postedAt ?? m.activityAt;
          return "## " + name + (timestamp ? " · " + timestamp : "") + "\n\n" + m.text;
        })
        .join("\n\n"),
    );
    before = first.seq;
    if (page.messages.length < 50) break;
  }
  return ["# " + title, ...pages.reverse()].join("\n\n") + "\n";
}

export function downloadRoom(title: string, markdown: string) {
  const filename =
    Array.from(title.replace(/[<>:"/\\|?*\p{Cc}]/gu, "-"))
      .slice(0, 60)
      .join("")
      .trim() || "group";
  downloadPlanAsTextFile(filename + ".md", markdown);
}
