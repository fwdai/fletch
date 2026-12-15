/** A ticket's brief: why the item is on the board and what has to be true for
 *  it to be done, in the board's own markup (`.rm-why`, `.rm-accept`). Shared
 *  by the chip's hover card, which passes a shortened checklist, and the work
 *  page's Acceptance line, which passes all of it and leaves the why to the
 *  page's title. */
export function TicketBrief({ why, accept }: { why?: string; accept: readonly string[] }) {
  return (
    <>
      {why && <p className="rm-why text-sm">{why}</p>}
      {accept.length > 0 && (
        <ul className="rm-accept text-sm">
          {accept.map((a) => (
            <li key={a}>{a}</li>
          ))}
        </ul>
      )}
    </>
  );
}
