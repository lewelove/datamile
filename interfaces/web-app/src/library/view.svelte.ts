import { sync } from "./sync.svelte.ts";
import { collection } from "./collection.svelte.ts";
import { player } from "../modules/player.svelte.ts";
import { applyPersistedState, persistState } from "./persistence.svelte.ts";
import {
  cardsFromView,
  containerChildren,
  groupTree,
  normalizePresetState,
  presetAt,
  presetKey,
  presetLabel,
  rootPresets,
  viewRequest
} from "./presets.ts";
import { postView } from "../api.ts";
import type {
  AlbumCardItem,
  FullAlbum,
  GroupFilter,
  GrouperTreeNode,
  PresetRef,
  PresetUiState,
  WsMessage
} from "../types.ts";

export class ViewState {
  isLoading: boolean = $state(true);
  isConnected: boolean = $state(false);

  focusedAlbum: FullAlbum | null = $state(null);
  focusedTarget: { media: string; id: string } | null = $state(null);

  activePreset: PresetRef | null = $state(null);
  presetStates: Record<string, PresetUiState> = $state({});

  rows: AlbumCardItem[] = $state([]);
  groups: GrouperTreeNode[] = $state([]);
  viewVersion: number = $state(0);
  viewResetVersion: number = $state(0);

  activeFilter: string | null = $state(null);
  activeOrder: string | null = $state(null);
  activeReverse: boolean = $state(false);
  activeSidebarGrouper: string | null = $state(null);
  activeGroupFilter: GroupFilter = $state({ key: null, val: null });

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

  get presetRoots() {
    return rootPresets(collection.presets);
  }

  get presetChildren() {
    return containerChildren(collection.presets, this.activePreset);
  }

  get activePresetLabel(): string {
    if (!this.activePreset) {
      return "";
    }
    return presetLabel(this.activePreset[1], this.activeDef);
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
    const state = normalizePresetState(collection.logic, preset, this.presetStates[key]);
    this.presetStates[key] = state;
    this.applyPresetState(state);
  }

  applyPresetState(state: PresetUiState) {
    this.activeFilter = state.filter ?? null;
    this.activeOrder = state.order ?? null;
    this.activeReverse = state.reverse ?? false;
    this.activeSidebarGrouper = state.grouper ?? null;
    this.activeGroupFilter = state.group ?? { key: null, val: null };
  }

  resetSelections() {
    this.applyPresetState(normalizePresetState(collection.logic, null, undefined));
  }

  validateAndNormalizePreset() {
    const current = this.activePreset;
    if (current && presetAt(collection.presets, current)) {
      this.loadPresetState(current);
      return;
    }
    const first = rootPresets(collection.presets)[0] ?? null;
    this.activePreset = first ? first.ref : null;
    if (first) {
      this.loadPresetState(first.ref);
    } else {
      this.resetSelections();
    }
  }

  async refreshView(resetScroll: boolean = true) {
    if (!sync.isOpen) {
      return;
    }
    const seq = ++this.viewSeq;
    const request = viewRequest(this.activeDef, {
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
      this.rows = cardsFromView(response);
      this.groups = groupTree(response);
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
      this.rows = [];
      this.groups = [];
      this.isLoading = false;
    }
  }

  selectPreset(ref: PresetRef) {
    this.saveCurrentPresetState();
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

  toggleSortOrder() {
    this.activeReverse = !this.activeReverse;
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
    this.refreshView(true);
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
