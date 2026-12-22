<script lang="ts">
import { SvelteSet } from "svelte/reactivity";
import { view } from "../../library/view.svelte.ts";
import { collection } from "../../library/collection.svelte.ts";
import { menuItems, presetKey } from "../../library/presets.ts";
import type { GrouperTreeNode, PresetRef } from "../../types.ts";

let isPresetMenuOpen = $state(false);
let isCabinetMenuOpen = $state(false);
let isFilterMenuOpen = $state(false);
let isSortMenuOpen = $state(false);
let isGroupMenuOpen = $state(false);
const expandedNodes = new SvelteSet<string>();

let isCabinetsMode = $derived(view.isCabinetsMode);
let libraries = $derived(view.libraryPresets);
let cabinets = $derived(view.cabinetPresets);
let shelves = $derived(view.cabinetChildren);
let activeDef = $derived(view.activeDef);
let cabinetDef = $derived(view.cabinetDef);

let filterItems = $derived(isCabinetsMode ? [] : menuItems(collection.logic, activeDef, "filters"));
let grouperItems = $derived(
  isCabinetsMode ? [] : menuItems(collection.logic, activeDef, "groupers")
);
let orderItems = $derived(
  isCabinetsMode
    ? menuItems(collection.logic, cabinetDef, "orders")
    : menuItems(collection.logic, activeDef, "orders")
);

let presetLabel = $derived(view.activePresetLabel);
let cabinetLabel = $derived(view.activeCabinetLabel);
let filterLabel = $derived(
  view.activeFilter
    ? (filterItems.find((item) => item.key === view.activeFilter)?.label ?? view.activeFilter)
    : "Filter"
);
let groupLabel = $derived(
  view.activeSidebarGrouper
    ? (grouperItems.find((item) => item.key === view.activeSidebarGrouper)?.label ??
        view.activeSidebarGrouper)
    : ""
);
let sortLabel = $derived(
  view.activeOrder
    ? (orderItems.find((item) => item.key === view.activeOrder)?.label ?? view.activeOrder)
    : isCabinetsMode
      ? "Original"
      : activeDef?.sequence?.order
        ? (collection.logic.orders[activeDef.sequence.order]?.label ?? activeDef.sequence.order)
        : "Default"
);

let isReverse = $derived(view.activeReverse);
let items = $derived(view.groups);

function toggleSubView() {
  view.toggleHomeSubView();
}

function selectLibrary(ref: PresetRef) {
  view.selectLibrary(ref);
  document.getElementById("preset-menu")?.hidePopover();
}

function selectCabinet(ref: PresetRef) {
  view.selectCabinet(ref);
  document.getElementById("cabinet-menu")?.hidePopover();
}

function selectShelf(ref: PresetRef) {
  view.selectShelf(ref);
}

function selectFilter(key: string) {
  view.setPresetFilter(key);
  document.getElementById("filter-menu")?.hidePopover();
}

function selectGrouper(key: string) {
  view.setSidebarGrouper(key);
  document.getElementById("group-menu")?.hidePopover();
}

function selectOrder(key: string) {
  view.setPresetOrder(key);
  document.getElementById("sort-menu")?.hidePopover();
}

function selectCabinetOrder(key: string | null) {
  view.setCabinetOrder(key);
  document.getElementById("sort-menu")?.hidePopover();
}

function selectOrderItem(key: string) {
  if (isCabinetsMode) {
    selectCabinetOrder(key);
  } else {
    selectOrder(key);
  }
}

function toggleDirection() {
  view.toggleSortOrder();
}

function toggleExpand(value: string) {
  if (expandedNodes.has(value)) {
    expandedNodes.delete(value);
  } else {
    expandedNodes.add(value);
  }
}
</script>

{#snippet TreeNode(item: GrouperTreeNode, idPrefix: string, depth: number)}
  {@const hasChildren = Boolean(item.children && item.children.length > 0)}
  {@const isExpanded = expandedNodes.has(item.value)}
  {@const activeGrouper = view.activeSidebarGrouper}
  {@const currentFilterVal =
    Boolean(activeGrouper) && view.activeGroupFilter.key === activeGrouper
      ? view.activeGroupFilter.val
      : null}
  {@const isActive = currentFilterVal !== null && currentFilterVal === item.value}

  <div class="v-tree-node">
    <div class="v-tree-row" class:active={isActive} style:padding-left="{depth * 8}px">
      <button
        type="button"
        id="sidebar-item-{idPrefix}"
        class="v-sidebar-item"
        class:active={isActive}
        onclick={() => view.applyGroupFilter(item.value)}
      >
        <span class="v-truncate label" title={item.label}>{item.label}</span>
        {#if item.sublabel}
          <span class="sublabel">{item.sublabel}</span>
        {/if}
      </button>

      {#if hasChildren}
        <button
          type="button"
          class="v-tree-toggle"
          class:active={isActive}
          onclick={() => toggleExpand(item.value)}
          title={isExpanded ? "Collapse" : "Expand"}
        >
          <span class="icon tree-icon">{isExpanded ? "arrow_drop_up" : "arrow_drop_down"}</span>
        </button>
      {/if}
    </div>

    {#if hasChildren && isExpanded}
      <div class="v-tree-children">
        {#each item.children as child, childIdx (child.value || child.label || childIdx)}
          {@render TreeNode(child, `${idPrefix}-${childIdx}`, depth + 1)}
        {/each}
      </div>
    {/if}
  </div>
{/snippet}

<div class="v-sidebar-container">
  <div class="v-sidebar-controls">
    <div class="v-control-row">
      <button
        type="button"
        class="v-btn-icon v-sidebar-button"
        onclick={toggleSubView}
        title={isCabinetsMode ? "Cabinets" : "Libraries"}
      >
        <span class="icon">{isCabinetsMode ? "shelves" : "auto_stories"}</span>
      </button>

      {#if isCabinetsMode}
        {#if cabinets.length > 0}
          <div class="v-button-wrapper v-flex-grow">
            <button
              type="button"
              class="v-btn-icon v-sidebar-button v-btn-menu"
              popovertarget="cabinet-menu"
              title="Cabinet"
              class:active={isCabinetMenuOpen}
            >
              <span class="v-truncate btn-label iconless">{cabinetLabel}</span>
              <span class="icon end-icon"
                >{isCabinetMenuOpen ? "arrow_drop_up" : "arrow_drop_down"}</span
              >
            </button>

            <div
              id="cabinet-menu"
              class="v-menu"
              popover="auto"
              ontoggle={(e) => {
                isCabinetMenuOpen = e.newState === "open";
              }}
            >
              {#each cabinets as entry (presetKey(entry.ref))}
                <button
                  type="button"
                  class="v-menu-item"
                  class:selected={view.activeCabinet !== null &&
                    presetKey(view.activeCabinet) === presetKey(entry.ref)}
                  onclick={() => selectCabinet(entry.ref)}
                >
                  {entry.label}
                </button>
              {/each}
            </div>
          </div>
        {/if}
      {:else}
        <div class="v-button-wrapper v-flex-grow">
          <button
            type="button"
            class="v-btn-icon v-sidebar-button v-btn-menu"
            popovertarget="preset-menu"
            title="Library"
            class:active={isPresetMenuOpen}
          >
            <span class="v-truncate btn-label iconless">{presetLabel}</span>
            <span class="icon end-icon"
              >{isPresetMenuOpen ? "arrow_drop_up" : "arrow_drop_down"}</span
            >
          </button>

          <div
            id="preset-menu"
            class="v-menu"
            popover="auto"
            ontoggle={(e) => {
              isPresetMenuOpen = e.newState === "open";
            }}
          >
            {#each libraries as entry (presetKey(entry.ref))}
              <button
                type="button"
                class="v-menu-item"
                class:selected={view.activePreset !== null &&
                  presetKey(view.activePreset) === presetKey(entry.ref)}
                onclick={() => selectLibrary(entry.ref)}
              >
                {entry.label}
              </button>
            {/each}
          </div>
        </div>
      {/if}
    </div>

    {#if filterItems.length > 0}
      <div class="v-control-row">
        <div class="v-button-wrapper v-flex-grow">
          <button
            type="button"
            class="v-btn-icon v-sidebar-button v-btn-menu"
            popovertarget="filter-menu"
            title="Filter"
            class:active={isFilterMenuOpen}
          >
            <span class="icon start-icon">texture</span>
            <span class="v-truncate btn-label">{filterLabel}</span>
            <span class="icon end-icon"
              >{isFilterMenuOpen ? "arrow_drop_up" : "arrow_drop_down"}</span
            >
          </button>

          <div
            id="filter-menu"
            class="v-menu"
            popover="auto"
            ontoggle={(e) => {
              isFilterMenuOpen = e.newState === "open";
            }}
          >
            {#each filterItems as { key, label } (key)}
              <button
                type="button"
                class="v-menu-item"
                class:selected={view.activeFilter === key}
                onclick={() => selectFilter(key)}
              >
                {label}
              </button>
            {/each}
          </div>
        </div>
      </div>
    {/if}

    {#if grouperItems.length > 0}
      <div class="v-control-row">
        <div class="v-button-wrapper v-flex-grow">
          <button
            type="button"
            class="v-btn-icon v-sidebar-button v-btn-menu"
            popovertarget="group-menu"
            title="Group By"
            class:active={isGroupMenuOpen}
          >
            <span class="icon start-icon">stack_group</span>
            <span class="v-truncate btn-label">{groupLabel}</span>
            <span class="icon end-icon"
              >{isGroupMenuOpen ? "arrow_drop_up" : "arrow_drop_down"}</span
            >
          </button>

          <div
            id="group-menu"
            class="v-menu"
            popover="auto"
            ontoggle={(e) => {
              isGroupMenuOpen = e.newState === "open";
            }}
          >
            {#each grouperItems as { key, label } (key)}
              <button
                type="button"
                class="v-menu-item"
                class:selected={view.activeSidebarGrouper === key}
                onclick={() => selectGrouper(key)}
              >
                {label}
              </button>
            {/each}
          </div>
        </div>
      </div>
    {/if}

    {#if orderItems.length > 0}
      <div class="v-control-row">
        <div class="v-button-wrapper v-flex-grow">
          <button
            type="button"
            class="v-btn-icon v-sidebar-button v-btn-menu"
            popovertarget="sort-menu"
            title="Sort By"
            class:active={isSortMenuOpen}
          >
            <span class="icon start-icon">swap_vert</span>
            <span class="v-truncate btn-label">{sortLabel}</span>
            <span class="icon end-icon">{isSortMenuOpen ? "arrow_drop_up" : "arrow_drop_down"}</span
            >
          </button>

          <div
            id="sort-menu"
            class="v-menu"
            popover="auto"
            ontoggle={(e) => {
              isSortMenuOpen = e.newState === "open";
            }}
          >
            {#if isCabinetsMode}
              <button
                type="button"
                class="v-menu-item"
                class:selected={view.activeOrder === null}
                onclick={() => selectCabinetOrder(null)}
              >
                Original
              </button>
            {/if}
            {#each orderItems as { key, label } (key)}
              <button
                type="button"
                class="v-menu-item"
                class:selected={view.activeOrder === key}
                onclick={() => selectOrderItem(key)}
              >
                {label}
              </button>
            {/each}
          </div>
        </div>

        <button
          type="button"
          class="v-btn-icon v-sidebar-button"
          onclick={toggleDirection}
          title={isReverse ? "Reverse Order" : "Default Order"}
        >
          <span class="icon order-arrow" class:mirrored={isReverse}>arrow_shape_up_stack</span>
        </button>
      </div>
    {/if}
  </div>

  <div class="v-sidebar-body">
    <div class="v-sidebar-scroll">
      {#if isCabinetsMode}
        {#each shelves as shelf (presetKey(shelf.ref))}
          <button
            type="button"
            class="v-sidebar-item"
            class:active={view.activePreset !== null &&
              presetKey(view.activePreset) === presetKey(shelf.ref)}
            onclick={() => selectShelf(shelf.ref)}
          >
            <span class="v-truncate label" title={shelf.label}>{shelf.label}</span>
          </button>
        {/each}
      {:else}
        {#each items as item, i (item.value || item.label || i)}
          {@render TreeNode(item, String(i), 0)}
        {/each}
      {/if}
    </div>
  </div>
</div>

<style>
.order-arrow {
  font-size: 22px;
}

.order-arrow.mirrored {
  transform: scaleY(-1);
}
</style>
