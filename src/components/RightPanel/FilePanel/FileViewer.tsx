// Loads a checkout file's contents and routes to the right view: the image
// itself for an image, a "no preview" message for other binary / too-large /
// unreadable files, a loading state, or the editable FileEditor.
import { useState } from "react";
import type { AgentRecord, DiffBaseMode } from "@/api";
import { useEngine } from "@/api/engine";
import { ImagePreview } from "@/components/RightPanel/ImagePreview";
import { useAppStore } from "@/store";
import { editorDraftKey } from "@/store/editorDrafts";
import { basename, parentDir } from "@/util/format";
import { FileEditor } from "./FileEditor";
import { useCheckoutFile } from "./useCheckoutFile";
import { ViewerHeader } from "./ViewerHeader";

interface FileViewerProps {
  agent: AgentRecord;
  path: string;
  diffBase: DiffBaseMode;
  onBack: () => void;
}

/** One load of the file and the view over it. "Reload" in the editor is a
 *  fresh load: read again, routed again, a new editor. So is a change of
 *  what diffs measure against: the editor is remounted for it either way, and
 *  a load kept from an earlier visit to that base would hand it contents from
 *  before its own saves. */
export function FileViewer(props: FileViewerProps) {
  const [load, setLoad] = useState(0);
  return (
    <FileLoad key={`${load}:${props.diffBase}`} {...props} onReload={() => setLoad((n) => n + 1)} />
  );
}

function FileLoad({
  agent,
  path,
  diffBase,
  onBack,
  onReload,
}: FileViewerProps & { onReload: () => void }) {
  const name = basename(path);
  const dir = parentDir(path);
  const { contents, error } = useCheckoutFile(agent.id, path, diffBase);

  // Edits kept from an earlier editor (`GitSlice.editorDrafts`) must stay
  // reachable whatever the file has become since: unreadable, binary or too
  // large, it would otherwise get no editor, and the choice between the two
  // versions could never be made. Once this load has gone to the editor for
  // that reason it stays there, so settling the choice does not swap the
  // editor out from under the user.
  const { hostId } = useEngine();
  // Kept edits that are empty hold nothing to recover; the file is shown as
  // what it has become.
  const hasDraft = useAppStore((s) => !!s.editorDrafts[editorDraftKey(hostId, agent.id, path)]);
  const uneditable = error || (contents != null && (contents.binary || contents.too_large));
  const [onDraft, setOnDraft] = useState(false);
  if (hasDraft && uneditable && !onDraft) setOnDraft(true);
  if (onDraft) {
    return (
      <FileEditor
        key={`${agent.id}\n${path}`}
        agent={agent}
        path={path}
        name={name}
        dir={dir}
        file={{
          text: "",
          lang: "",
          status: contents?.status ?? null,
          chg_add: [],
          chg_mod: [],
          binary: false,
          too_large: false,
        }}
        diffBase={diffBase}
        onBack={onBack}
        onReload={onReload}
      />
    );
  }

  // A raster image has no text to edit. An SVG does, and goes to the editor,
  // which offers the preview.
  if (contents?.binary && contents.image) {
    return (
      <div className="fp-wrap">
        <ViewerHeader
          name={name}
          dir={dir}
          onBack={onBack}
          status={contents.status}
          dirty={false}
        />
        <ImagePreview image={contents.image} name={name} />
      </div>
    );
  }

  if (error || (contents && (contents.binary || contents.too_large))) {
    return (
      <div className="fp-wrap">
        <ViewerHeader
          name={name}
          dir={dir}
          onBack={onBack}
          status={contents?.status ?? null}
          dirty={false}
        />
        <div className="empty-msg" style={{ margin: "auto" }}>
          <div className="et">No preview</div>
          <div>
            {contents?.too_large
              ? "This file is too large to show here."
              : contents?.binary
                ? "This is a binary file."
                : "This file can't be shown here."}
          </div>
        </div>
      </div>
    );
  }

  if (!contents) {
    return (
      <div className="fp-wrap">
        <ViewerHeader name={name} dir={dir} onBack={onBack} status={null} dirty={false} />
        <div className="empty-msg" style={{ margin: "auto" }}>
          <div className="et">Loading…</div>
        </div>
      </div>
    );
  }

  return (
    <FileEditor
      key={path}
      agent={agent}
      path={path}
      name={name}
      dir={dir}
      file={contents}
      diffBase={diffBase}
      onBack={onBack}
      onReload={onReload}
    />
  );
}
