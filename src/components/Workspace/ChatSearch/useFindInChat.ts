import { useCallback, useEffect, useRef, useState } from "react";
import { matchesCombo } from "@/util/keymap";

export interface FindInChat {
  open: boolean;
  query: string;
  setQuery: (query: string) => void;
  close: () => void;
}

/** Find-in-conversation's state and its ⌘F / Ctrl+F. A repeat press while
 *  open just refocuses + selects the existing input (the bar is already
 *  mounted), which mirrors how browsers behave. Matched as the exact chord, so
 *  ⌘⇧F (the sidebar filter) and ⌘⌥F never land here. `onOpen` runs on each
 *  press, for a surface that has to show the log first. Closed when the agent
 *  changes — its matches belong to the log being left. */
export function useFindInChat(agentId: string, onOpen?: () => void): FindInChat {
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const onOpenRef = useRef(onOpen);
  onOpenRef.current = onOpen;

  const close = useCallback(() => {
    setOpen(false);
    setQuery("");
  }, []);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (!matchesCombo(e, "Mod+F")) return;
      // The right-panel terminal has its own ⌘F (handled by xterm); its
      // keydown still bubbles to window, so ignore presses originating there.
      if ((e.target as HTMLElement | null)?.closest(".term-panel")) return;
      e.preventDefault();
      onOpenRef.current?.();
      setOpen(true);
      requestAnimationFrame(() => {
        const el = document.getElementById("chat-search-input") as HTMLInputElement | null;
        el?.focus();
        el?.select();
      });
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  // biome-ignore lint/correctness/useExhaustiveDependencies: `agentId` is a signal to start over, not a value the body reads
  useEffect(() => {
    setOpen(false);
    setQuery("");
  }, [agentId]);

  return { open, query, setQuery, close };
}
