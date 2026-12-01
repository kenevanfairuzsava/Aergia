<script lang="ts">
  import { invoke } from "@tauri-apps/api/core";
  import type { SiteSummary } from "$lib/bindings/SiteSummary";
  import type { AddSiteInput } from "$lib/bindings/AddSiteInput";
  import type { AllowlistEntryView } from "$lib/bindings/AllowlistEntryView";
  import type { SetAllowlistEntryInput } from "$lib/bindings/SetAllowlistEntryInput";

  // Proves the IPC contract (contracts/ipc/v1.md) end to end: calls the
  // mock-backed `list_sites`/`add_site` commands and renders their JSON.
  let sites = $state<SiteSummary[]>([]);
  let allowlist = $state<AllowlistEntryView[]>([]);
  let newSiteName = $state("");
  let newSiteUrl = $state("");
  let addSiteError = $state("");

  async function loadSites() {
    sites = await invoke<SiteSummary[]>("list_sites");
  }

  async function loadAllowlist() {
    allowlist = await invoke<AllowlistEntryView[]>("list_allowlist");
  }

  function isAllowed(siteId: number): boolean {
    return allowlist.find((e) => e.site_id === siteId)?.enabled ?? false;
  }

  async function toggleAllowed(siteId: number, enabled: boolean) {
    const input: SetAllowlistEntryInput = { site_id: siteId, enabled };
    await invoke<AllowlistEntryView>("set_allowlist_entry", { input });
    await loadAllowlist();
  }

  async function addSite(event: Event) {
    event.preventDefault();
    addSiteError = "";
    const input: AddSiteInput = { name: newSiteName, base_url: newSiteUrl };
    try {
      await invoke<SiteSummary>("add_site", { input });
      newSiteName = "";
      newSiteUrl = "";
      await loadSites();
    } catch (err) {
      addSiteError = String(err);
    }
  }

  loadSites();
  loadAllowlist();
</script>

<h1>Sites</h1>

<ul class="site-list">
  {#each sites as site (site.id)}
    <li>
      <span>#{site.id} {site.name} — {site.base_url}</span>
      <label class="allow-toggle">
        <input
          type="checkbox"
          checked={isAllowed(site.id)}
          onchange={(e) => toggleAllowed(site.id, e.currentTarget.checked)}
        />
        Allowed to automate
      </label>
    </li>
  {/each}
</ul>

<form class="add-site" onsubmit={addSite}>
  <input placeholder="Site name" bind:value={newSiteName} />
  <input placeholder="https://..." bind:value={newSiteUrl} />
  <button type="submit">Add site</button>
</form>
{#if addSiteError}
  <p class="error">{addSiteError}</p>
{/if}

<style>
  .site-list {
    list-style: none;
    margin: 0 0 var(--space-4);
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
  }

  .site-list li {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-3);
    padding: var(--space-2) var(--space-3);
    background-color: var(--color-surface);
    border: 1px solid var(--color-border);
    border-radius: var(--radius-sm);
  }

  .allow-toggle {
    display: flex;
    align-items: center;
    gap: var(--space-1);
    font-size: 0.9em;
    color: var(--color-text-muted);
    white-space: nowrap;
  }

  .add-site {
    display: flex;
    gap: var(--space-2);
  }

  input,
  button {
    border-radius: var(--radius-sm);
    border: 1px solid var(--color-border);
    padding: var(--space-2) var(--space-3);
    font-size: 1em;
    font-family: inherit;
    color: var(--color-text);
    background-color: var(--color-surface);
  }

  button {
    cursor: pointer;
    background-color: var(--color-accent);
    color: var(--color-surface);
    border-color: var(--color-accent);
  }

  button:hover {
    background-color: var(--color-accent-hover);
  }

  .error {
    color: var(--color-danger);
  }
</style>
