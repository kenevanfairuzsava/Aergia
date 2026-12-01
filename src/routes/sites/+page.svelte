<script lang="ts">
  import { invoke } from "@tauri-apps/api/core";
  import type { SiteSummary } from "$lib/bindings/SiteSummary";
  import type { AddSiteInput } from "$lib/bindings/AddSiteInput";

  // Proves the IPC contract (contracts/ipc/v1.md) end to end: calls the
  // mock-backed `list_sites`/`add_site` commands and renders their JSON.
  let sites = $state<SiteSummary[]>([]);
  let newSiteName = $state("");
  let newSiteUrl = $state("");
  let addSiteError = $state("");

  async function loadSites() {
    sites = await invoke<SiteSummary[]>("list_sites");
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
</script>

<h1>Sites</h1>

<ul class="site-list">
  {#each sites as site (site.id)}
    <li>#{site.id} {site.name} — {site.base_url}</li>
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
    padding: var(--space-2) var(--space-3);
    background-color: var(--color-surface);
    border: 1px solid var(--color-border);
    border-radius: var(--radius-sm);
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
