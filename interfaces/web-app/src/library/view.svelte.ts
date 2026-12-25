import { SvelteMap, SvelteSet } from "svelte/reactivity";
import { sync } from "./sync.svelte.ts";
import { collection } from "./collection.svelte.ts";
import { player, applySession, applySessionDelta } from "../modules/player.svelte.ts";
import { browserStorage, persistState, type UiStorage } from "./persistence.svelte.ts";
import {
  bucketIndices,
  bucketTree,
  cardsFromView,
  containerChildren,
  coversViewRequest,
  focusViewRequest,
  normalizePresetState,
  presetAt,
  presetKey,
  presetLabel,
  presetsWithRole,
  queueViewRequest,
  rowsForBucket,
  targetKey,
  viewRequest
} from "./presets.ts";
import type {
  AlbumCardItem,
  BucketFilter,
  BucketTreeNode,
  FullAlbum,
  PresetRef,
  PresetUiState,
  ViewResponse,
  ViewRequest,
  ViewTarget,
  ViewTree,
  WsMessage
} from "../types.ts";

type ViewFrame = Extract<WsMessage, { type: "VIEW" }>;
type ViewDeltaFrame = Extract<WsMessage, { type: "VIEW_DELTA" }>;

enum TreeRank {
  Partial = 1,
  Projected = 2,
  WholeEntity = 3
}

enum RequestMode {
  Force,
  IfChanged
}

enum ScrollReset {
  Keep,
  Reset
}

function presetSnapshot() {
  return { presets: collection.presets, facets: collection.facets };
}

function documentFromFrame(frame: ViewFrame): ViewResponse {
  const document: ViewResponse = { targets: frame.targets };
  if (frame.trees !== undefined) {
    document.trees = frame.trees;
  }
  if (frame.buckets !== undefined) {
    document.buckets = frame.buckets;
  }
  return document;
}

function treeRank(tree: ViewTree): TreeRank {
  if (tree.id !== undefined && tree.location !== undefined) {
    return TreeRank.WholeEntity;
  }
  if (tree.tags !== undefined || tree.objects !== undefined || tree.images !== undefined) {
    return TreeRank.Projected;
  }
  return TreeRank.Partial;
}

function ownedAlbumIds(): string[] {
  const ids = new SvelteSet<string>();
  const collect = (owners: { media: string; id: string }[] | undefined) => {
    for (const owner of owners ?? []) {
      if (owner.media === "album") {
        ids.add(owner.id);
      }
    }
  };
  for (const item of player.queue) {
    collect(item.owners);
  }
  collect(player.currentOwners);
  return [...ids].sort();
}

export type SidebarMode = "libraries" | "cabinets";

export class ViewState {
  isLoading: boolean = $state(true);
  isConnected: boolean = $state(false);
  homeSubView: SidebarMode = $state("libraries");

  focusedAlbum: FullAlbum | null = $state(null);
  focusedTarget: { media: string; id: string } | null = $state(null);

  activePreset: PresetRef | null = $state(null);
  activeLibrary: PresetRef | null = $state(null);
  activeCabinet: PresetRef | null = $state(null);
  presetStates: Record<string, PresetUiState> = $state({});

  gridDocument: ViewResponse = $state({ targets: [] });
  focusDocument: ViewResponse = $state({ targets: [] });
  queueDocument: ViewResponse = $state({ targets: [] });
  coversDocument: ViewResponse = $state({ targets: [] });
  summary: SvelteMap<string, ViewTree> = new SvelteMap();
  rows: AlbumCardItem[] = $state([]);
  allRows: AlbumCardItem[] = $state([]);
  buckets: BucketTreeNode[] = $state([]);
  viewVersion: number = $state(0);
  viewResetVersion: number = $state(0);

  activeFilter: string | null = $state(null);
  activeOrder: string | null = $state(null);
  activeReverse: boolean | null = $state(null);
  activeSidebarGroup: string | null = $state(null);
  activeBucket: BucketFilter = $state({ group: null, value: null });

  isShaderEnabled: boolean = $state(true);
  sidebarWidth: number = $state(280);
  isFocusInstant: boolean = $state(false);
  private lastGridRequest: string = "";
  private lastFocusRequest: string = "";
  private lastQueueRequest: string = "";
  private lastCoversRequest: string = "";
  private pendingGridResetScroll: boolean = false;
  private readonly storage: () => UiStorage | null;

  constructor(storage: () => UiStorage | null = browserStorage) {
    this.storage = storage;
    sync.addEventListener("open", () => {
      this.isConnected = true;
    });
    sync.addEventListener("close", () => {
      this.isConnected = false;
    });
    sync.addEventListener("message", (e: Event) => {
      void this.handleMessage((e as CustomEvent<WsMessage>).detail);
    });
  }

  get activeDef() {
    return presetAt(collection.presets, this.activePreset);
  }

  get cabinetDef() {
    return presetAt(collection.presets, this.activeCabinet);
  }

  get isCabinetsMode(): boolean {
    return this.homeSubView === "cabinets";
  }

  get libraryPresets() {
    return presetsWithRole(collection.presets, "library");
  }

  get cabinetPresets() {
    return presetsWithRole(collection.presets, "cabinet");
  }

  get cabinetChildren() {
    return containerChildren(collection.presets, this.activeCabinet);
  }

  get activePresetLabel(): string {
    if (!this.activePreset) {
      return "";
    }
    return presetLabel(this.activePreset[1], this.activeDef);
  }

  get activeCabinetLabel(): string {
    if (!this.activeCabinet) {
      return "";
    }
    return presetLabel(this.activeCabinet[1], this.cabinetDef);
  }

  get isShaderActive() {
    return this.isShaderEnabled && player.hasMpd && !player.isStopped;
  }

  /** The best accepted tree for one Entity across the open Views. */
  entityTree(media: string, id: string): ViewTree | null {
    return this.summary.get(targetKey(media, id)) ?? null;
  }

  async handleMessage(json: WsMessage) {
    if (json.type === "INIT") {
      collection.applySnapshot(json);
      this.validateAndNormalizePreset();
      this.sendGridRequest(RequestMode.Force, ScrollReset.Reset);
      this.sendFocusRequest(RequestMode.Force);
      this.sendQueueRequest(RequestMode.Force);
      this.sendCoversRequest(RequestMode.Force);
    } else if (json.type === "CONFIG_UPDATE") {
      try {
        await collection.refreshSnapshot();
      } catch (error) {
        console.error(error);
        return;
      }
      this.validateAndNormalizePreset();
      this.filterRemovedMediaOwners();
      this.sendGridRequest(RequestMode.IfChanged, ScrollReset.Keep);
      this.sendFocusRequest(RequestMode.IfChanged);
      this.sendQueueRequest(RequestMode.IfChanged);
      this.sendCoversRequest(RequestMode.IfChanged);
    } else if (json.type === "VIEW") {
      this.handleViewFrame(json);
    } else if (json.type === "VIEW_DELTA") {
      this.handleViewDelta(json);
    } else if (json.type === "VIEW_ERROR") {
      console.error(json.error);
    } else if (json.type === "SESSIONS" || json.type === "SESSIONS_DELTA") {
      if (json.type === "SESSIONS") {
        applySession(json.mpd, json.revision);
      } else if (!applySessionDelta(json.base, json.revision, json.mpd)) {
        sync.close();
        return;
      }
      this.sendQueueRequest(RequestMode.IfChanged);
    }
  }

  private handleViewFrame(frame: ViewFrame) {
    const document = documentFromFrame(frame);
    if (frame.view === "grid") {
      this.gridDocument = document;
      this.applyGridDocument();
    } else if (frame.view === "focus") {
      this.focusDocument = document;
      this.syncFocusedAlbum();
      this.rebuildSummary();
    } else if (frame.view === "queue") {
      this.queueDocument = document;
      this.rebuildSummary();
    } else if (frame.view === "covers") {
      this.coversDocument = document;
      this.rebuildSummary();
    }
  }

  private handleViewDelta(delta: ViewDeltaFrame) {
    if (delta.view === "grid") {
      this.applyDocumentDelta(this.gridDocument, delta);
      this.applyGridDocument();
    } else if (delta.view === "focus") {
      this.applyDocumentDelta(this.focusDocument, delta);
      this.syncFocusedAlbum();
      this.rebuildSummary();
    } else if (delta.view === "queue") {
      this.applyDocumentDelta(this.queueDocument, delta);
      this.rebuildSummary();
    } else if (delta.view === "covers") {
      this.applyDocumentDelta(this.coversDocument, delta);
      this.rebuildSummary();
    }
  }

  private sendViewRequest(
    viewId: string,
    request: ViewRequest,
    mode: RequestMode,
    previous: string
  ): string | null {
    if (!sync.isReady) {
      return null;
    }
    const encoded = JSON.stringify(request);
    if (mode === RequestMode.IfChanged && encoded === previous) {
      return null;
    }
    sync.send({ type: "VIEW_REQUEST", view: viewId, ...request });
    return encoded;
  }

  private sendGridRequest(mode: RequestMode, resetScroll: ScrollReset) {
    const request = viewRequest(collection.presets, this.activeDef, {
      filter: this.activeFilter,
      order: this.activeOrder,
      reverse: this.activeReverse,
      group: this.activeSidebarGroup,
      bucket: this.activeBucket
    });
    const sent = this.sendViewRequest("grid", request, mode, this.lastGridRequest);
    if (sent === null) {
      return;
    }
    this.lastGridRequest = sent;
    if (resetScroll === ScrollReset.Reset) {
      this.pendingGridResetScroll = true;
    }
  }

  private sendFocusRequest(mode: RequestMode) {
    const request = focusViewRequest(
      this.focusedTarget?.media ?? null,
      this.focusedTarget?.id ?? null
    );
    const sent = this.sendViewRequest("focus", request, mode, this.lastFocusRequest);
    if (sent !== null) {
      this.lastFocusRequest = sent;
    }
  }

  private sendQueueRequest(mode: RequestMode) {
    const request = queueViewRequest(this.queueAlbumIds());
    const sent = this.sendViewRequest("queue", request, mode, this.lastQueueRequest);
    if (sent !== null) {
      this.lastQueueRequest = sent;
    }
  }

  private sendCoversRequest(mode: RequestMode) {
    const predicate = collection.media.includes("album") ? { media: "album" } : false;
    const request = coversViewRequest(predicate);
    const sent = this.sendViewRequest("covers", request, mode, this.lastCoversRequest);
    if (sent !== null) {
      this.lastCoversRequest = sent;
    }
  }

  private queueAlbumIds(): string[] {
    if (!collection.media.includes("album")) {
      return [];
    }
    return ownedAlbumIds();
  }

  private filterRemovedMediaOwners() {
    const target = this.focusedTarget;
    if (target && !collection.media.includes(target.media)) {
      this.focusedAlbum = null;
      this.focusedTarget = null;
      this.isFocusInstant = false;
    }
  }

  /** Replaces the grid request under the same id after a tab or shortcut change. */
  refreshGrid(resetScroll: ScrollReset = ScrollReset.Keep) {
    if (!sync.isReady) {
      return;
    }
    this.sendGridRequest(RequestMode.Force, resetScroll);
  }

  private applyDocumentDelta(document: ViewResponse, delta: ViewDeltaFrame) {
    if (delta.targets !== undefined) {
      this.replaceTargets(document, delta.targets);
    }
    if (delta.trees !== undefined) {
      this.applyTrees(document, delta.trees);
    }
    if (delta.buckets !== undefined) {
      document.buckets = delta.buckets;
    }
  }

  private replaceTargets(document: ViewResponse, targets: ViewTarget[]) {
    document.targets = targets;
    if (!document.trees) {
      return;
    }
    const allowed = new SvelteMap<string, SvelteSet<string>>();
    for (const target of targets) {
      let ids = allowed.get(target.media);
      if (!ids) {
        ids = new SvelteSet();
        allowed.set(target.media, ids);
      }
      ids.add(target.id);
    }
    for (const media of Object.keys(document.trees)) {
      const ids = allowed.get(media);
      const entries = document.trees[media];
      for (const id of Object.keys(entries)) {
        if (!ids || !ids.has(id)) {
          delete entries[id];
        }
      }
      if (Object.keys(entries).length === 0) {
        delete document.trees[media];
      }
    }
  }

  private applyTrees(document: ViewResponse, trees: NonNullable<ViewDeltaFrame["trees"]>) {
    if (Object.keys(trees).length === 0) {
      document.trees = {};
      return;
    }
    if (!document.trees) {
      document.trees = {};
    }
    for (const [media, entries] of Object.entries(trees)) {
      for (const [id, tree] of Object.entries(entries)) {
        this.applyTree(document, media, id, tree);
      }
    }
  }

  private applyTree(document: ViewResponse, media: string, id: string, tree: ViewTree | null) {
    if (!document.trees) {
      document.trees = {};
    }
    if (tree === null) {
      const mediaTrees = document.trees[media];
      if (mediaTrees) {
        delete mediaTrees[id];
        if (Object.keys(mediaTrees).length === 0) {
          delete document.trees[media];
        }
      }
      return;
    }
    const mediaTrees = document.trees[media] ?? {};
    mediaTrees[id] = tree;
    document.trees[media] = mediaTrees;
  }

  private applyGridDocument() {
    const cards = cardsFromView(this.gridDocument);
    this.allRows = cards;
    this.buckets = bucketTree(this.gridDocument);
    this.reconcileBucket();
    this.updateRows();
    this.viewVersion++;
    if (this.pendingGridResetScroll) {
      this.pendingGridResetScroll = false;
      this.viewResetVersion++;
    }
    this.isLoading = false;
    this.rebuildSummary();
  }

  private syncFocusedAlbum() {
    const target = this.focusedTarget;
    if (!target) {
      this.focusedAlbum = null;
      return;
    }
    const tree = this.focusDocument.trees?.[target.media]?.[target.id];
    this.focusedAlbum = tree ? ({ [target.media]: tree } as FullAlbum) : null;
  }

  private rebuildSummary() {
    const entries = new SvelteMap<string, ViewTree>();
    const ranks = new SvelteMap<string, number>();
    for (const document of [
      this.gridDocument,
      this.focusDocument,
      this.queueDocument,
      this.coversDocument
    ]) {
      if (!document.trees) {
        continue;
      }
      for (const [media, byId] of Object.entries(document.trees)) {
        for (const [id, tree] of Object.entries(byId)) {
          const key = targetKey(media, id);
          const rank = treeRank(tree);
          if (rank > (ranks.get(key) ?? TreeRank.Partial)) {
            entries.set(key, tree);
            ranks.set(key, rank);
          }
        }
      }
    }
    this.summary.clear();
    for (const [key, tree] of entries) {
      this.summary.set(key, tree);
    }
  }

  saveCurrentPresetState() {
    if (!this.activePreset) {
      return;
    }
    this.presetStates[presetKey(this.activePreset)] = {
      filter: this.activeFilter,
      order: this.activeOrder,
      reverse: this.activeReverse,
      group: this.activeSidebarGroup,
      bucket: $state.snapshot(this.activeBucket)
    };
  }

  loadPresetState(ref: PresetRef) {
    const key = presetKey(ref);
    const preset = presetAt(collection.presets, ref);
    const ordersOverride =
      this.homeSubView === "cabinets"
        ? (this.cabinetDef?.presets ?? [])
            .filter((child) => child[0] === "order")
            .map((child) => child[1])
        : undefined;
    const state = normalizePresetState(
      presetSnapshot(),
      preset,
      this.presetStates[key],
      ordersOverride
    );
    this.presetStates[key] = state;
    this.applyPresetState(state);
  }

  applyPresetState(state: PresetUiState) {
    this.activeFilter = state.filter ?? null;
    this.activeOrder = state.order ?? null;
    this.activeReverse = state.reverse ?? null;
    this.activeSidebarGroup = state.group ?? null;
    this.activeBucket = state.bucket ?? { group: null, value: null };
  }

  resetSelections() {
    this.applyPresetState(normalizePresetState(presetSnapshot(), null, undefined));
  }

  validateAndNormalizePreset() {
    if (this.homeSubView === "cabinets") {
      this.validateCabinet();
      return;
    }
    this.validateLibrary();
  }

  private validateLibrary() {
    const libraries = this.libraryPresets;
    const current = this.activeLibrary;
    const valid =
      current !== null && libraries.some((entry) => presetKey(entry.ref) === presetKey(current));
    if (!valid) {
      this.activeLibrary = libraries[0]?.ref ?? null;
    }
    this.activePreset = this.activeLibrary;
    if (this.activePreset) {
      this.loadPresetState(this.activePreset);
    } else {
      this.resetSelections();
    }
  }

  private validateCabinet() {
    const cabinets = this.cabinetPresets;
    const currentCabinet = this.activeCabinet;
    const validCabinet =
      currentCabinet !== null &&
      cabinets.some((entry) => presetKey(entry.ref) === presetKey(currentCabinet));
    if (!validCabinet) {
      this.activeCabinet = cabinets[0]?.ref ?? null;
    }

    const children = this.cabinetChildren;
    const currentShelf = this.activePreset;
    const validShelf =
      currentShelf !== null &&
      children.some((entry) => presetKey(entry.ref) === presetKey(currentShelf));
    if (!validShelf) {
      this.activePreset = children[0]?.ref ?? null;
    }

    if (this.activePreset) {
      this.loadPresetState(this.activePreset);
    } else {
      this.resetSelections();
    }
  }

  private reconcileBucket() {
    const { group, value } = this.activeBucket;
    if (
      !group ||
      !value ||
      group !== this.activeSidebarGroup ||
      bucketIndices(this.buckets, value) === null
    ) {
      this.activeBucket = { group: null, value: null };
    }
  }

  private updateRows() {
    this.rows = rowsForBucket(this.allRows, this.buckets, this.activeBucket);
  }

  toggleHomeSubView() {
    if (!sync.isReady) {
      return;
    }
    this.saveCurrentPresetState();
    this.homeSubView = this.homeSubView === "libraries" ? "cabinets" : "libraries";
    this.validateAndNormalizePreset();
    this.closeFocus();
    this.refreshGrid(ScrollReset.Reset);
    this.persistState();
  }

  selectLibrary(ref: PresetRef) {
    if (!sync.isReady) {
      return;
    }
    this.saveCurrentPresetState();
    this.homeSubView = "libraries";
    this.activeLibrary = ref;
    this.activePreset = ref;
    this.loadPresetState(ref);
    this.closeFocus();
    this.refreshGrid(ScrollReset.Reset);
    this.persistState();
  }

  selectCabinet(ref: PresetRef) {
    if (!sync.isReady) {
      return;
    }
    this.saveCurrentPresetState();
    const sameCabinet =
      this.activeCabinet !== null && presetKey(this.activeCabinet) === presetKey(ref);
    this.homeSubView = "cabinets";
    this.activeCabinet = ref;

    const children = this.cabinetChildren;
    const currentShelf = this.activePreset;
    const keepShelf =
      sameCabinet &&
      currentShelf !== null &&
      children.some((entry) => presetKey(entry.ref) === presetKey(currentShelf));
    if (!keepShelf) {
      this.activePreset = children[0]?.ref ?? null;
    }

    if (this.activePreset) {
      this.loadPresetState(this.activePreset);
    } else {
      this.resetSelections();
    }
    this.closeFocus();
    this.refreshGrid(ScrollReset.Reset);
    this.persistState();
  }

  selectShelf(ref: PresetRef) {
    if (!sync.isReady) {
      return;
    }
    this.saveCurrentPresetState();
    this.homeSubView = "cabinets";
    this.activePreset = ref;
    this.loadPresetState(ref);
    this.closeFocus();
    this.refreshGrid(ScrollReset.Reset);
    this.persistState();
  }

  setPresetFilter(key: string) {
    if (!sync.isReady) {
      return;
    }
    this.activeFilter = this.activeFilter === key ? null : key;
    this.activeBucket = { group: null, value: null };
    this.closeFocus();
    this.refreshGrid(ScrollReset.Reset);
    this.persistState();
  }

  setPresetOrder(key: string) {
    if (!sync.isReady) {
      return;
    }
    this.activeOrder = this.activeOrder === key ? null : key;
    this.refreshGrid(ScrollReset.Reset);
    this.persistState();
  }

  setCabinetOrder(key: string | null) {
    if (!sync.isReady) {
      return;
    }
    this.activeOrder = key;
    this.refreshGrid(ScrollReset.Reset);
    this.persistState();
  }

  toggleSortOrder() {
    if (!sync.isReady) {
      return;
    }
    this.activeReverse = this.activeReverse === true ? false : true;
    this.refreshGrid(ScrollReset.Reset);
    this.persistState();
  }

  setSidebarGroup(key: string) {
    if (!sync.isReady) {
      return;
    }
    this.activeSidebarGroup = key;
    this.activeBucket = { group: null, value: null };
    this.closeFocus();
    this.refreshGrid(ScrollReset.Reset);
    this.persistState();
  }

  applyBucket(value: string) {
    if (!sync.isReady) {
      return;
    }
    const group = this.activeSidebarGroup;
    if (!group) {
      return;
    }
    if (this.activeBucket.group === group && this.activeBucket.value === value) {
      this.activeBucket = { group: null, value: null };
    } else {
      this.activeBucket = { group, value };
    }
    this.closeFocus();
    this.updateRows();
    this.viewVersion++;
    this.viewResetVersion++;
    this.persistState();
  }

  async setFocus(row: { media: string; id: string }, instant: boolean = false) {
    if (!sync.isReady) {
      return;
    }
    if (this.focusedTarget?.media === row.media && this.focusedTarget?.id === row.id) {
      this.isFocusInstant = instant;
      return;
    }

    this.isFocusInstant = instant;
    this.focusedTarget = { media: row.media, id: row.id };
    this.focusedAlbum = null;
    this.sendFocusRequest(RequestMode.Force);
  }

  closeFocus() {
    if (!sync.isReady) {
      return;
    }
    this.focusedAlbum = null;
    this.focusedTarget = null;
    this.isFocusInstant = false;
    this.sendFocusRequest(RequestMode.IfChanged);
  }

  toggleShader() {
    if (!sync.isReady) {
      return;
    }
    this.isShaderEnabled = !this.isShaderEnabled;
    this.persistState();
  }

  persistState() {
    persistState(this, this.storage());
  }
}

export const view = new ViewState();
