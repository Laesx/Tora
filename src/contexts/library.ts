import { createContext, useContext } from "react";
import { LibraryStatus } from "@/lib/types";

// Library folders that can't be read right now (folder id → unix seconds they went offline); App provides it
// from `get_library_status` and `library-status-changed`. A view state: their files are still indexed.
export const OfflineFoldersContext = createContext<ReadonlyMap<number, number>>(new Map());

export const useOfflineFolders = () => useContext(OfflineFoldersContext);

export const offlineFolderMap = (status: LibraryStatus): ReadonlyMap<number, number> =>
  new Map(status.offline.map((f) => [f.folder_id, f.since]));
