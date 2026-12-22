import type {
  AlbumCardItem,
  AlbumObjects,
  AlbumTags,
  BranchList,
  DropdownItem,
  GroupFilter,
  GrouperTreeNode,
  LogicWire,
  PresetDef,
  PresetMap,
  PresetRef,
  PresetUiState,
  SetExpr,
  ViewGroup,
  ViewRequest,
  ViewResponse,
  ViewRow,
  WsMessage
} from "../types.ts";

/** The branches the grid and the drawer read for every row. */
export const ROW_BRANCHES: BranchList = [["tags"], ["images"], ["objects"]];

export function emptyLogic(): LogicWire {
  return { filters: {}, groupers: {}, orders: {} };
}

/** The `logic` wire object from one frame, or `null` for other frames. */
export function logicFromMessage(message: WsMessage): LogicWire | null {
  if (message.type === "INIT" || message.type === "LOGIC_UPDATE") {
    return message.logic ?? null;
  }
  return null;
}

/** The `presets` map from one frame, or `null` for other frames. */
export function presetsFromMessage(message: WsMessage): PresetMap | null {
  if (message.type === "INIT" || message.type === "LOGIC_UPDATE") {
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

function allEntries(presets: PresetMap): PresetEntry[] {
  const entries: PresetEntry[] = [];
  for (const [role, names] of Object.entries(presets)) {
    for (const [name, def] of Object.entries(names)) {
      entries.push({ ref: [role, name], label: presetLabel(name, def), def });
    }
  }
  return entries;
}

/** The Presets a client selects from the top menu: those that are not a child. */
export function rootPresets(presets: PresetMap): PresetEntry[] {
  const childKeys = new Set<string>();
  for (const entry of allEntries(presets)) {
    for (const ref of entry.def?.presets ?? []) {
      childKeys.add(presetKey(ref));
    }
  }
  return allEntries(presets).filter((entry) => !childKeys.has(presetKey(entry.ref)));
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

export type MenuKind = "filters" | "orders" | "groupers";

/** The menu items of one Preset option list, in declared order. */
export function menuItems(
  logic: LogicWire,
  preset: PresetDef | null,
  kind: MenuKind
): DropdownItem[] {
  const names = preset?.[kind] ?? [];
  const defs = logic[kind] ?? {};
  return names.map((name) => ({ key: name, label: defs[name]?.label || name }));
}

/** The default UI state for one Preset. */
export function defaultPresetState(preset: PresetDef | null): PresetUiState {
  const groupers = preset?.groupers ?? [];
  return {
    filter: null,
    order: null,
    reverse: preset?.sequence?.reverse ?? false,
    grouper: groupers.length > 0 ? groupers[0] : null,
    group: null
  };
}

/** Fits a saved UI state to the Preset's declared option lists and the logic wire. */
export function normalizePresetState(
  logic: LogicWire,
  preset: PresetDef | null,
  state: PresetUiState | undefined
): PresetUiState {
  const base = defaultPresetState(preset);
  if (!state) {
    return base;
  }
  const filters = preset?.filters ?? [];
  const orders = preset?.orders ?? [];
  const groupers = preset?.groupers ?? [];
  const grouper = state.grouper && groupers.includes(state.grouper) ? state.grouper : base.grouper;
  const groups = grouper ? (logic.groupers[grouper]?.groups ?? []) : [];
  const group: GroupFilter | null =
    state.group?.key &&
    state.group.val &&
    state.group.key === grouper &&
    groups.includes(state.group.val)
      ? state.group
      : null;
  return {
    filter: state.filter && filters.includes(state.filter) ? state.filter : null,
    order: state.order && orders.includes(state.order) ? state.order : null,
    reverse: state.reverse ?? base.reverse,
    grouper,
    group
  };
}

/** One focused entity read: the whole entity object, no groupers. */
export function entityViewRequest(media: string, id: string): ViewRequest {
  return {
    set: { media, id },
    branches: [[]]
  };
}

/** Builds the one `POST /api/view` request for one screen. */
export function viewRequest(preset: PresetDef | null, state: PresetUiState): ViewRequest {
  let set: SetExpr = preset?.set ?? true;
  if (state.filter) {
    set = { and: [set, { filter: state.filter }] };
  }
  if (state.group?.key && state.group.val) {
    set = { and: [set, { grouper: state.group.key, group: state.group.val }] };
  }

  const presetSequence = preset?.sequence ?? { reverse: false };
  const order = state.order ?? presetSequence.order;
  const reverse = state.reverse ?? presetSequence.reverse ?? false;
  const request: ViewRequest = {
    set,
    sequence: order ? { order, reverse } : { reverse },
    branches: ROW_BRANCHES
  };
  if (state.grouper) {
    request.groupers = [state.grouper];
  }
  return request;
}

function textTag(tags: AlbumTags, key: string): string | undefined {
  const value = tags[key];
  return typeof value === "string" ? value : undefined;
}

/** The display title of one entity from its tags. */
export function entityTitle(tags: AlbumTags | undefined, fallback: string): string {
  const source = tags ?? {};
  return textTag(source, "album") ?? textTag(source, "title") ?? fallback;
}

/** The display artist of one entity from its tags. */
export function entityArtist(tags: AlbumTags | undefined, fallback: string): string {
  const source = tags ?? {};
  return textTag(source, "albumartist") ?? textTag(source, "artist") ?? fallback;
}

/** One View row as the grid card item. */
export function cardFromRow(row: ViewRow): AlbumCardItem {
  const tree = row.tree ?? {};
  const tags = (tree.tags ?? {}) as AlbumTags;
  const objects = (tree.objects ?? {}) as AlbumObjects;
  const info = objects.info ?? {};
  return {
    media: row.media,
    id: row.id,
    title: entityTitle(tags, row.id),
    artist: entityArtist(tags, ""),
    images: tree.images,
    total_discs: Number(info.total_discs) || 1,
    total_tracks: Number(info.total_tracks) || 0,
    duration_formatted: info.duration_formatted,
    virtual: info.virtual,
    tags,
    colors: objects.colors ?? null
  };
}

export function cardsFromView(response: ViewResponse): AlbumCardItem[] {
  return response.targets.map(cardFromRow);
}

function groupNode(group: ViewGroup): GrouperTreeNode {
  const children = group.groups?.map(groupNode);
  return {
    value: group.group,
    label: group.group,
    count: group.indices.length,
    children: children && children.length > 0 ? children : undefined
  };
}

/** The sidebar tree of one View response. */
export function groupTree(response: ViewResponse): GrouperTreeNode[] {
  return (response.groups ?? []).map(groupNode);
}

/** The rows one group names, in the response order. */
export function groupRows(response: ViewResponse, group: ViewGroup): ViewRow[] {
  return group.indices
    .map((index) => response.targets[index])
    .filter((row): row is ViewRow => Boolean(row));
}
