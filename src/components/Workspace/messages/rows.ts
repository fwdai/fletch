// The transcript as the user reads it, derived from the flat item list: every
// run of steps (tool calls, thinking) becomes one row, a `StepRun`, whose header
// says what the run did, and everything else is a row of its own, on the page.
//
// `isStep` is the rule for runs, the same in every turn, live or settled. What
// the agent says and the sub-agents it starts are never collapsed into a run,
// wherever they sit in a turn: a turn can end on a tool call, and a scheduled
// wake-up can add to it long after.
//
// One level up, a finished turn can fold (`TurnFold`): the agent's work between
// the prompt and its closing words — runs and the prose between them — behind
// one line, the rows themselves unchanged inside. What `isStep` keeps out of a
// run, a question for the user or a sub-agent, stays out of a fold too.
//
// Pure. Rows refer to items by index into the list, so the per-index
// bookkeeping (live turn, turn ids, footers) carries over unchanged. A run's
// key, though, follows its items (`itemIdentity`): it is named by the first
// tool call in it, so the log can be rebuilt at turn end or grow a page of
// older history at the top (the phone's "Load older messages") without a run's
// disclosure state moving to a different run. A fold is named the same way.

import { APP_ACTION_PREFIX } from "@/delegation";
import { itemIdentity, type ViewItem } from "./pair";
import { isStep } from "./steps";

/** A run of consecutive steps, rendered as one collapsible row. */
export interface StepRun {
  key: string;
  /** Index of the run's first item. */
  start: number;
  items: ViewItem[];
}

/** A finished turn's work, rendered as one collapsible row that opens to the
 *  rows it stands in for. */
export interface TurnFold {
  key: string;
  /** Index of the fold's first item. */
  start: number;
  items: ViewItem[];
  /** The rows the work reads as unfolded: messages and runs of steps. */
  rows: Row[];
}

export type Row =
  | { kind: "item"; index: number }
  | { kind: "steps"; run: StepRun }
  | { kind: "fold"; fold: TurnFold };

/** Runs and folds by key from the previous pass, reused while their items are
 *  unchanged so memoized rows skip re-rendering during streaming (the same
 *  idea as pair.ts's PairCache, one level up). */
export interface RowCache {
  runs: Map<string, StepRun>;
  folds: Map<string, TurnFold>;
}

export const newRowCache = (): RowCache => ({ runs: new Map(), folds: new Map() });

export interface TranscriptRowsModel {
  rows: Row[];
  /** Key of the run the transcript ends on — a mid-turn follow-up bubble
   *  below it aside — which is the one the agent is on while the turn is
   *  live. Null when it ends on something else. */
  tailRunKey: string | null;
}

/** Whether the log ends on a step — a follow-up bubble queued below it aside
 *  — so a run's own live line is on the page and no second "working"
 *  indicator is needed under it. */
export function endsInSteps(items: ViewItem[]): boolean {
  for (let i = items.length - 1; i >= 0; i -= 1) {
    if (items[i].kind === "queued_message") continue;
    return isStep(items[i]);
  }
  return false;
}

/** A prompt the user wrote. An app action (`[app-action] …`, the chip a git
 *  button sends) is a message too, but not a turn of its own in the user's
 *  eyes: it continues the turn it was clicked in. */
export function isPrompt(item: ViewItem): item is Extract<ViewItem, { kind: "user_message" }> {
  return item.kind === "user_message" && !item.text.startsWith(APP_ACTION_PREFIX);
}

/** A turn as the user counts them: `[head, end)` from a prompt they wrote up
 *  to the next, app actions and their replies inside it. One model for every
 *  per-turn derivation — the footer that closes a turn and the navigable
 *  turns — so none of them can place a turn's end somewhere another doesn't. */
export interface TurnSpan {
  head: number;
  end: number;
}

export function turnSpans(items: ViewItem[]): TurnSpan[] {
  const spans: TurnSpan[] = [];
  items.forEach((it, i) => {
    if (!isPrompt(it)) return;
    if (spans.length > 0) spans[spans.length - 1].end = i;
    spans.push({ head: i, end: items.length });
  });
  return spans;
}

/** Index where the latest turn begins: its prompt, or 0 before any. Only rows
 *  at or after it may show a live spinner, so a dangling call from an
 *  interrupted earlier turn can't light up when a later turn goes busy. */
export function openTurnStart(items: ViewItem[]): number {
  for (let i = items.length - 1; i >= 0; i -= 1) {
    if (items[i].kind === "user_message") return i;
  }
  return 0;
}

function sameItems(a: ViewItem[], b: ViewItem[]): boolean {
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i += 1) if (a[i] !== b[i]) return false;
  return true;
}

/** The last index a row covers — where a turn footer that closes it sits. */
export function lastIndex(row: Row): number {
  if (row.kind === "item") return row.index;
  const span = row.kind === "steps" ? row.run : row.fold;
  return span.start + span.items.length - 1;
}

/** A turn's closing footer: how long it ran, its settled prose (for copy), and
 *  the turn a fork from here continues through — the last turn above the
 *  footer, which is an app action when one closed the span. */
export interface TurnFooterData {
  runSec: number;
  copyText: string;
  forkTurnId: string | undefined;
}

export interface TurnFooters {
  /** Parallel to the items: a footer at each ended turn's last item. */
  footers: (TurnFooterData | null)[];
  /** Persisted start of the turn still running, if one is. */
  openStartedAt: number | undefined;
}

/** The footer closing each turn, placed at its last item: the seam before the
 *  next turn, as `turnSpans` counts turns. A turn ran for as long as every
 *  message in it did (its prompt, and any app action clicked in it), each with
 *  the runs the provider opened on its own after it. A message still running
 *  keeps the turn open, and an open turn carries no footer, just its live
 *  timer on the working strip. */
export function turnFooters(items: ViewItem[]): TurnFooters {
  const footers: (TurnFooterData | null)[] = items.map(() => null);
  let openStartedAt: number | undefined;
  for (const { head, end } of turnSpans(items)) {
    let runMs: number | undefined;
    let open: number | undefined;
    let forkTurnId: string | undefined;
    const texts: string[] = [];
    for (let j = head; j < end; j += 1) {
      const it = items[j];
      if (it.kind === "agent_message" && !it.streaming && it.text) texts.push(it.text);
      if (it.kind !== "user_message") continue;
      if (it.turnId) forkTurnId = it.turnId;
      if (it.startedAt == null) continue;
      if (it.endedAt == null) open ??= it.startedAt;
      else runMs = (runMs ?? 0) + it.endedAt - it.startedAt + (it.providerRunMs ?? 0);
    }
    if (open !== undefined) openStartedAt = open;
    else if (runMs !== undefined) {
      footers[end - 1] = { runSec: runMs / 1000, copyText: texts.join("\n\n"), forkTurnId };
    }
  }
  return { footers, openStartedAt };
}

/** The footer closing `row`, if one does. The turn the agent is on shows none
 *  yet, even when its messages have all ended: a run the provider opened on
 *  its own after them is that turn's work too, and still adding up. */
export function footerFor(
  row: Row,
  footers: (TurnFooterData | null)[],
  liveBusy: boolean,
  openStart: number,
): TurnFooterData | null {
  const end = lastIndex(row);
  return liveBusy && end >= openStart ? null : footers[end];
}

/** The agent's work in a turn: a step, or what it said on the way. Anything
 *  else `isStep` keeps out of a run — a question for the user, a sub-agent, a
 *  notice — is not: it stays on the page, between the folds around it. */
function isWork(item: ViewItem): boolean {
  return isStep(item) || item.kind === "agent_message";
}

/** Where the closing words of the turn `[head, end)` begin: its last message,
 *  with the messages right before it. Everything from there on stays on the
 *  page. `end` when the agent said nothing. */
function closingStart(items: ViewItem[], head: number, end: number): number {
  let i = end - 1;
  while (i > head && items[i].kind !== "agent_message") i -= 1;
  if (i === head) return end;
  while (i - 1 > head && items[i - 1].kind === "agent_message") i -= 1;
  return i;
}

/** What the agent closed the turn `span` with — its closing words, as a
 *  folded turn leaves them on the page — joined; "" when it said nothing. */
export function closingWords(items: ViewItem[], { head, end }: TurnSpan): string {
  const texts: string[] = [];
  for (let i = closingStart(items, head, end); i < end; i += 1) {
    const it = items[i];
    if (it.kind === "agent_message" && !it.streaming && it.text) texts.push(it.text);
  }
  return texts.join("\n\n");
}

/** A turn `[head, end)` cut at every message the user sent in it: its prompt,
 *  then each app action or follow-up, as `[head, end)` of its own. The agent's
 *  reply to each is what the user read before sending the next, so each part
 *  keeps its own closing words. */
function exchanges(items: ViewItem[], head: number, end: number): TurnSpan[] {
  const parts: TurnSpan[] = [{ head, end }];
  for (let i = head + 1; i < end; i += 1) {
    if (items[i].kind !== "user_message") continue;
    parts[parts.length - 1].end = i;
    parts.push({ head: i, end });
  }
  return parts;
}

/** What the turns ending at or before `before` fold: between each message the
 *  user sent and the closing words that answered it, every unbroken stretch of
 *  work, as `[start, end)`. A run of steps never crosses a stretch's edge —
 *  both edges are items `isStep` turns away. */
function workStretches(items: ViewItem[], before: number): [number, number][] {
  const stretches: [number, number][] = [];
  for (const turn of turnSpans(items)) {
    if (turn.end > before) break;
    for (const { head, end } of exchanges(items, turn.head, turn.end)) {
      const close = closingStart(items, head, end);
      let start = -1;
      for (let i = head + 1; i <= close; i += 1) {
        const work = i < close && isWork(items[i]);
        if (work && start < 0) start = i;
        if (!work && start >= 0) {
          stretches.push([start, i]);
          start = -1;
        }
      }
    }
  }
  return stretches;
}

/** The rows for `items`. Turns ending at or before `foldBefore` — the
 *  finished ones; 0 for none — fold their work: each stretch of it that reads
 *  as more than one row, a run of steps among them, becomes one fold. A
 *  stretch that is a lone run is one line already, and one of prose alone has
 *  no work to stand in for. */
export function buildRows(items: ViewItem[], cache: RowCache, foldBefore = 0): TranscriptRowsModel {
  const seen = new Set<string>();

  /** A span's name: its first tool call, else its first identified item, else
   *  its position. */
  const nameOf = (start: number, end: number): string => {
    for (let i = start; i < end; i += 1) {
      const it = items[i];
      if (it.kind === "tool_pair" || it.kind === "tool_call") {
        const id = itemIdentity(it);
        if (id) return id;
      }
    }
    for (let i = start; i < end; i += 1) {
      const id = itemIdentity(items[i]);
      if (id) return id;
    }
    return `i:${start}`;
  };

  /** The cached span under `key` while it holds the same items at the same
   *  place, else a fresh one. The same items at a new place (older history
   *  prepended above them) get a fresh object under the same key — the key
   *  keeps the row's state, the object carries the indices the footers and
   *  the live turn are placed by. */
  const keep = <T extends StepRun | TurnFold>(
    map: Map<string, T>,
    key: string,
    start: number,
    end: number,
    make: (slice: ViewItem[]) => T,
  ): T => {
    seen.add(key);
    const slice = items.slice(start, end);
    const cached = map.get(key);
    if (cached && cached.start === start && sameItems(cached.items, slice)) return cached;
    const fresh = make(slice);
    map.set(key, fresh);
    return fresh;
  };

  /** Rows for `[from, to)`, onto `out`: each run of steps one row, anything
   *  else its own. */
  const flat = (from: number, to: number, out: Row[]): Row[] => {
    let i = from;
    while (i < to) {
      if (!isStep(items[i])) {
        out.push({ kind: "item", index: i });
        i += 1;
        continue;
      }
      const start = i;
      while (i < to && isStep(items[i])) i += 1;
      const key = `s:${nameOf(start, i)}`;
      const run = keep(cache.runs, key, start, i, (slice) => ({ key, start, items: slice }));
      out.push({ kind: "steps", run });
    }
    return out;
  };

  const rows: Row[] = [];
  let next = 0;
  for (const [start, end] of foldBefore > 0 ? workStretches(items, foldBefore) : []) {
    flat(next, start, rows);
    const inner = flat(start, end, []);
    if (inner.length > 1 && inner.some((r) => r.kind === "steps")) {
      const key = `f:${nameOf(start, end)}`;
      const fold = keep(cache.folds, key, start, end, (slice) => ({
        key,
        start,
        items: slice,
        rows: inner,
      }));
      rows.push({ kind: "fold", fold });
    } else rows.push(...inner);
    next = end;
  }
  flat(next, items.length, rows);

  for (const map of [cache.runs, cache.folds]) {
    for (const key of map.keys()) if (!seen.has(key)) map.delete(key);
  }

  let tailRunKey: string | null = null;
  for (let r = rows.length - 1; r >= 0; r -= 1) {
    const row = rows[r];
    if (row.kind === "item" && items[row.index].kind === "queued_message") continue;
    tailRunKey = row.kind === "steps" ? row.run.key : null;
    break;
  }
  return { rows, tailRunKey };
}
