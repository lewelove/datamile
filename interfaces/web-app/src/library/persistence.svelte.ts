import { nav } from "../navigation.svelte.ts";
import { asPresetRef } from "./presets.ts";
import type { ViewState } from "./view.svelte.ts";
import type { PersistedState } from "../types.ts";

export function applyPersistedState(state: PersistedState, view: ViewState) {
  nav.activeTab = state.activeTab || "home";
  view.homeSubView = state.homeSubView === "cabinets" ? "cabinets" : "libraries";
  view.activeCabinet = asPresetRef(state.activeCabinet);
  view.activeLibrary = asPresetRef(state.activeLibrary);
  view.activePreset = asPresetRef(state.activePreset);
  view.presetStates = state.presetStates || {};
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
