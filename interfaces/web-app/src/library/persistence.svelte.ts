import { nav } from "../navigation.svelte.ts";
import { asPresetRef } from "./presets.ts";
import type { ViewState } from "./view.svelte.ts";
import type { BucketFilter, PersistedState, PresetUiState } from "../types.ts";

export const UI_STATE_KEY = "datamile.ui";

export interface UiStorage {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
}

export function browserStorage(): UiStorage | null {
  try {
    return typeof globalThis.localStorage === "undefined" ? null : globalThis.localStorage;
  } catch {
    return null;
  }
}

function sanitizeBucket(raw: unknown): BucketFilter | null {
  if (typeof raw !== "object" || raw === null || Array.isArray(raw)) {
    return null;
  }
  const record = raw as Record<string, unknown>;
  const group = typeof record.group === "string" || record.group === null ? record.group : null;
  const value = typeof record.value === "string" || record.value === null ? record.value : null;
  return { group, value };
}

function sanitizePresetState(raw: PresetUiState): PresetUiState {
  const savedGroup: unknown = raw.group;
  let group: string | null | undefined;
  if (typeof savedGroup === "string" || savedGroup === null) {
    group = savedGroup;
  } else if (savedGroup === undefined) {
    group = undefined;
  } else {
    group = null;
  }
  return {
    filter: raw.filter,
    order: raw.order,
    reverse: raw.reverse,
    group,
    bucket: sanitizeBucket(raw.bucket)
  };
}

function sanitizePresetStates(
  states: Record<string, PresetUiState> | undefined
): Record<string, PresetUiState> {
  if (!states) {
    return {};
  }
  const sanitized: Record<string, PresetUiState> = {};
  for (const [key, state] of Object.entries(states)) {
    if (typeof state !== "object" || state === null || Array.isArray(state)) {
      continue;
    }
    sanitized[key] = sanitizePresetState(state);
  }
  return sanitized;
}

function applyPersistedState(state: PersistedState, view: ViewState) {
  nav.activeTab = state.activeTab || "home";
  view.homeSubView = state.homeSubView === "cabinets" ? "cabinets" : "libraries";
  view.activeCabinet = asPresetRef(state.activeCabinet);
  view.activeLibrary = asPresetRef(state.activeLibrary);
  view.activePreset = asPresetRef(state.activePreset);
  view.presetStates = sanitizePresetStates(state.presetStates);
  view.isShaderEnabled = state.isShaderEnabled ?? true;
  view.sidebarWidth = state.sidebarWidth || 280;
}

function savedObject(view: ViewState): PersistedState {
  view.saveCurrentPresetState();
  return {
    activeTab: nav.activeTab,
    homeSubView: view.homeSubView,
    activeCabinet: view.activeCabinet,
    activeLibrary: view.activeLibrary,
    activePreset: view.activePreset,
    presetStates: $state.snapshot(view.presetStates),
    isShaderEnabled: view.isShaderEnabled,
    sidebarWidth: view.sidebarWidth
  };
}

function parsedState(raw: string | null): PersistedState | null {
  if (raw === null) {
    return null;
  }
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return null;
  }
  if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) {
    return null;
  }
  return parsed as PersistedState;
}

export function applySavedState(view: ViewState, storage: UiStorage | null = browserStorage()) {
  if (!storage) {
    return;
  }
  let raw: string | null;
  try {
    raw = storage.getItem(UI_STATE_KEY);
  } catch {
    // Browser storage can fail or be blocked. Keep the page defaults.
    return;
  }
  const state = parsedState(raw);
  if (!state) {
    return;
  }
  applyPersistedState(state, view);
}

export function persistState(view: ViewState, storage: UiStorage | null = browserStorage()) {
  if (!storage) {
    return;
  }
  const state = savedObject(view);
  try {
    storage.setItem(UI_STATE_KEY, JSON.stringify(state));
  } catch {
    // Browser storage can fail or be blocked. Keep the in-memory state active.
  }
}
