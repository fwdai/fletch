/** Which ref the Code panel's diff surfaces measure against — the panel's
 *  persisted base switch. "fork" = everything the agent changed in this
 *  workspace (vs its starting commit); "head" = only uncommitted work (vs the
 *  checkout's latest commit). */
export type DiffBaseMode = "fork" | "head";

/** One file in the checkout, as returned by `list_checkout_tree`.
 *  `status` is the single-letter git status vs the parent branch
 *  ("M" | "A" | "D" | "R"), or null when the file is unchanged.
 *  Multi-repo agents get paths prefixed with the owning checkout's subdir
 *  ("<subdir>/<rel>"); the file read/write commands resolve the same prefix
 *  back, so the panel can pass these paths through unchanged. */
export interface CheckoutFile {
  path: string;
  status: string | null;
  additions: number;
  deletions: number;
}

/** One entry in an arbitrary directory listing, used by the composer's `@`
 *  file-mention autocomplete when the user types a filesystem path and by the
 *  folder pickers. */
export interface DirEntry {
  name: string;
  is_dir: boolean;
  /** Whether this directory holds a `.git` — so a folder picker can mark the
   *  repositories without opening each one. Only computed for directories, and
   *  absent from a host too old to send it. */
  is_repo?: boolean;
}

/** A directory listing plus the absolute (tilde-expanded) path that was
 *  read, returned by `list_dir`. Entries come back directories first, then by
 *  name. */
export interface DirListing {
  base: string;
  entries: DirEntry[];
  /** Whether the directory held more than the host's cap, so what is here is a
   *  slice of it. Absent from a host too old to say. */
  truncated?: boolean;
}

/** An image's bytes for an `<img>`: `data:${mime};base64,${data}`. */
export interface CheckoutImage {
  mime: string;
  data: string;
}

/** What a guarded write expects to find in the file's place: the state the
 *  writer last saw. Absence is its own case, not empty text. */
export type ExpectedOnDisk = { kind: "text"; text: string } | { kind: "missing" };

/** How a write of a checkout file ended. `changed`: it was guarded by what
 *  the writer last saw, the file is no longer that, and nothing was written. */
export type WriteOutcome = "written" | "changed";

/** A checkout file's contents plus the metadata the File-panel editor
 *  needs. `chg_add` / `chg_mod` are 1-indexed line numbers the agent
 *  added / modified (drives the change gutter). */
export interface CheckoutFileContents {
  text: string;
  lang: string;
  status: string | null;
  chg_add: number[];
  chg_mod: number[];
  binary: boolean;
  too_large: boolean;
  /** The file is not on disk: deleted (`text` is then what it held), or
   *  never there. Absent from a host that predates the field. */
  missing?: boolean;
  /** The file as an image, when it is one the webview can draw: a raster
   *  image is `binary` with no `text`, an SVG carries both. Absent for any
   *  other file, and from a host too old to send it. */
  image?: CheckoutImage;
}
