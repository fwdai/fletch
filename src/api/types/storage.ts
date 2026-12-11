/** Settings › Storage DTOs (`storage_overview`, `measure_storage`). */

/** A workspace's own files, or what a project's workspaces share: the seed
 *  new ones start from and the package downloads. */
export type StorageKind = "workspace" | "project";

/** Something of Fletch's on the disk that `measure_storage` measures. */
export interface StorageItem {
  kind: StorageKind;
  /** An agent id or a project id. */
  id: string;
  name: string;
  projectId: string;
}

export interface StorageVolume {
  freeBytes: number;
  totalBytes: number;
}

export interface StorageOverview {
  /** The volume the workspaces are on; null when it could not be read. */
  volume: StorageVolume | null;
  items: StorageItem[];
}

/** What an item takes on disk. A workspace starts as clones of its project's
 *  seed, which share their blocks until one side is written, so the two
 *  numbers are far apart: `ownBytes` is what removing the item gives back. */
export interface StorageHeld {
  /** Every block of its files, shared ones included. */
  allocatedBytes: number;
  /** The blocks nothing else shares. */
  ownBytes: number;
}
