import { invokeLocal } from "../invoke";
import type { StorageHeld, StorageKind, StorageOverview } from "../types/storage";

// Deliberately `invokeLocal`, like the usage scan: what is on a disk is a fact
// about one machine, so it does not follow the active environment.
export const storageApi = {
  /** This Mac's volume and what there is to measure on it. Quick. */
  storageOverview: () => invokeLocal<StorageOverview>("storage_overview"),
  /** What one item of the overview takes. Walks its files: seconds for a
   *  large workspace, so measure one at a time. */
  measureStorage: (kind: StorageKind, id: string) =>
    invokeLocal<StorageHeld>("measure_storage", { kind, id }),
};
