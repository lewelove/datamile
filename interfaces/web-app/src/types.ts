/** One tag value: a single scalar or a homogeneous list of scalars. */
export type TagScalar = string | number | boolean;
export type TagValue = TagScalar | TagScalar[];
export type Tags = Record<string, TagValue>;

/** Free-form hook output, already normalized by compile for byte stability. */
export type Objects = Record<string, unknown>;

/** The resize an image master went through. */
export interface ImageEdit {
  fit: string;
  filter: string;
}

/** The file an image master was rendered from. */
export interface ImageSourceFile {
  path: string;
  byte_size: number;
  mtime: number;
}

export interface ImageSource {
  file: ImageSourceFile;
}

/** One rendered image master, addressed by content. */
export interface ImageEntry {
  address: string;
  width: number;
  height: number;
  edit?: ImageEdit;
  source: ImageSource;
}

/** Image namespaces of one entity or node. */
export type Images = Record<string, ImageEntry[]>;

/** Where a node lives. A dir carries no stats: only files do. */
export type Location =
  { kind: "dir"; path: string } | { kind: "file"; path: string; byte_size: number; mtime: number };

/** Child node lists keyed by node name; each list keeps its compiled order. */
export type Nodes = Record<string, NodeLock[]>;

export interface NodeLock {
  location?: Location;
  tags?: Tags;
  objects?: Objects;
  images?: Images;
  nodes?: Nodes;
}

/** The directory a lock was compiled from: always an absolute dir. */
export type EntityLocation = Extract<Location, { kind: "dir" }>;

/** Root entity of one compiled lock. */
export interface EntityLock {
  id: string;
  location: EntityLocation;
  tags?: Tags;
  objects?: Objects;
  images?: Images;
  nodes?: Nodes;
}

/** The single-key envelope `{ "<media_type>": EntityLock }` written to disk. */
export type LockFile<Entity = EntityLock> = Record<string, Entity>;

/** One media-typed entry of the server's surface dict. */
export interface EntityDictEntry {
  id: string;
  /** Canonical entity dir, so actions can target an entity without a fetch. */
  path?: string;
  tags?: Tags;
  objects?: Objects;
  images?: Images;
}

export interface AlbumColors {
  foreground?: string | null;
  background?: string[] | null;
}

export interface AlbumInfoData {
  virtual?: boolean;
  total_discs?: number | string;
  total_tracks?: number | string;
  duration_milliseconds?: number;
  duration_formatted?: string;
}

export interface AlbumTags extends Record<string, TagValue | undefined> {
  album?: string;
  albumartist?: string;
  date?: string | number;
}

export interface AlbumObjects extends Objects {
  info?: AlbumInfoData;
  colors?: AlbumColors | null;
}

export interface TrackTags extends Record<string, TagValue | undefined> {
  tracknumber?: number | string;
  discnumber?: number | string;
  title?: string;
  artist?: string;
  lyrics?: string;
  unsynced_lyrics?: string;
  instrumental?: boolean;
}

export interface TrackObjects extends Objects {
  info?: TrackPhysicsInfo;
}

export interface AlbumLock {
  id: string;
  location: EntityLocation;
  tags?: AlbumTags;
  objects?: AlbumObjects;
  images?: Images;
  nodes?: {
    track?: TrackNode[];
    tracks?: TrackNode[];
    [key: string]: TrackNode[] | undefined;
  };
}

export interface TrackPhysicsInfo {
  duration_formatted?: string;
  duration_milliseconds?: number | string;
  sample_rate?: number;
  bits_per_sample?: number;
  bitrate_kbps?: number;
  encoding?: string;
  channels?: number;
}

export interface TrackNode {
  id?: string | number;
  location?: Location;
  tags?: TrackTags;
  objects?: TrackObjects;
  images?: Images;
  nodes?: { [key: string]: TrackNode[] | undefined };
}

/** The literal lock JSON returned by `/api/media/album/{id}`. */
export type FullAlbum = LockFile<AlbumLock>;

export interface AlbumCardItem {
  id: string;
  title?: string;
  artist?: string;
  images?: Images;
  total_discs?: number;
  total_tracks?: number;
  duration_formatted?: string;
  virtual?: boolean;
  tags?: AlbumTags;
  colors?: AlbumColors | null;
}

export interface AlbumDictEntry extends Omit<EntityDictEntry, "tags" | "objects"> {
  tags?: AlbumTags;
  objects?: AlbumObjects;
}

export interface GrouperTreeNode {
  value: string;
  label: string;
  sublabel?: string | null;
  sort?: string | number;
  count?: number;
  pct?: number;
  duration_millis?: number;
  total_tracks?: number;
  total_discs?: number;
  parent?: string | null;
  children?: GrouperTreeNode[];
}

export interface QueueItem {
  id: number | string;
  file: string;
  title?: string | null;
  artist?: string | null;
  media_type?: string | null;
  media_id?: string | null;
  node_index?: number | null;
  track_no?: number | string | null;
  disc_no?: number | null;
  duration?: string | null;
  duration_ms?: number | null;
}

export interface MappedQueueTrack {
  id: string | number;
  file: string;
  isPlaying: boolean;
  trackNo: string | number;
  discNo: number;
  duration: string;
  durationMs: number;
  title: string;
  artist: string;
  albumId: string | null;
}

export interface QueueGroup {
  albumId: string | null;
  albumMeta: AlbumDictEntry | null;
  tracks: MappedQueueTrack[];
}

export interface FilterDef {
  label: string;
}

export interface GrouperDef {
  label: string;
  index?: boolean;
  count?: boolean;
  reverse?: boolean;
}

export interface OrderDef {
  label: string;
  reverse?: boolean;
}

export interface LibraryDef {
  label: string;
  filters?: string[];
  groupers?: string[];
  orders?: string[];
  allowed_filters?: string[];
  allowed_groupers?: string[];
  allowed_orders?: string[];
}

export interface ShelfDef {
  label: string;
  reverse?: boolean;
}

export interface CabinetDef {
  label: string;
  shelves?: string[];
  orders?: string[];
  allowed_shelves?: string[];
  allowed_orders?: string[];
}

export interface LogicManifest {
  filters?: Record<string, FilterDef>;
  libraries?: Record<string, LibraryDef>;
  groupers?: Record<string, GrouperDef>;
  orders?: Record<string, OrderDef>;
  shelves?: Record<string, ShelfDef>;
  cabinets?: Record<string, CabinetDef>;
  filters_order?: string[];
  libraries_order?: string[];
  groupers_order?: string[];
  orders_order?: string[];
  shelves_order?: string[];
  cabinets_order?: string[];
}

export interface FilterState {
  key: string | null;
  val: string | null;
}

export interface SortState {
  key: string | null;
  order: string;
}

export interface LibraryState {
  activeLibraryFilter?: string | null;
  activeFilter?: FilterState;
  userSortPreference?: string | null;
  userSortOrder?: string;
  activeSidebarGrouper?: string | null;
  activeSort?: SortState;
}

export interface PersistedState {
  activeTab?: string;
  homeSubView?: "libraries" | "cabinets";
  librariesState?: Record<string, LibraryState>;
  activeLibrary?: string;
  activeCabinet?: string;
  activeLibraryFilter?: string | null;
  sortKey?: string | null;
  sortOrder?: string;
  groupKey?: string | null;
  filter?: FilterState;
  activeShelf?: string | null;
  activeShelfOrder?: string;
  activeShelfOrderReverse?: boolean;
  isShaderEnabled?: boolean;
  sidebarWidth?: number;
}

export interface DropdownItem {
  key: string;
  label: string;
}

export type LibraryListItem = LibraryDef & { key: string };
export type ShelfListItem = ShelfDef & { key: string };
export type CabinetListItem = CabinetDef & { key: string };

/** One media-typed entry in an action's `media` map. */
export interface ActionPresentation {
  label: string;
  description?: string | null;
}

/**
 * A resolved action. `media` is absent on generic actions and holds one
 * presentation per declared media type on scoped actions.
 */
export interface ActionEntry {
  label: string;
  description?: string | null;
  media?: Record<string, ActionPresentation>;
}

export type ActionMap = Record<string, ActionEntry>;

export interface MpdStatusPayload {
  state: string;
  media_type?: string | null;
  media_id?: string | null;
  node_index?: number | null;
  file?: string | null;
  title?: string | null;
  artist?: string | null;
  elapsed?: number | string | null;
  duration?: number | string | null;
  queue?: QueueItem[];
}

export type WsMessage =
  | {
      type: "INIT";
      media?: Record<string, Record<string, AlbumDictEntry>>;
      manifest?: LogicManifest;
      actions?: ActionMap;
      shelves?: Record<string, string[]>;
      ui_state?: PersistedState;
    }
  | { type: "VIEW_DATA"; ids?: string[] }
  | { type: "SHELF_DATA"; ids?: string[] }
  | { type: "GROUP_RESULT"; key: string; result: GrouperTreeNode[] }
  | {
      type: "MEDIA_UPDATED";
      media_type: string;
      removed?: string[];
      updated?: Record<string, AlbumDictEntry>;
      shelves?: Record<string, string[]>;
    }
  | { type: "LOGIC_UPDATE"; manifest?: LogicManifest; actions?: ActionMap }
  | (MpdStatusPayload & { type: "MPD_STATUS" });
