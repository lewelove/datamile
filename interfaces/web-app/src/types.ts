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
  /** Canonical entity dir. */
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
  media: string;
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
  indices: number[];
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
  owners?: OwnerTarget[];
}

export interface MappedQueueTrack {
  id: string | number;
  file: string;
  isActive: boolean;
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

export interface LogicFilterDef {
  label?: string;
}

export interface LogicGrouperDef {
  label?: string;
  groups?: string[];
}

export interface LogicOrderDef {
  label?: string;
}

/** The `logic` object shared by `INIT` and `LOGIC_UPDATE`. */
export interface LogicWire {
  filters: Record<string, LogicFilterDef>;
  groupers: Record<string, LogicGrouperDef>;
  orders: Record<string, LogicOrderDef>;
}

/** A set expression over the one universe `U`. */
export type SetExpr = boolean | Record<string, unknown>;

/** The sequence primitive of a View request or a Preset. */
export interface Sequence {
  order?: string;
  reverse?: boolean;
}

/** One list of entity-rooted `Steps` paths. */
export type BranchList = PathStep[][];

/** The tree projection: one path list for all rows, or one per Media type. */
export type Branches = BranchList | Record<string, BranchList>;

/** One Preset identity: `[role, name]`. */
export type PresetRef = [string, string];

/** One declared Preset, after defaults are applied. */
export interface PresetDef {
  label?: string;
  set: SetExpr;
  sequence: Sequence;
  filters?: string[];
  orders?: string[];
  groupers?: string[];
  presets?: PresetRef[];
}

/** Every Preset, nested by role and then name. */
export type PresetMap = Record<string, Record<string, PresetDef>>;

/** The projected tree of one View row. */
export interface ViewTree {
  id?: string;
  location?: Location;
  tags?: Tags;
  objects?: Objects;
  images?: Images;
  nodes?: Nodes;
  [key: string]: unknown;
}

export interface ViewRow {
  media: string;
  id: string;
  tree?: ViewTree;
}

export interface ViewGroup {
  group: string;
  indices: number[];
  groups?: ViewGroup[];
}

export interface ViewResponse {
  targets: ViewRow[];
  groups?: ViewGroup[];
}

export interface ViewRequest {
  set?: SetExpr;
  sequence?: Sequence;
  groupers?: string[];
  branches?: Branches;
}

export interface GroupFilter {
  key: string | null;
  val: string | null;
}

export interface PresetUiState {
  filter?: string | null;
  order?: string | null;
  reverse?: boolean;
  grouper?: string | null;
  group?: GroupFilter | null;
}

export interface PersistedState {
  activeTab?: string;
  homeSubView?: "libraries" | "cabinets";
  activeCabinet?: PresetRef | null;
  activeLibrary?: PresetRef | null;
  activePreset?: PresetRef | null;
  presetStates?: Record<string, PresetUiState>;
  isShaderEnabled?: boolean;
  sidebarWidth?: number;
}

export interface DropdownItem {
  key: string;
  label: string;
}

/** What a client shows for one declared action. */
export interface ActionDef {
  label?: string | null;
  description?: string | null;
}

/** Every declared action, keyed by name. */
export type ActionMap = Record<string, ActionDef>;

/** One step of a target path: an object key or a 1-based array index. */
export type PathStep = string | number;

/** One action target: the media type, entity id, and optional steps. */
export interface ActionTarget {
  media: string;
  id: string;
  steps?: PathStep[];
}

/** One owner of a path: the media type, id and optional steps. */
export interface OwnerTarget {
  media: string;
  id: string;
  steps?: PathStep[];
}

export interface MpdStatusPayload {
  state: string;
  owners?: OwnerTarget[];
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
      logic?: LogicWire;
      presets?: PresetMap;
      actions?: ActionMap;
      ui_state?: PersistedState;
    }
  | {
      type: "MEDIA_UPDATED";
      media_type: string;
      removed?: string[];
      updated?: Record<string, AlbumDictEntry>;
    }
  | {
      type: "LOGIC_UPDATE";
      logic?: LogicWire;
      presets?: PresetMap;
      actions?: ActionMap;
    }
  | (MpdStatusPayload & { type: "MPD_STATUS" });
