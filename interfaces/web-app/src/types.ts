/** One JSON value stored in an object field. */
export type JsonValue =
  string | number | boolean | null | JsonValue[] | { [key: string]: JsonValue };

/** One tag value: a text string or a list of text strings. */
export type TagValue = string | string[];
export type Tags = Record<string, TagValue>;

/** One info value: a scalar or a homogeneous list of scalars. */
export type InfoScalar = string | number | boolean;
export type InfoValue = InfoScalar | string[] | number[] | boolean[];
export type Info = Record<string, InfoValue>;

/** Free-form object fields: verbatim JSON with stored `null` values. */
export type Objects = Record<string, JsonValue | AlbumColors | undefined>;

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

/** Image namespaces of one entity or node. A tree array keeps `null` gaps. */
export type Images = Record<string, (ImageEntry | null)[]>;

/** Where a node lives. A dir carries no stats: only files do. */
export type Location =
  { kind: "dir"; path: string } | { kind: "file"; path: string; byte_size: number; mtime: number };

/** Child node lists keyed by node name; each list keeps its compiled order. */
export type Nodes = Record<string, (NodeLock | null)[]>;

export interface NodeLock {
  id?: string | number;
  location?: Location | null;
  tags?: Tags | null;
  info?: Info | null;
  objects?: Objects | null;
  images?: Images | null;
  nodes?: Nodes | null;
}

/** The directory a lock was compiled from: always an absolute dir. */
export type EntityLocation = Extract<Location, { kind: "dir" }>;

/** Root entity of one compiled lock. */
export interface EntityLock {
  id: string;
  location: EntityLocation;
  tags?: Tags;
  info?: Info;
  objects?: Objects;
  images?: Images;
  nodes?: Nodes;
}

/** The single-key envelope `{ "<media_type>": EntityLock }` written to disk. */
export type LockFile<Entity = EntityLock> = Record<string, Entity>;

export type AlbumColors = {
  foreground?: string | null;
  background?: string[] | null;
};

export interface AlbumInfo extends Record<string, InfoValue | undefined> {
  virtual?: boolean;
  total_discs?: number | string;
  total_tracks?: number | string;
  duration_milliseconds?: number | string;
  duration_formatted?: string;
}

export interface AlbumTags extends Record<string, TagValue | undefined> {
  album?: string;
  albumartist?: string;
  date?: string;
}

export interface AlbumObjects extends Objects {
  colors?: AlbumColors | null;
}

export interface TrackTags extends Record<string, TagValue | undefined> {
  title?: string;
  artist?: string;
  lyrics?: string;
  unsynced_lyrics?: string;
}

export interface AlbumLock {
  id: string;
  location: EntityLocation;
  tags?: AlbumTags;
  info?: AlbumInfo;
  objects?: AlbumObjects;
  images?: Images;
  nodes?: {
    track?: TrackNode[];
    tracks?: TrackNode[];
    [key: string]: TrackNode[] | undefined;
  };
}

export interface TrackInfo extends Record<string, InfoValue | undefined> {
  tracknumber?: number | string;
  discnumber?: number | string;
  duration_formatted?: string;
  duration_milliseconds?: number | string;
  sample_rate?: number;
  bits_per_sample?: number;
  bitrate_kbps?: number;
  encoding?: string;
  channels?: number;
  instrumental?: boolean;
}

export type TrackNode = NodeLock;

/** One album's Lock envelope carried by a View tree. */
export type FullAlbum = LockFile<AlbumLock>;

export interface AlbumCardItem {
  media: string;
  id: string;
  title?: string;
  artist?: string;
  images?: Images;
  info?: AlbumInfo;
  objects?: AlbumObjects;
  total_discs?: number;
  total_tracks?: number;
  duration_formatted?: string;
  virtual?: boolean;
  tags?: AlbumTags;
  colors?: AlbumColors | null;
}

export interface BucketTreeNode {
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
  children?: BucketTreeNode[];
}

export interface MpdSessionItem {
  id: number;
  position: number;
  path: string;
  duration: number | null;
  tags: Record<string, string[]>;
  owners: OwnerTarget[];
}

export interface MpdCurrentItem {
  position: number;
  id: number;
}

export type MpdLifecycleState = "disabled" | "unavailable";
export type MpdPlayerState = "playing" | "paused" | "stopped";
export type MpdSingleMode = "disabled" | "enabled" | "oneshot";

export interface MpdPlayerSession {
  state: MpdPlayerState;
  volume: number;
  repeat: boolean;
  random: boolean;
  single: MpdSingleMode;
  consume: boolean;
  crossfade: number;
  elapsed: number;
  duration: number | null;
  current: MpdCurrentItem | null;
  items: MpdSessionItem[];
}

export type MpdSession = { state: MpdLifecycleState } | MpdPlayerSession;

export function isMpdPlayerSession(session: MpdSession): session is MpdPlayerSession {
  return session.state === "playing" || session.state === "paused" || session.state === "stopped";
}

/** One partial session object in a `SESSIONS_DELTA` frame. */
export interface MpdSessionDelta {
  state?: MpdPlayerState;
  volume?: number;
  repeat?: boolean;
  random?: boolean;
  single?: MpdSingleMode;
  consume?: boolean;
  crossfade?: number;
  elapsed?: number;
  duration?: number | null;
  current?: MpdCurrentItem | null;
  items?: MpdSessionItem[];
}

export interface MappedQueueTrack {
  id: string | number;
  file: string;
  isActive: boolean;
  trackNo: string;
  discNo: number;
  duration: string;
  durationMs: number;
  title: string;
  artist: string;
  albumId: string | null;
}

export interface QueueGroup {
  albumId: string | null;
  albumMeta: ViewTree | null;
  tracks: MappedQueueTrack[];
}

/** The declared Filter names in natural name order. */
export interface SnapshotWire {
  revision: number;
  media: string[];
  filters: string[];
  orders: string[];
  facets: Record<string, string[]>;
  presets: PresetMap;
  actions: string[];
}

/** A predicate over the one universe `U`. */
export type PredicateExpr = boolean | Record<string, unknown>;

/** The sequence primitive of a View request or a Preset. */
export interface Sequence {
  order?: string;
  reverse?: boolean;
}

/** One facet leaf of a split. */
export interface FacetLeaf {
  facet: string;
}

/** An ordered list of unique facet leaves. */
export type Split = FacetLeaf[];

/** One list of entity-rooted `Steps` paths. */
export type BranchList = PathStep[][];

/** The tree projection: one path list per Media type. */
export type Branches = Record<string, BranchList>;

/** One Preset identity: `[role, name]`. */
export type PresetRef = [string, string];

/** One declared Preset, emitted exactly as declared. */
export interface PresetDef {
  label?: string;
  description?: string;
  action?: string;
  predicate?: PredicateExpr;
  sequence?: Sequence;
  split?: Split;
  presets?: PresetRef[];
}

/** Every Preset, nested by role and then name. */
export type PresetMap = Record<string, Record<string, PresetDef>>;

/** The projected tree of one View target. */
export interface ViewTree {
  id?: string;
  location?: Location | null;
  tags?: Tags | null;
  info?: Info | null;
  objects?: Objects | null;
  images?: Images | null;
  nodes?: Nodes | null;
  [key: string]: unknown;
}

/** One target reference: the Media type and the Entity id. */
export interface ViewTarget {
  media: string;
  id: string;
}

/** One bucket of a View split. */
export interface ViewBucket {
  facet: string;
  value: string;
  targets: ViewTarget[];
  buckets?: ViewBucket[];
}

export interface ViewResponse {
  targets: ViewTarget[];
  trees?: Record<string, Record<string, ViewTree>>;
  buckets?: ViewBucket[];
}

export interface ViewRequest {
  predicate?: PredicateExpr;
  sequence?: Sequence;
  split?: Split;
  branches?: Branches;
}

export interface BucketFilter {
  group: string | null;
  value: string | null;
}

export interface PresetUiState {
  filter?: string | null;
  order?: string | null;
  reverse?: boolean | null;
  group?: string | null;
  bucket?: BucketFilter | null;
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

export type WsMessage =
  | ({ type: "INIT" } & SnapshotWire)
  | { type: "CONFIG_UPDATE"; revision: number }
  | {
      type: "MEDIA_UPDATE";
      revision: number;
      media_type: string;
      changed: string[];
      removed: string[];
    }
  | { type: "SESSIONS"; revision: number; mpd: MpdSession }
  | {
      type: "SESSIONS_DELTA";
      base: number;
      revision: number;
      mpd: MpdSessionDelta;
    }
  | ({ type: "VIEW" } & ViewResponse & { view: string })
  | {
      type: "VIEW_DELTA";
      view: string;
      targets?: ViewTarget[];
      trees?: Record<string, Record<string, ViewTree | null>>;
      buckets?: ViewBucket[];
    }
  | { type: "VIEW_ERROR"; view?: string; error: string }
  | { type: "ERROR"; error: string };
