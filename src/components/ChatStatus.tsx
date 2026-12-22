import type { ContextUse, Limit, Limits } from "../api";
import { level, timeLeft, tokens } from "../chatStatus";

function Meter(p: { name: string; percent: number | null; note?: string }) {
  if (p.percent === null)
    return (
      <span>
        {p.name} {p.note ?? "—"}
      </span>
    );
  return (
    <span>
      {p.name}
      <span className={`meter ${level(p.percent)}`}>
        <i style={{ width: `${Math.min(p.percent, 100)}%` }} />
      </span>
      <b className={level(p.percent)}>{p.percent}%</b> {p.note}
    </span>
  );
}

function LimitMeter({ name, limit }: { name: string; limit?: Limit | null }) {
  const at = limit?.resets_at;
  return (
    <Meter
      name={name}
      percent={limit?.percent ?? null}
      note={limit && at ? timeLeft(at) : undefined}
    />
  );
}

/** How full the chat's context and the account's limits are. */
export default function ChatStatus(p: {
  context: ContextUse | null;
  limits?: Limits;
}) {
  const { tokens: used, window } = p.context ?? { tokens: 0, window: null };
  return (
    <div className="chat-status">
      {window ? (
        <Meter
          name="Context"
          percent={Math.round((used / window) * 100)}
          note={`${tokens(used)} / ${tokens(window)}`}
        />
      ) : (
        <Meter
          name="Context"
          percent={null}
          note={p.context ? tokens(used) : undefined}
        />
      )}
      <span className="grow" />
      <LimitMeter name="5h" limit={p.limits?.five_hour} />
      <LimitMeter name="7d" limit={p.limits?.seven_day} />
    </div>
  );
}
