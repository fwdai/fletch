import { Icon } from "@/components/Icon";

/** The file changed on disk under unsaved edits, and saving has stopped: the
 *  user picks whose version stays. Both choices wait while one is being
 *  carried out, so the other cannot be taken over it. */
export function ConflictBanner({
  busy,
  onReload,
  onKeepMine,
}: {
  busy: boolean;
  /** Drop the edits and show the file as it is on disk. */
  onReload: () => void;
  /** Write the edits over what is on disk. */
  onKeepMine: () => void;
}) {
  return (
    <div className="fp-banner flex-center conflict" role="alert">
      <Icon name="alert" size={12} />
      <span>This file changed on disk while you were editing it.</span>
      <span className="fp-banner-acts iflex-center">
        <button
          className="fp-meta-btn iflex-center"
          title="Drop your edits and show the file as it is on disk"
          disabled={busy}
          onClick={onReload}
        >
          Reload
        </button>
        <button
          className="fp-meta-btn iflex-center"
          title="Write your version over what is on disk"
          disabled={busy}
          onClick={onKeepMine}
        >
          Keep mine
        </button>
      </span>
    </div>
  );
}
