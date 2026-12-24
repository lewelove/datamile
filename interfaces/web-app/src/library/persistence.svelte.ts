import { nav } from "../navigation.svelte.ts";
import { asPresetRef } from "./presets.ts";
import type { ViewState } from "./view.svelte.ts";
import type { BucketFilter, PersistedState, PresetUiState } from "../types.ts";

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
    sanitized[key] = sanitizePresetState(state);
  }
  return sanitized;
}

export function applyPersistedState(state: PersistedState, view: ViewState) {
  nav.activeTab = state.activeTab || "home";
  view.homeSubView = state.homeSubView === "cabinets" ? "cabinets" : "libraries";
  view.activeCabinet = asPresetRef(state.activeCabinet);
  view.activeLibrary = asPresetRef(state.activeLibrary);
  view.activePreset = asPresetRef(state.activePreset);
  view.presetStates = sanitizePresetStates(state.presetStates);
  view.isShaderEnabled = state.isShaderEnabled ?? true;
  view.sidebarWidth = state.sidebarWidth || 280;
}

export function persistState(view: ViewState) {
  view.saveCurrentPresetState();
  fetch("/api/state", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({
      activeTab: nav.activeTab,
      homeSubView: view.homeSubView,
      activeCabinet: view.activeCabinet,
      activeLibrary: view.activeLibrary,
      activePreset: view.activePreset,
      presetStates: $state.snapshot(view.presetStates),
      isShaderEnabled: view.isShaderEnabled,
      sidebarWidth: view.sidebarWidth
    })
  }).catch((err) => console.error(err));
}
