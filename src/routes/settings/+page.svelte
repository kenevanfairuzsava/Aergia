<script lang="ts">
  import { invoke } from "@tauri-apps/api/core";
  import type { SiteSummary } from "$lib/bindings/SiteSummary";
  import type { AccountSummary } from "$lib/bindings/AccountSummary";

  // T30: a "profile" is just an account -- every site/account the user
  // has already configured (T08/T10) is a candidate, no separate
  // profile-data table.
  let sites = $state<SiteSummary[]>([]);
  let accounts = $state<AccountSummary[]>([]);
  let activeProfileId = $state<number | null>(null);
  let loaded = $state(false);

  function siteName(siteId: number): string {
    return sites.find((s) => s.id === siteId)?.name ?? `#${siteId}`;
  }

  function profileLabel(account: AccountSummary): string {
    return `${siteName(account.site_id)} — ${account.label} (${account.username})`;
  }

  async function loadAll() {
    sites = await invoke<SiteSummary[]>("list_sites");
    accounts = await invoke<AccountSummary[]>("list_all_accounts");
    activeProfileId = await invoke<number | null>("get_active_profile");
    loaded = true;
  }

  async function selectProfile(value: string) {
    const accountId = value === "" ? null : Number(value);
    await invoke("set_active_profile", { accountId });
    activeProfileId = accountId;
  }

  loadAll();
</script>

<h1>Settings</h1>

<section class="profile-picker">
  <h2>Active profile</h2>
  <p class="hint">
    Scopes the Schedules and History views to one site/account profile. Leave on "All profiles"
    to keep seeing everything, as before.
  </p>
  {#if loaded}
    <select
      value={activeProfileId ?? ""}
      onchange={(e) => selectProfile(e.currentTarget.value)}
    >
      <option value="">All profiles</option>
      {#each accounts as account (account.id)}
        <option value={account.id}>{profileLabel(account)}</option>
      {/each}
    </select>
  {/if}
</section>

<style>
  .profile-picker {
    max-width: 32rem;
  }

  .hint {
    font-size: 0.9em;
    color: var(--color-text-muted);
    margin-top: 0;
  }

  select {
    border-radius: var(--radius-sm);
    border: 1px solid var(--color-border);
    padding: var(--space-2) var(--space-3);
    font-size: 1em;
    font-family: inherit;
    color: var(--color-text);
    background-color: var(--color-surface);
    width: 100%;
  }
</style>
