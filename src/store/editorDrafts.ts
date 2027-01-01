// The keys of `GitSlice.editorDrafts`: edits the file editor could not save
// because the file changed on disk under them, kept for the file's next
// opening. In a module of its own, importing nothing, so the per-agent
// cleanup (`helpers/agentLookups`) can prune them without a cycle through the
// store's slices.

/** The file `path` (as the Code panel addresses it) of agent `agentId` on
 *  that environment. Hosts reuse agent ids, so the environment is part of it. */
export function editorDraftKey(environmentId: string, agentId: string, path: string): string {
  return `${environmentId}:${agentId}\n${path}`;
}

/** `drafts` without those of one agent on one environment — the same object
 *  when it had none. Its workspace is gone, or its id is being given to a new
 *  one, which must not open a file onto someone else's old edits. */
export function withoutAgentDrafts(
  drafts: Record<string, string>,
  environmentId: string,
  agentId: string,
): Record<string, string> {
  const prefix = editorDraftKey(environmentId, agentId, "");
  const kept = Object.entries(drafts).filter(([key]) => !key.startsWith(prefix));
  return kept.length === Object.keys(drafts).length ? drafts : Object.fromEntries(kept);
}
