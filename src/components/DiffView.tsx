import type { Diff } from "../api";

const KIND: Record<string, string> = { "+": "add", "-": "del", "\\": "note" };

/** The hunks of an edit with the lines' old and new numbers, when known. */
export default function DiffView({ diff }: { diff: Diff }) {
  return (
    <div className="diff">
      {diff.hunks.map((h, i) => {
        let [old, now] = [h.old_start, h.new_start];
        return (
          // biome-ignore lint/suspicious/noArrayIndexKey: hunks never move
          <div className="diff-hunk" key={i}>
            {h.lines.map((line, j) => {
              const mark = line[0] ?? " ";
              const kind = KIND[mark] ?? "same";
              const left = kind === "add" || kind === "note" ? null : old;
              const right = kind === "del" || kind === "note" ? null : now;
              if (left !== null) old = left + 1;
              if (right !== null) now = right + 1;
              return (
                // biome-ignore lint/suspicious/noArrayIndexKey: lines never move
                <div className={`diff-line ${kind}`} key={j}>
                  <span className="diff-num">{left ?? ""}</span>
                  <span className="diff-num">{right ?? ""}</span>
                  <span className="diff-mark">
                    {kind === "note" ? "" : mark}
                  </span>
                  <span className="diff-code">{line.slice(1)}</span>
                </div>
              );
            })}
          </div>
        );
      })}
      {diff.cut && <div className="diff-cut">… diff cut</div>}
    </div>
  );
}
