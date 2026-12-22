import { useEffect, useRef } from "react";
import type { CommandInfo } from "../api";

interface Props {
  id: string;
  commands: CommandInfo[];
  chosen: CommandInfo;
  onPick: (command: CommandInfo) => void;
}

export const optionId = (listId: string, c: CommandInfo) =>
  `${listId}-${c.name}`;

/**
 * Commands to complete, over the composer. The focus stays in the message,
 * which also gets the keys. While it is shown Escape is for it: `ChatsTab`
 * looks for its class.
 */
export default function SlashList({ id, commands, chosen, onPick }: Props) {
  const list = useRef<HTMLDivElement>(null);
  // biome-ignore lint/correctness/useExhaustiveDependencies: another choice has to be seen
  useEffect(() => {
    list.current
      ?.querySelector('[aria-selected="true"]')
      ?.scrollIntoView?.({ block: "nearest" });
  }, [chosen.name]);

  return (
    <div
      className="slash-list"
      role="listbox"
      aria-label="Commands"
      id={id}
      ref={list}
    >
      {commands.map((c) => (
        <button
          key={c.name}
          id={optionId(id, c)}
          type="button"
          role="option"
          tabIndex={-1}
          aria-selected={c === chosen}
          // The focus stays in the message.
          onMouseDown={(e) => e.preventDefault()}
          onClick={() => onPick(c)}
        >
          <span>/{c.name}</span>
          {c.hint && <code>{c.hint}</code>}
          <small>{c.description}</small>
        </button>
      ))}
    </div>
  );
}
