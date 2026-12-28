import type {
  AlbumCardItem,
  AlbumInfo,
  AlbumObjects,
  AlbumTags,
  Branches,
  BranchList,
  BucketFilter,
  BucketTreeNode,
  DropdownItem,
  PresetDef,
  PresetMap,
  PresetRef,
  PresetUiState,
  PredicateExpr,
  Sequence,
  Split,
  ViewBucket,
  ViewRequest,
  ViewResponse,
  ViewTarget,
  ViewTree,
  WsMessage
} from "../types.ts";
import { INFO_FIELDS, TAG_FIELDS, infoBoolean, infoNumber, tagText } from "./fields.ts";
import { formatMs } from "./format.ts";

/** The row branches each Media type receives in the grid View. */
export const ROW_BRANCHES: BranchList = [["tags"], ["info"], ["images"], ["objects"]];

/** The grid branch map over the snapshot's declared Media types. */
export function gridBranches(media: string[]): Branches {
  const branches: Branches = {};
  for (const mediaType of media) {
    branches[mediaType] = ROW_BRANCHES;
  }
  return branches;
}

/** The `presets` map from an `INIT` frame, or `null` for other frames. */
export function presetsFromMessage(message: WsMessage): PresetMap | null {
  if (message.type === "INIT") {
    return message.presets ?? null;
  }
  return null;
}

/** The map key of one Preset identity. */
export function presetKey(ref: PresetRef): string {
  return `${ref[0]}/${ref[1]}`;
}

export function presetAt(presets: PresetMap, ref: PresetRef | null | undefined): PresetDef | null {
  if (!ref) {
    return null;
  }
  return presets[ref[0]]?.[ref[1]] ?? null;
}

/** The label a Preset shows, or its name when no label is declared. */
export function presetLabel(name: string, def: PresetDef | null): string {
  return def?.label || name;
}

export interface PresetEntry {
  ref: PresetRef;
  label: string;
  def: PresetDef | null;
}

/** The Presets of one role in wire order. */
export function presetsWithRole(presets: PresetMap, role: string): PresetEntry[] {
  return Object.entries(presets[role] ?? {}).map(([name, def]) => ({
    ref: [role, name],
    label: presetLabel(name, def),
    def
  }));
}

/** A saved Preset reference, or `null` when the value is not a two-string pair. */
export function asPresetRef(value: unknown): PresetRef | null {
  if (!Array.isArray(value) || value.length !== 2) {
    return null;
  }
  const [role, name] = value;
  if (typeof role !== "string" || typeof name !== "string") {
    return null;
  }
  return [role, name];
}

/** The child Presets of one container, in declared order. */
export function containerChildren(
  presets: PresetMap,
  ref: PresetRef | null | undefined
): PresetEntry[] {
  const def = presetAt(presets, ref);
  if (!def) {
    return [];
  }
  return (def.presets ?? []).map((child) => {
    const childDef = presetAt(presets, child);
    return { ref: child, label: presetLabel(child[1], childDef), def: childDef };
  });
}

export type MenuKind = "filter" | "order" | "group" | "action";

/** The menu items of one Preset role, in declared reference order. */
export function menuItems(
  presets: PresetMap,
  preset: PresetDef | null,
  kind: MenuKind
): DropdownItem[] {
  const references = (preset?.presets ?? []).filter((ref) => ref[0] === kind);
  return references.map((ref) => ({
    key: ref[1],
    label: presetLabel(ref[1], presetAt(presets, ref))
  }));
}

function optionDef(
  presets: PresetMap,
  preset: PresetDef | null,
  role: string,
  name: string | null | undefined
): PresetDef | null {
  if (!preset || !name) {
    return null;
  }
  const reference = (preset.presets ?? []).find((ref) => ref[0] === role && ref[1] === name);
  return reference ? presetAt(presets, reference) : null;
}

function optionNames(preset: PresetDef | null, role: string): string[] {
  return (preset?.presets ?? []).filter((ref) => ref[0] === role).map((ref) => ref[1]);
}

/** The default UI state for one screen Preset. */
export function defaultPresetState(preset: PresetDef | null): PresetUiState {
  const groupOptions = optionNames(preset, "group");
  return {
    filter: null,
    order: null,
    reverse: preset?.sequence?.reverse,
    group: groupOptions[0] ?? null,
    bucket: null
  };
}

export interface SnapshotFacets {
  presets: PresetMap;
  facets: Record<string, string[]>;
}

/** Fits a saved UI state to the Preset's child role lists and the snapshot. */
export function normalizePresetState(
  snapshot: SnapshotFacets,
  preset: PresetDef | null,
  state: PresetUiState | undefined,
  ordersOverride?: string[]
): PresetUiState {
  const base = defaultPresetState(preset);
  if (!state) {
    return base;
  }
  const filters = optionNames(preset, "filter");
  const orders = ordersOverride ?? optionNames(preset, "order");
  const groupOptions = optionNames(preset, "group");
  const savedGroup: unknown = state.group;
  let group: string | null = base.group ?? null;
  if (savedGroup === null) {
    group = null;
  } else if (typeof savedGroup === "string") {
    group = groupOptions.includes(savedGroup) ? savedGroup : (base.group ?? null);
  } else if (savedGroup !== undefined) {
    group = null;
  }
  const groupDef = optionDef(snapshot.presets, preset, "group", group);
  const facetName = groupDef?.split?.[0]?.facet;
  const groupValues = facetName ? (snapshot.facets[facetName] ?? []) : [];
  const bucket = state.bucket;
  const appliedBucket: BucketFilter | null =
    bucket &&
    typeof bucket.group === "string" &&
    typeof bucket.value === "string" &&
    bucket.group === group &&
    groupValues.includes(bucket.value)
      ? bucket
      : null;
  return {
    filter: state.filter && filters.includes(state.filter) ? state.filter : null,
    order: state.order && orders.includes(state.order) ? state.order : null,
    reverse: state.reverse ?? base.reverse,
    group,
    bucket: appliedBucket
  };
}

/** One focused entity read: the whole entity object as the tree root. */
export function entityViewRequest(media: string, id: string): ViewRequest {
  return {
    predicate: { media, id },
    branches: { [media]: [[]] }
  };
}

/** The persistent `focus` View request for the open drawer or its closed state. */
export function focusViewRequest(media: string | null, id: string | null): ViewRequest {
  if (!media || !id) {
    return { predicate: false, branches: {} };
  }
  return entityViewRequest(media, id);
}

/** The persistent `queue` View request for the unique album owner ids. */
export function queueViewRequest(albumIds: string[], media: string[]): ViewRequest {
  if (!media.includes("album")) {
    return { predicate: false, branches: {} };
  }
  const predicate: PredicateExpr =
    albumIds.length === 0 ? false : { or: albumIds.map((id) => ({ media: "album", id })) };
  return {
    predicate,
    branches: { album: [[]] }
  };
}

/** The persistent `covers` View request for every album cover address. */
export function coversViewRequest(media: string[]): ViewRequest {
  if (!media.includes("album")) {
    return { predicate: false, branches: {} };
  }
  return {
    predicate: { media: "album" },
    branches: { album: [["images", "main", 1, "address"]] }
  };
}

function composePredicate(
  presets: PresetMap,
  preset: PresetDef | null,
  filter: string | null | undefined
): PredicateExpr | undefined {
  const base = preset?.predicate;
  const option = optionDef(presets, preset, "filter", filter);
  if (!option?.predicate) {
    return base;
  }
  if (base === undefined) {
    return option.predicate;
  }
  return { and: [base, option.predicate] };
}

function composeSequence(
  presets: PresetMap,
  preset: PresetDef | null,
  order: string | null | undefined,
  reverse: boolean | null | undefined
): Sequence | undefined {
  let sequence: Sequence | undefined = preset?.sequence;
  if (order) {
    const orderDef = optionDef(presets, preset, "order", order);
    sequence = orderDef?.sequence;
  }
  if (reverse === true) {
    sequence = { ...(sequence ?? {}), reverse: true };
  } else if (reverse === false && sequence?.reverse === true) {
    sequence = { ...sequence, reverse: false };
  }
  return sequence;
}

function composeSplit(
  presets: PresetMap,
  preset: PresetDef | null,
  group: string | null | undefined
): Split | undefined {
  if (!group) {
    return preset?.split;
  }
  const groupDef = optionDef(presets, preset, "group", group);
  return groupDef?.split;
}

/** Builds the grid View request for one screen. */
export function viewRequest(
  presets: PresetMap,
  preset: PresetDef | null,
  state: PresetUiState,
  media: string[]
): ViewRequest {
  const request: ViewRequest = { branches: gridBranches(media) };
  const predicate = composePredicate(presets, preset, state.filter);
  if (predicate !== undefined) {
    request.predicate = predicate;
  }
  const sequence = composeSequence(presets, preset, state.order, state.reverse);
  if (sequence !== undefined) {
    request.sequence = sequence;
  }
  const split = composeSplit(presets, preset, state.group);
  if (split !== undefined) {
    request.split = split;
  }
  return request;
}

/** The display title of one entity from its tags. */
export function entityTitle(tags: AlbumTags | null | undefined, fallback: string): string {
  return tagText(tags, TAG_FIELDS.album) || tagText(tags, TAG_FIELDS.title) || fallback;
}

/** The display artist of one entity from its tags. */
export function entityArtist(tags: AlbumTags | null | undefined, fallback: string): string {
  return tagText(tags, TAG_FIELDS.albumartist) || tagText(tags, TAG_FIELDS.artist) || fallback;
}

export interface AlbumHeader {
  title: string;
  artist: string;
  date: string;
  discCount: number;
  trackCount: number;
  duration: string;
}

/** The album drawer header fields from tags and info. */
export function albumHeader(
  album: { tags?: AlbumTags | null; info?: AlbumInfo | null } | null | undefined
): AlbumHeader {
  const tags = album?.tags;
  const info = album?.info;
  const durationMs = infoNumber(info, INFO_FIELDS.durationMs, -1);
  return {
    title: entityTitle(tags, "Untitled"),
    artist: entityArtist(tags, "Unknown"),
    date: tagText(tags, TAG_FIELDS.date),
    discCount: infoNumber(info, INFO_FIELDS.totalDiscs, 1),
    trackCount: infoNumber(info, INFO_FIELDS.totalTracks, 0),
    duration: durationMs >= 0 ? formatMs(durationMs) : "--:--"
  };
}

/** One View target and its projected tree as the grid card item. */
export function cardFromTarget(target: ViewTarget, tree: ViewTree | undefined): AlbumCardItem {
  const viewTree = tree ?? {};
  const tags = (viewTree.tags ?? {}) as AlbumTags;
  const info = (viewTree.info ?? {}) as AlbumInfo;
  const objects = (viewTree.objects ?? {}) as AlbumObjects;
  return {
    media: target.media,
    id: target.id,
    title: entityTitle(tags, target.id),
    artist: entityArtist(tags, ""),
    images: viewTree.images ?? undefined,
    info,
    objects: (viewTree.objects ?? undefined) as AlbumObjects | undefined,
    total_discs: infoNumber(info, INFO_FIELDS.totalDiscs, 1),
    total_tracks: infoNumber(info, INFO_FIELDS.totalTracks, 0),
    virtual: infoBoolean(info, INFO_FIELDS.virtual),
    tags,
    colors: objects.colors ?? null
  };
}

export function cardsFromView(response: ViewResponse): AlbumCardItem[] {
  return response.targets.map((target) =>
    cardFromTarget(target, response.trees?.[target.media]?.[target.id])
  );
}

export function targetKey(media: string, id: string): string {
  return `${media}:${id}`;
}

function bucketNode(bucket: ViewBucket, positions: Map<string, number>): BucketTreeNode {
  const indices = bucket.targets
    .map((target) => positions.get(targetKey(target.media, target.id)))
    .filter((index): index is number => index !== undefined)
    .sort((left, right) => left - right);
  const children = bucket.buckets?.map((child) => bucketNode(child, positions));
  return {
    value: bucket.value,
    label: bucket.value,
    indices,
    count: indices.length,
    children: children && children.length > 0 ? children : undefined
  };
}

/** The sidebar tree of one View response's buckets. */
export function bucketTree(response: ViewResponse): BucketTreeNode[] {
  const positions = new Map(
    response.targets.map((target, index) => [targetKey(target.media, target.id), index])
  );
  return (response.buckets ?? []).map((bucket) => bucketNode(bucket, positions));
}

/** The target positions of one bucket in a sidebar tree, or `null` when absent. */
export function bucketIndices(trees: BucketTreeNode[], value: string): number[] | null {
  for (const bucket of trees) {
    if (bucket.value === value) {
      return bucket.indices;
    }
    const nested = bucket.children ? bucketIndices(bucket.children, value) : null;
    if (nested !== null) {
      return nested;
    }
  }
  return null;
}

/** The grid rows for one selected bucket, in target order. */
export function rowsForBucket(
  rows: AlbumCardItem[],
  trees: BucketTreeNode[],
  bucket: BucketFilter | null
): AlbumCardItem[] {
  if (!bucket?.value) {
    return rows;
  }
  const indices = bucketIndices(trees, bucket.value);
  if (indices === null) {
    return rows;
  }
  return indices.map((index) => rows[index]).filter((row): row is AlbumCardItem => Boolean(row));
}
