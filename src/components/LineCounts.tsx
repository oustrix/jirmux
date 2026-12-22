/** " +3 −1"; zero and unknown are left out, with their space. */
export default function LineCounts({
  added,
  removed,
}: {
  added: number | null;
  removed: number | null;
}) {
  return (
    <span className="line-counts">
      {!!added && <span className="lines-added"> +{added}</span>}
      {!!removed && <span className="lines-removed"> −{removed}</span>}
    </span>
  );
}
