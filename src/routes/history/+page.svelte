<script lang="ts">
  import { onDestroy } from "svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { save } from "@tauri-apps/plugin-dialog";
  import type { SiteSummary } from "$lib/bindings/SiteSummary";
  import type { RunView } from "$lib/bindings/RunView";
  import type { AccountSummary } from "$lib/bindings/AccountSummary";
  import type { ReplayStepView } from "$lib/bindings/ReplayStepView";

  // Every `runs.status` value the schema allows (core/migrations/0001_init.sql),
  // paired with a clear label (T27, AC-1) -- not every status every run
  // can end in can actually still be sitting in the table ('pending' is
  // never written), but listing it costs nothing and keeps this in sync
  // with the schema's own CHECK constraint.
  const STATUS_LABELS: Record<string, string> = {
    pending: "Pending",
    running: "Running",
    succeeded: "Succeeded",
    failed: "Failed",
    skipped_duplicate: "Skipped (already checked in)",
    awaiting_human: "Awaiting human verification",
  };

  const PAGE_SIZE = 20;

  let sites = $state<SiteSummary[]>([]);
  let selectedSiteId = $state<number | "all">("all");
  let selectedStatus = $state<string>("all");

  // T31, AC-1/AC-2: the active profile (if any) and its own site, so
  // loadPage can tell "I'm looking at my own profile's default view"
  // (scope to account_id too, so a sibling profile at the same site
  // never shows up) apart from "I deliberately widened the site
  // filter" (account scoping falls away, since that's no longer "my
  // history" but a chosen broader view).
  let activeProfileId = $state<number | null>(null);
  let activeProfileSiteId = $state<number | null>(null);
  let runs = $state<RunView[]>([]);
  let hasMore = $state(true);
  let loading = $state(false);
  let loadError = $state("");

  // T29: the export date range, defaulting to the last 30 days so a
  // first-time export doesn't require the user to pick dates just to
  // try it.
  function isoDate(d: Date): string {
    return d.toISOString().slice(0, 10);
  }
  let exportStartDate = $state(isoDate(new Date(Date.now() - 30 * 24 * 60 * 60 * 1000)));
  let exportEndDate = $state(isoDate(new Date()));
  let exporting = $state(false);
  let exportError = $state("");
  let exportedPath = $state("");

  // T32: the Step-by-Step Action Replay panel -- at most one run's
  // replay is open at a time, reusing the same steps/visibleCount state
  // rather than one per row.
  const REPLAY_REVEAL_INTERVAL_MS = 400;
  let openReplayRunId = $state<number | null>(null);
  let replaySteps = $state<ReplayStepView[]>([]);
  let replayVisibleCount = $state(0);
  let replayLoading = $state(false);
  let replayError = $state("");
  let replayTimer: ReturnType<typeof setInterval> | null = null;

  function stopReplayTimer() {
    if (replayTimer !== null) {
      clearInterval(replayTimer);
      replayTimer = null;
    }
  }

  function closeReplay() {
    stopReplayTimer();
    openReplayRunId = null;
    replaySteps = [];
    replayVisibleCount = 0;
    replayError = "";
  }

  // AC-1: opens a step-by-step replay view for a past run. AC-3: this
  // only ever reads steps T28 already logged -- nothing here can
  // re-execute anything against the live website.
  async function openReplay(run: RunView) {
    if (openReplayRunId === run.id) {
      closeReplay();
      return;
    }
    stopReplayTimer();
    openReplayRunId = run.id;
    replaySteps = [];
    replayVisibleCount = 0;
    replayError = "";
    replayLoading = true;
    try {
      const steps = await invoke<ReplayStepView[]>("get_run_steps", { runId: run.id });
      replaySteps = steps;
      // AC-2: steps reveal one at a time, slowly and visibly, instead of
      // dumping the whole sequence at once.
      replayTimer = setInterval(() => {
        if (replayVisibleCount >= replaySteps.length) {
          stopReplayTimer();
          return;
        }
        replayVisibleCount += 1;
      }, REPLAY_REVEAL_INTERVAL_MS);
    } catch (err) {
      replayError = String(err);
    } finally {
      replayLoading = false;
    }
  }

  function showAllSteps() {
    stopReplayTimer();
    replayVisibleCount = replaySteps.length;
  }

  onDestroy(stopReplayTimer);

  function siteName(siteId: number): string {
    return sites.find((s) => s.id === siteId)?.name ?? `#${siteId}`;
  }

  function statusLabel(status: string): string {
    return STATUS_LABELS[status] ?? status;
  }

  async function loadPage(reset: boolean) {
    loading = true;
    loadError = "";
    try {
      const offset = reset ? 0 : runs.length;
      const scopedToOwnProfile = activeProfileId !== null && selectedSiteId === activeProfileSiteId;
      const page = await invoke<RunView[]>("list_run_history_page", {
        siteId: selectedSiteId === "all" ? null : selectedSiteId,
        accountId: scopedToOwnProfile ? activeProfileId : null,
        status: selectedStatus === "all" ? null : selectedStatus,
        limit: PAGE_SIZE,
        offset,
      });
      runs = reset ? page : [...runs, ...page];
      hasMore = page.length === PAGE_SIZE;
    } catch (err) {
      loadError = String(err);
    } finally {
      loading = false;
    }
  }

  function applyFilters() {
    loadPage(true);
  }

  // T29, AC-1/AC-3: export the current site filter (or every site) over
  // the chosen date range to a CSV the user picks the destination for.
  async function exportReport() {
    exporting = true;
    exportError = "";
    exportedPath = "";
    try {
      const defaultName =
        selectedSiteId === "all"
          ? `attendance-${exportStartDate}-to-${exportEndDate}.csv`
          : `attendance-${siteName(selectedSiteId)}-${exportStartDate}-to-${exportEndDate}.csv`;
      const path = await save({
        defaultPath: defaultName,
        filters: [{ name: "CSV", extensions: ["csv"] }],
      });
      if (path === null) return; // user cancelled the dialog
      await invoke("export_attendance_report", {
        siteId: selectedSiteId === "all" ? null : selectedSiteId,
        startDate: exportStartDate,
        endDate: exportEndDate,
        path,
      });
      exportedPath = path;
    } catch (err) {
      exportError = String(err);
    } finally {
      exporting = false;
    }
  }

  // T30, AC-2: if a profile is active, start scoped to its site instead
  // of "All sites" -- still manually overridable via the select below.
  async function initialize() {
    sites = await invoke<SiteSummary[]>("list_sites");
    const activeAccountId = await invoke<number | null>("get_active_profile");
    if (activeAccountId !== null) {
      const accounts = await invoke<AccountSummary[]>("list_all_accounts");
      const active = accounts.find((a) => a.id === activeAccountId);
      if (active) {
        selectedSiteId = active.site_id;
        activeProfileId = active.id;
        activeProfileSiteId = active.site_id;
      }
    }
    await loadPage(true);
  }

  initialize();
</script>

<h1>History</h1>

<div class="filters">
  <label>
    Site
    <select bind:value={selectedSiteId} onchange={applyFilters}>
      <option value="all">All sites</option>
      {#each sites as site (site.id)}
        <option value={site.id}>{site.name}</option>
      {/each}
    </select>
  </label>

  <label>
    Outcome
    <select bind:value={selectedStatus} onchange={applyFilters}>
      <option value="all">All outcomes</option>
      {#each Object.entries(STATUS_LABELS) as [value, label] (value)}
        <option {value}>{label}</option>
      {/each}
    </select>
  </label>
</div>

<div class="export-bar">
  <label>
    From
    <input type="date" bind:value={exportStartDate} />
  </label>
  <label>
    To
    <input type="date" bind:value={exportEndDate} />
  </label>
  <button onclick={exportReport} disabled={exporting}>
    {exporting ? "Exporting…" : "Export attendance report"}
  </button>
  {#if exportedPath}
    <span class="export-success">Saved to {exportedPath}</span>
  {/if}
</div>

{#if exportError}
  <p class="error">{exportError}</p>
{/if}

{#if loadError}
  <p class="error">{loadError}</p>
{/if}

<ul class="run-list">
  {#each runs as run (run.id)}
    <li class="run status-{run.status}">
      <div class="run-header">
        <span class="run-site">{siteName(run.site_id)}</span>
        <span class="run-status">{statusLabel(run.status)}</span>
        <span class="run-trigger">({run.trigger})</span>
        <span class="run-time">{run.started_at}</span>
      </div>
      {#if run.detail}
        <p class="run-detail">{run.detail}</p>
      {/if}
      <button class="replay-toggle" onclick={() => openReplay(run)}>
        {openReplayRunId === run.id ? "Close replay" : "Replay"}
      </button>
      {#if openReplayRunId === run.id}
        <div class="replay">
          <p class="replay-note">
            Read-only replay of this run's recorded steps -- nothing here re-runs anything against the live website.
          </p>
          {#if replayLoading}
            <p>Loading steps…</p>
          {:else if replayError}
            <p class="error">{replayError}</p>
          {:else if replaySteps.length === 0}
            <p class="empty">No recorded steps found for this run (its log may have rotated out).</p>
          {:else}
            <ol class="replay-steps">
              {#each replaySteps.slice(0, replayVisibleCount) as step (step.seq)}
                <li class="replay-step" class:problem={step.is_problem}>
                  <span class="replay-time">{step.timestamp}</span>
                  <span class="replay-level">{step.level}</span>
                  <span class="replay-text">{step.text}</span>
                </li>
              {/each}
            </ol>
            {#if replayVisibleCount < replaySteps.length}
              <div class="replay-progress">
                <span>Playing… ({replayVisibleCount}/{replaySteps.length})</span>
                <button onclick={showAllSteps}>Show all</button>
              </div>
            {/if}
          {/if}
        </div>
      {/if}
    </li>
  {/each}
</ul>

{#if !loading && runs.length === 0}
  <p class="empty">No runs match these filters yet.</p>
{/if}

{#if hasMore}
  <button onclick={() => loadPage(false)} disabled={loading}>
    {loading ? "Loading…" : "Load more"}
  </button>
{/if}

<style>
  .filters {
    display: flex;
    gap: var(--space-4);
    margin-bottom: var(--space-3);
  }

  .filters label {
    display: flex;
    flex-direction: column;
    gap: var(--space-1);
    font-size: 0.9em;
    color: var(--color-text-muted);
  }

  .export-bar {
    display: flex;
    align-items: flex-end;
    gap: var(--space-3);
    margin-bottom: var(--space-3);
  }

  .export-bar label {
    display: flex;
    flex-direction: column;
    gap: var(--space-1);
    font-size: 0.9em;
    color: var(--color-text-muted);
  }

  .export-bar button {
    margin-top: 0;
  }

  .export-success {
    font-size: 0.9em;
    color: var(--color-accent);
  }

  .error {
    color: var(--color-danger);
  }

  .empty {
    color: var(--color-text-muted);
  }

  .run-list {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
  }

  .run {
    border: 1px solid var(--color-border);
    border-radius: var(--radius-sm);
    padding: var(--space-2) var(--space-3);
    background-color: var(--color-surface);
  }

  .run-header {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    font-size: 0.95em;
  }

  .run-site {
    font-weight: 600;
  }

  .run-status {
    font-weight: 600;
  }

  .run.status-failed .run-status,
  .run.status-awaiting_human .run-status {
    color: var(--color-danger);
  }

  .run.status-succeeded .run-status {
    color: var(--color-accent);
  }

  .run.status-skipped_duplicate .run-status,
  .run.status-pending .run-status,
  .run.status-running .run-status {
    color: var(--color-text-muted);
  }

  .run-trigger,
  .run-time {
    color: var(--color-text-muted);
    font-size: 0.9em;
  }

  .run-time {
    margin-left: auto;
  }

  .run-detail {
    margin: var(--space-1) 0 0;
    font-size: 0.9em;
    color: var(--color-text-muted);
  }

  select,
  input[type="date"],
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
    margin-top: var(--space-3);
  }

  button:disabled {
    cursor: default;
    opacity: 0.6;
  }

  .replay-toggle {
    font-size: 0.85em;
    padding: var(--space-1) var(--space-2);
    margin-top: var(--space-2);
  }

  .replay {
    margin-top: var(--space-2);
    padding: var(--space-2) var(--space-3);
    border: 1px solid var(--color-border);
    border-radius: var(--radius-sm);
    background-color: var(--color-bg);
  }

  .replay-note {
    margin: 0 0 var(--space-2);
    font-size: 0.85em;
    color: var(--color-text-muted);
  }

  .replay-steps {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: var(--space-1);
    font-size: 0.85em;
    font-family: monospace;
  }

  .replay-step {
    display: flex;
    align-items: baseline;
    gap: var(--space-2);
    padding: var(--space-1) var(--space-2);
    border-radius: var(--radius-sm);
  }

  .replay-step.problem {
    background-color: color-mix(in srgb, var(--color-danger) 15%, transparent);
    color: var(--color-danger);
  }

  .replay-time {
    color: var(--color-text-muted);
    flex-shrink: 0;
  }

  .replay-level {
    font-weight: 600;
    flex-shrink: 0;
    width: 4em;
  }

  .replay-text {
    white-space: pre-wrap;
  }

  .replay-progress {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    margin-top: var(--space-2);
    font-size: 0.85em;
    color: var(--color-text-muted);
  }

  .replay-progress button {
    margin-top: 0;
    padding: var(--space-1) var(--space-2);
    font-size: 0.85em;
  }
</style>
