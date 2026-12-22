import type { CommandInfo } from "./api";

/** What follows the slash while a command's name is being typed. */
export const slashQuery = (text: string): string | null =>
  /^\/(\S*)$/.exec(text)?.[1] ?? null;

export const namesOf = (c: CommandInfo): string[] => [c.name, ...c.aliases];

/** Less is better; `Infinity` when it is not in the name. */
function rank(name: string, query: string): number {
  if (name === query) return 0;
  if (name.startsWith(query)) return 1;
  // Plugins put their name first: `superpowers:brainstorming`.
  if ([":", "_", "-"].some((s) => name.includes(s + query))) return 2;
  return name.includes(query) ? 3 : Infinity;
}

/** The commands that fit, the closest first, else in the given order. */
export function findCommands(
  commands: CommandInfo[],
  query: string,
): CommandInfo[] {
  const q = query.toLowerCase();
  return commands
    .map((c) => ({
      c,
      rank: Math.min(...namesOf(c).map((n) => rank(n.toLowerCase(), q))),
    }))
    .filter((f) => f.rank < Infinity)
    .sort((a, b) => a.rank - b.rank)
    .map(({ c }) => c);
}
