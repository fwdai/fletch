// Pure detection of an autocomplete trigger token under the caret, shared by
// every source. A token is the trigger char plus the following run of
// characters that are neither whitespace nor a mention trigger (`@`/`#`), so
// `@`/`#` delimit each other. `/` is deliberately NOT a boundary — it must
// stay inside a token for file paths like `@src/foo`. A backslash keeps the
// character after it in the token whatever it is, so a path whose name holds
// a space or a trigger char stays one token (`@~/My\ Folder/`, as a shell
// writes it); `escapeToken` and `unescapeToken` convert.

const TOKEN_CHARS = /[^\s@#]/;
/** Regex source for a token's body: escaped characters and plain ones. */
export const TOKEN_BODY = "(?:\\\\.|[^\\s@#\\\\])";

function escapeRegex(ch: string): string {
  return ch.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

/** `text` as it is written inside a token: whitespace, trigger chars and
 *  backslashes each behind a backslash. */
export function escapeToken(text: string): string {
  return text.replace(/[\s@#\\]/g, "\\$&");
}

/** What a token's text names, its escapes taken off. */
export function unescapeToken(token: string): string {
  return token.replace(/\\(.)/g, "$1");
}

/** The trigger token ending at the caret, or null. `start` is the index of
 *  the trigger char. The trigger must sit at the start of the text/line or
 *  after whitespace (`lineStart` restricts it to line starts, for `/`), so
 *  things like `foo@bar` or a mid-prose `#` after a word don't fire. `query`
 *  is the token as written, escapes included (`unescapeToken`). */
export function triggerQueryAt(
  text: string,
  caret: number,
  trigger: string,
  lineStart = false,
): { query: string; start: number } | null {
  const upto = text.slice(0, caret);
  const anchor = lineStart ? "(?:^|\\n)" : "(?:^|\\s)";
  // A backslash typed last is the start of an escape, still part of the token.
  const re = new RegExp(`${anchor}${escapeRegex(trigger)}(${TOKEN_BODY}*\\\\?)$`);
  const m = re.exec(upto);
  if (!m) return null;
  return { query: m[1], start: caret - m[1].length - trigger.length };
}

/** Index where the token under the caret ends — the first unescaped
 *  whitespace or trigger char at or after `from`, else the end of the text.
 *  Lets a pick replace the whole token even when the caret was moved back
 *  into it. */
export function triggerTokenEnd(text: string, from: number): number {
  let end = from;
  // A caret between a backslash and the character it escapes.
  let slashes = 0;
  while (slashes < from && text[from - 1 - slashes] === "\\") slashes++;
  if (slashes % 2 === 1 && end < text.length) end++;
  while (end < text.length) {
    if (text[end] === "\\" && end + 1 < text.length && text[end + 1] !== "\n") end += 2;
    else if (TOKEN_CHARS.test(text[end])) end++;
    else break;
  }
  return end;
}
