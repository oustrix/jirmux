/** What was said put into `text` in place of `from`–`to`, apart from the words
 * around it, and where the caret goes. */
export function insertSaid(
  text: string,
  from: number,
  to: number,
  said: string,
): { text: string; caret: number } {
  const before = text.slice(0, from);
  const after = text.slice(to);
  const left = before === "" || /[\s([{«"'`/]$/.test(before) ? "" : " ";
  const right = after === "" || /^[\s)\]}»"'`.,:;!?]/.test(after) ? "" : " ";
  const start = before + left + said;
  return { text: start + right + after, caret: start.length };
}

/** "1:05" */
export const minutes = (seconds: number) =>
  `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, "0")}`;
