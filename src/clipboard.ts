/** Puts a text on the clipboard in two forms: an editor takes the one it knows. */
export async function copyRich(text: string, html: string): Promise<void> {
  const blob = (type: string, data: string) => new Blob([data], { type });
  await navigator.clipboard.write([
    new ClipboardItem({
      "text/plain": blob("text/plain", text),
      "text/html": blob("text/html", html),
    }),
  ]);
}
