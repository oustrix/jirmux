/** The changes of agents on their way, also from a screen closed since. */
const going = new Set<Promise<void>>();
let begun = 0;

/** Remembers a command that changes an agent until it has ended. */
export function agentWrite<T>(answer: Promise<T>): Promise<T> {
  begun++;
  const end: Promise<void> = answer.then(
    () => void going.delete(end),
    () => void going.delete(end),
  );
  going.add(end);
  return answer;
}

/** What `read` answers when no agent was changed while it read. */
export async function afterAgentWrites<T>(read: () => Promise<T>): Promise<T> {
  for (;;) {
    await Promise.all(going);
    const before = begun;
    const answer = await read();
    if (before === begun) return answer;
  }
}
