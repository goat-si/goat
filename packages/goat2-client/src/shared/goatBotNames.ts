// One formatter makes every generated name; recognising one asks the same formatter.
const BASE = "New bot";
const generatedName = (number: number) => (number === 1 ? BASE : `${BASE} ${number}`);

/** "New bot", or "New bot 2", "New bot 3"… the first no member uses, hidden and deleted included. */
export function generatedBotName(members: ReadonlyArray<{ readonly name: string }>): string {
  const used = new Set(members.map((member) => member.name));
  for (let number = 1; ; number += 1) {
    const name = generatedName(number);
    if (!used.has(name)) return name;
  }
}

export { GOAT_BOT_TEMPLATES, goatBotTemplate } from "./goatBotTemplates.ts";
