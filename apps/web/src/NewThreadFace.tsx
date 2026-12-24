// The GOAT bot above the new thread's sentence (DESIGN.md §5.2): the main bot the rail shows, in the shape, colour or picture
// the person gave it, at hero size. It sits in the header place, so it is the page's one moving face before the lists and
// the rail (docs/MOTION.md §2.3); reduced motion, a hidden tab and a page at rest hold it still like every other face.
import { Face } from "./bot-home/Face.tsx";
import { poolMainRows, usePoolMain } from "./bot-home/poolMainBot.ts";
import type { HostClient } from "./host/client.ts";
import { useHostSelector, useOptionalHostClient } from "./host/HostProvider.tsx";
import { botRows } from "./host/cardSelectors.ts";
import { V1BotFaceAt } from "./surfaces.shell.ts";

const FACE_PX = 72;

export function NewThreadFace() {
  const client = useOptionalHostClient();
  return (
    <div aria-hidden="true" data-new-thread-face="" className="mb-5 shrink-0" style={{ width: FACE_PX, height: FACE_PX }}>
      {client ? <MainBotFace client={client} /> : <GoatFace />}
    </div>
  );
}

function MainBotFace({ client }: { readonly client: HostClient }) {
  // The main bot as the rail finds it (app/Workspace.tsx): the Hub's when this machine follows one, else this host's own.
  const pool = usePoolMain(client);
  const main = useHostSelector(
    (s) => (pool === null ? botRows(s.state) : poolMainRows(s.state.cards, pool)).find((row) => row.role === "main") ?? null,
  );
  const settled = useHostSelector((s) => pool !== "waiting" && (pool !== null || s.state.cardsCaughtUp));
  if (main) return <Face bot={main} size={FACE_PX} live />;
  // Until the bots are known the place stays empty, so GOAT never turns into the person's own face in front of them.
  return settled ? <GoatFace /> : null;
}

function GoatFace() {
  return <V1BotFaceAt shape="goat" color="goat" main size={FACE_PX} place="header" state="idle" />;
}
