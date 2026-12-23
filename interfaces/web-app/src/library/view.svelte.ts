import { sync } from "./sync.svelte.ts";
import { collection } from "./collection.svelte.ts";
import { player } from "../modules/player.svelte.ts";
import { applyPersistedState, persistState } from "./persistence.svelte.ts";
import {
  bucketIndices,
  bucketTree,
  cardsFromView,
  containerChildren,
  normalizePresetState,
  presetAt,
  presetKey,
  presetLabel,
  presetsWithRole,
  rowsForBucket,
  viewRequest
} from "./presets.ts";
import { postView } from "../api.ts";
import type {
  AlbumCardItem,
  BucketFilter,
  BucketTreeNode,
  FullAlbum,
  PresetRef,
  PresetUiState,
  WsMessage
} from "../types.ts";

function presetSnapshot() {
  return { presets: collection.presets, facets: collection.facets };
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

  rows: AlbumCardItem[] = $state([]);
  allRows: AlbumCardItem[] = $state([]);
  buckets: BucketTreeNode[] = $state([]);
  viewVersion: number = $state(0);
  viewResetVersion: number = $state(0);

  activeFilter: string | null = $state(null);
  activeOrder: string | null = $state(null);
  activeReverse: boolean | null = $state(null);
  activeSidebarGrouper: string | null = $state(null);
  activeGroupFilter: BucketFilter = $state({ key: null, val: null });

  isShaderEnabled: boolean = $state(true);
  sidebarWidth: number = $state(280);
  isFocusInstant: boolean = $state(false);
  // Bumped on every focus change so a slow fetch cannot override a newer one.
  private focusSeq: number = 0;
  // Bumped on every View request so a slow answer cannot replace a newer one.
  private viewSeq: number = 0;

  constructor() {
    sync.addEventListener("open", () => {
      this.isConnected = true;
    });
    sync.addEventListener("close", () => {
      this.isConnected = false;
    });
    sync.addEventListener("message", (e: Event) => {
      this.handleMessage((e as CustomEvent<WsMessage>).detail);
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
    return this.isShaderEnabled && player.state !== "stop";
  }

  handleMessage(json: WsMessage) {
    if (json.type === "INIT") {
      if (json.ui_state) {
        applyPersistedState(json.ui_state, this);
      }
      this.validateAndNormalizePreset();
      this.refreshView(true);
    } else if (json.type === "LOGIC_UPDATE") {
      this.validateAndNormalizePreset();
      this.refreshView(false);
    } else if (json.type === "MEDIA_UPDATED") {
      if (this.focusedTarget) {
        const { media, id } = this.focusedTarget;
        const removed =
          media === json.media_type &&
          json.removed?.includes(id) &&
          (!json.updated || !json.updated[id]);

        if (removed) {
          this.focusedAlbum = null;
          this.focusedTarget = null;
        } else if (media === json.media_type && json.updated?.[id]) {
          collection.forgetEntity(media, id);
          collection.fetchEntity(media, id).then((data) => {
            if (data && this.focusedTarget?.media === media && this.focusedTarget?.id === id) {
              this.focusedAlbum = data;
            }
          });
        }
      }
      this.refreshView(false);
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
      grouper: this.activeSidebarGrouper,
      group: $state.snapshot(this.activeGroupFilter)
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
    this.activeSidebarGrouper = state.grouper ?? null;
    this.activeGroupFilter = state.group ?? { key: null, val: null };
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

  async refreshView(resetScroll: boolean = true) {
    if (!sync.isOpen) {
      return;
    }
    const seq = ++this.viewSeq;
    const request = viewRequest(collection.presets, this.activeDef, {
      filter: this.activeFilter,
      order: this.activeOrder,
      reverse: this.activeReverse,
      grouper: this.activeSidebarGrouper,
      group: this.activeGroupFilter
    });

    try {
      const response = await postView(request);
      if (seq !== this.viewSeq) {
        return;
      }
      const cards = cardsFromView(response);
      this.allRows = cards;
      collection.rememberCards(cards);
      this.buckets = bucketTree(response);
      this.reconcileGroupFilter();
      this.updateRows();
      this.viewVersion++;
      if (resetScroll) {
        this.viewResetVersion++;
      }
      this.isLoading = false;
    } catch (error) {
      if (seq !== this.viewSeq) {
        return;
      }
      console.error(error);
      this.allRows = [];
      this.rows = [];
      this.buckets = [];
      this.isLoading = false;
    }
  }

  private reconcileGroupFilter() {
    const { key, val } = this.activeGroupFilter;
    if (
      !key ||
      !val ||
      key !== this.activeSidebarGrouper ||
      bucketIndices(this.buckets, val) === null
    ) {
      this.activeGroupFilter = { key: null, val: null };
    }
  }

  private updateRows() {
    this.rows = rowsForBucket(this.allRows, this.buckets, this.activeGroupFilter);
  }

  toggleHomeSubView() {
    this.saveCurrentPresetState();
    this.homeSubView = this.homeSubView === "libraries" ? "cabinets" : "libraries";
    this.validateAndNormalizePreset();
    this.focusedAlbum = null;
    this.focusedTarget = null;
    this.refreshView(true);
    this.persistState();
  }

  selectLibrary(ref: PresetRef) {
    this.saveCurrentPresetState();
    this.homeSubView = "libraries";
    this.activeLibrary = ref;
    this.activePreset = ref;
    this.loadPresetState(ref);
    this.focusedAlbum = null;
    this.focusedTarget = null;
    this.refreshView(true);
    this.persistState();
  }

  selectCabinet(ref: PresetRef) {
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
    this.focusedAlbum = null;
    this.focusedTarget = null;
    this.refreshView(true);
    this.persistState();
  }

  selectShelf(ref: PresetRef) {
    this.saveCurrentPresetState();
    this.homeSubView = "cabinets";
    this.activePreset = ref;
    this.loadPresetState(ref);
    this.focusedAlbum = null;
    this.focusedTarget = null;
    this.refreshView(true);
    this.persistState();
  }

  setPresetFilter(key: string) {
    this.activeFilter = this.activeFilter === key ? null : key;
    this.activeGroupFilter = { key: null, val: null };
    this.focusedAlbum = null;
    this.focusedTarget = null;
    this.refreshView(true);
    this.persistState();
  }

  setPresetOrder(key: string) {
    this.activeOrder = this.activeOrder === key ? null : key;
    this.refreshView(true);
    this.persistState();
  }

  setCabinetOrder(key: string | null) {
    this.activeOrder = key;
    this.refreshView(true);
    this.persistState();
  }

  toggleSortOrder() {
    this.activeReverse = this.activeReverse === true ? false : true;
    this.refreshView(true);
    this.persistState();
  }

  setSidebarGrouper(key: string) {
    this.activeSidebarGrouper = key;
    this.activeGroupFilter = { key: null, val: null };
    this.focusedAlbum = null;
    this.focusedTarget = null;
    this.refreshView(true);
    this.persistState();
  }

  applyGroupFilter(value: string) {
    const key = this.activeSidebarGrouper;
    if (!key) {
      return;
    }
    if (this.activeGroupFilter.key === key && this.activeGroupFilter.val === value) {
      this.activeGroupFilter = { key: null, val: null };
    } else {
      this.activeGroupFilter = { key, val: value };
    }
    this.focusedAlbum = null;
    this.focusedTarget = null;
    this.updateRows();
    this.viewVersion++;
    this.viewResetVersion++;
    this.persistState();
  }

  async setFocus(row: { media: string; id: string }, instant: boolean = false) {
    if (this.focusedTarget?.media === row.media && this.focusedTarget?.id === row.id) {
      this.isFocusInstant = instant;
      return;
    }

    this.isFocusInstant = instant;
    const seq = ++this.focusSeq;
    this.focusedTarget = { media: row.media, id: row.id };

    const cached = collection.cachedEntity(row.media, row.id);
    if (cached) {
      this.focusedAlbum = cached;
      return;
    }

    const full = await collection.fetchEntity(row.media, row.id);
    if (seq === this.focusSeq) {
      this.focusedAlbum = full;
      if (!full) {
        this.focusedTarget = null;
      }
    }
  }

  closeFocus() {
    this.focusSeq += 1;
    this.focusedAlbum = null;
    this.focusedTarget = null;
    this.isFocusInstant = false;
  }

  toggleShader() {
    this.isShaderEnabled = !this.isShaderEnabled;
    this.persistState();
  }

  persistState() {
    persistState(this);
  }
}

export const view = new ViewState();
