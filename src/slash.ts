import type { CommandInfo } from "./api";

/** What follows the slash while a command's name is being typed. */
export const slashQuery = (text: string): string | null =>
  /^\/(\S*)$/.exec(text)?.[1] ?? null;

export const namesOf = (c: CommandInfo): string[] => [c.name, ...c.aliases];

/** Less is better; null when it is not in the name. */
function rank(name: string, query: string): number | null {
  const at = name.indexOf(query);
  if (at < 0) return null;
  if (at === 0) return name === query ? 0 : 1;
  // Plugins put their name first: `superpowers:brainstorming`.
  const words = name.split(/[:_-]/);
  let start = 0;
  for (const word of words) {
    if (start > 0 && name.startsWith(query, start)) return 2;
    start += word.length + 1;
  }
  return 3;
}

/** The commands that fit, the closest first, else in the given order. */
export function findCommands(
  commands: CommandInfo[],
  query: string,
): CommandInfo[] {
  const q = query.toLowerCase();
  return commands
    .flatMap((c) => {
      const ranks = namesOf(c)
        .map((n) => rank(n.toLowerCase(), q))
        .filter((r) => r !== null);
      return ranks.length > 0 ? [{ c, rank: Math.min(...ranks) }] : [];
    })
    .sort((a, b) => a.rank - b.rank)
    .map(({ c }) => c);
}
