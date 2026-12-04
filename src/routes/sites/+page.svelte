<script lang="ts">
  import { invoke } from "@tauri-apps/api/core";
  import { listen } from "@tauri-apps/api/event";
  import type { SiteSummary } from "$lib/bindings/SiteSummary";
  import type { AddSiteInput } from "$lib/bindings/AddSiteInput";
  import type { AllowlistEntryView } from "$lib/bindings/AllowlistEntryView";
  import type { SetAllowlistEntryInput } from "$lib/bindings/SetAllowlistEntryInput";
  import type { ComplianceFlagView } from "$lib/bindings/ComplianceFlagView";
  import type { SetComplianceFlagInput } from "$lib/bindings/SetComplianceFlagInput";
  import type { RetryPolicyView } from "$lib/bindings/RetryPolicyView";
  import type { SetRetryPolicyInput } from "$lib/bindings/SetRetryPolicyInput";
  import type { AccountSummary } from "$lib/bindings/AccountSummary";
  import type { CreateAccountInput } from "$lib/bindings/CreateAccountInput";
  import type { SelectorView } from "$lib/bindings/SelectorView";
  import type { CheckinStep } from "$lib/bindings/CheckinStep";
  import type { CheckinStepAction } from "$lib/bindings/CheckinStepAction";
  import type { SaveCheckinStepsInput } from "$lib/bindings/SaveCheckinStepsInput";
  import type { LoginConfigView } from "$lib/bindings/LoginConfigView";
  import type { ConfigureLoginWorkflowInput } from "$lib/bindings/ConfigureLoginWorkflowInput";
  import type { LoginReadinessView } from "$lib/bindings/LoginReadinessView";
  import type { RunView } from "$lib/bindings/RunView";
  import type { RunProgressEvent } from "$lib/bindings/RunProgressEvent";
  import type { DryRunResult } from "$lib/bindings/DryRunResult";

  // Proves the IPC contract (contracts/ipc/v1.md) end to end: calls the
  // mock-backed `list_sites`/`add_site` commands and renders their JSON.
  let sites = $state<SiteSummary[]>([]);
  let allowlist = $state<AllowlistEntryView[]>([]);
  // T26: independent of `allowlist` -- a site can be allowlisted and
  // compliance-prohibited at the same time.
  let complianceFlags = $state<ComplianceFlagView[]>([]);
  // T25: independent of both allowlist and compliance -- how many times
  // (and how long to wait between) a scheduled run retries a transient
  // failure. `list_retry_policies` only returns sites with an explicit
  // row; these mirror aergia_core::retry_policy's own defaults for every
  // other site.
  const DEFAULT_MAX_RETRIES = 0;
  const DEFAULT_RETRY_DELAY_SECONDS = 60;
  let retryPolicies = $state<RetryPolicyView[]>([]);
  // Keyed by site_id. Accounts never carry the secret -- only id/label/username.
  let accountsBySite = $state<Record<number, AccountSummary[]>>({});
  let newSiteName = $state("");
  let newSiteUrl = $state("");
  let addSiteError = $state("");
  let newAccountLabel = $state<Record<number, string>>({});
  let newAccountUsername = $state<Record<number, string>>({});
  let newAccountSecret = $state<Record<number, string>>({});
  let addAccountError = $state<Record<number, string>>({});

  // Fixed kind tags, per contracts/selectors/v1.md -- T12's Confirm Page
  // Selectors tool. Keyed by site_id, then kind.
  const SELECTOR_KINDS = [
    "login_username",
    "login_password",
    "login_submit",
    "checkin_status",
    "human_verification",
  ] as const;
  let selectorValues = $state<Record<number, Record<string, string>>>({});
  let selectorPickerOpenFor = $state<number | null>(null);
  let selectorError = $state<Record<number, string>>({});

  // Custom check-in step sequence (T21), keyed by site_id. An empty array
  // means "no custom sequence" -- the driver falls back to its default
  // single click on checkin_status.
  let checkinStepsBySite = $state<Record<number, CheckinStep[]>>({});
  let checkinStepsError = $state<Record<number, string>>({});

  // Which stored account (credential) each site's automated login uses
  // (T11). Keyed by site_id; never carries the secret, only account_id.
  let loginConfigBySite = $state<Record<number, LoginConfigView | null>>({});
  let loginReadinessBySite = $state<Record<number, LoginReadinessView | null>>({});
  let selectedLoginAccount = $state<Record<number, string>>({});
  let loginConfigError = $state<Record<number, string>>({});

  // Manual workflow trigger (T18). Keyed by account_id, since that's what
  // `run_progress` events (and `trigger_run`/`list_run_history`) key on,
  // not site_id -- a site's current account comes from its login config.
  let runPhaseByAccount = $state<Record<number, string | null>>({});
  let runInFlightByAccount = $state<Record<number, boolean>>({});
  let lastRunByAccount = $state<Record<number, RunView | null>>({});
  let runErrorByAccount = $state<Record<number, string>>({});
  // T22: "test this setup" runs the same workflow but is never recorded
  // into history, so it gets its own result slot rather than sharing
  // lastRunByAccount.
  let dryRunInFlightByAccount = $state<Record<number, boolean>>({});
  let dryRunResultByAccount = $state<Record<number, DryRunResult | null>>({});
  let dryRunErrorByAccount = $state<Record<number, string>>({});

  async function loadSites() {
    sites = await invoke<SiteSummary[]>("list_sites");
  }

  async function loadAllowlist() {
    allowlist = await invoke<AllowlistEntryView[]>("list_allowlist");
  }

  async function loadComplianceFlags() {
    complianceFlags = await invoke<ComplianceFlagView[]>("list_compliance_flags");
  }

  async function loadRetryPolicies() {
    retryPolicies = await invoke<RetryPolicyView[]>("list_retry_policies");
  }

  async function loadAccounts(siteId: number) {
    accountsBySite[siteId] = await invoke<AccountSummary[]>("list_accounts", { siteId });
  }

  async function loadSelectors(siteId: number) {
    const saved = await invoke<SelectorView[]>("list_selectors", { siteId });
    const values: Record<string, string> = {};
    for (const kind of SELECTOR_KINDS) values[kind] = "";
    for (const s of saved) values[s.kind] = s.selector_value;
    selectorValues[siteId] = values;
  }

  async function openPicker(siteId: number) {
    selectorError[siteId] = "";
    try {
      await invoke("open_selector_picker", { siteId });
      selectorPickerOpenFor = siteId;
    } catch (err) {
      selectorError[siteId] = String(err);
    }
  }

  async function closePicker(siteId: number) {
    await invoke("close_selector_picker");
    selectorPickerOpenFor = null;
  }

  async function pickSelector(siteId: number, kind: string) {
    selectorError[siteId] = "";
    try {
      const captured = await invoke<string>("pick_selector", { kind });
      if (!selectorValues[siteId]) selectorValues[siteId] = {};
      selectorValues[siteId][kind] = captured;
    } catch (err) {
      selectorError[siteId] = String(err);
    }
  }

  async function saveSelector(siteId: number, kind: string) {
    const selectorValue = selectorValues[siteId]?.[kind] ?? "";
    await invoke<SelectorView>("save_selector", { siteId, kind, selectorValue });
    // Login readiness depends on which selectors are confirmed.
    await loadLoginConfig(siteId);
  }

  async function loadCheckinSteps(siteId: number) {
    checkinStepsBySite[siteId] = await invoke<CheckinStep[]>("get_checkin_steps", { siteId });
  }

  function addCheckinStep(siteId: number) {
    const steps = checkinStepsBySite[siteId] ?? [];
    checkinStepsBySite[siteId] = [...steps, { action: "click" as CheckinStepAction, selector: "", value: null }];
  }

  function removeCheckinStep(siteId: number, index: number) {
    checkinStepsBySite[siteId] = (checkinStepsBySite[siteId] ?? []).filter((_, i) => i !== index);
  }

  function moveCheckinStep(siteId: number, index: number, direction: -1 | 1) {
    const steps = [...(checkinStepsBySite[siteId] ?? [])];
    const target = index + direction;
    if (target < 0 || target >= steps.length) return;
    [steps[index], steps[target]] = [steps[target], steps[index]];
    checkinStepsBySite[siteId] = steps;
  }

  function updateCheckinStep(siteId: number, index: number, patch: Partial<CheckinStep>) {
    const steps = [...(checkinStepsBySite[siteId] ?? [])];
    steps[index] = { ...steps[index], ...patch };
    checkinStepsBySite[siteId] = steps;
  }

  async function saveCheckinSteps(siteId: number) {
    checkinStepsError[siteId] = "";
    const input: SaveCheckinStepsInput = { site_id: siteId, steps: checkinStepsBySite[siteId] ?? [] };
    try {
      checkinStepsBySite[siteId] = await invoke<CheckinStep[]>("save_checkin_steps", { input });
    } catch (err) {
      checkinStepsError[siteId] = String(err);
    }
  }

  async function loadLoginConfig(siteId: number) {
    loginConfigBySite[siteId] = await invoke<LoginConfigView | null>("get_login_config", { siteId });
    loginReadinessBySite[siteId] = await invoke<LoginReadinessView>("get_login_readiness", { siteId });
    if (loginConfigBySite[siteId]) {
      selectedLoginAccount[siteId] = String(loginConfigBySite[siteId]!.account_id);
    }
  }

  async function saveLoginConfig(siteId: number) {
    loginConfigError[siteId] = "";
    const accountId = Number(selectedLoginAccount[siteId]);
    if (!accountId) {
      loginConfigError[siteId] = "choose an account first";
      return;
    }
    const input: ConfigureLoginWorkflowInput = { site_id: siteId, account_id: accountId };
    try {
      await invoke<LoginConfigView>("configure_login_workflow", { input });
      await loadLoginConfig(siteId);
    } catch (err) {
      loginConfigError[siteId] = String(err);
    }
  }

  async function loadLastRun(accountId: number) {
    const history = await invoke<RunView[]>("list_run_history", { accountId });
    lastRunByAccount[accountId] = history[0] ?? null;
  }

  async function triggerRun(accountId: number) {
    runErrorByAccount[accountId] = "";
    runInFlightByAccount[accountId] = true;
    runPhaseByAccount[accountId] = null;
    try {
      lastRunByAccount[accountId] = await invoke<RunView>("trigger_run", { accountId });
    } catch (err) {
      runErrorByAccount[accountId] = String(err);
    } finally {
      runInFlightByAccount[accountId] = false;
      runPhaseByAccount[accountId] = null;
    }
  }

  // T22: "test this setup" -- runs the full workflow (AC-1/AC-4) but its
  // result is never recorded into attendance history (AC-2); mutually
  // exclusive with "Run now" (both drive the same account's one browser).
  async function testSetup(accountId: number) {
    dryRunErrorByAccount[accountId] = "";
    dryRunInFlightByAccount[accountId] = true;
    runPhaseByAccount[accountId] = null;
    try {
      dryRunResultByAccount[accountId] = await invoke<DryRunResult>("dry_run_test", { accountId });
    } catch (err) {
      dryRunErrorByAccount[accountId] = String(err);
    } finally {
      dryRunInFlightByAccount[accountId] = false;
      runPhaseByAccount[accountId] = null;
    }
  }

  function isAllowed(siteId: number): boolean {
    return allowlist.find((e) => e.site_id === siteId)?.enabled ?? false;
  }

  async function toggleAllowed(siteId: number, enabled: boolean) {
    const input: SetAllowlistEntryInput = { site_id: siteId, enabled };
    await invoke<AllowlistEntryView>("set_allowlist_entry", { input });
    await loadAllowlist();
  }

  function isProhibited(siteId: number): boolean {
    return complianceFlags.find((f) => f.site_id === siteId)?.prohibited ?? false;
  }

  async function toggleProhibited(siteId: number, prohibited: boolean) {
    const input: SetComplianceFlagInput = { site_id: siteId, prohibited };
    await invoke<ComplianceFlagView>("set_compliance_flag", { input });
    await loadComplianceFlags();
  }

  function maxRetriesOf(siteId: number): number {
    return retryPolicies.find((p) => p.site_id === siteId)?.max_retries ?? DEFAULT_MAX_RETRIES;
  }

  function retryDelaySecondsOf(siteId: number): number {
    return retryPolicies.find((p) => p.site_id === siteId)?.retry_delay_seconds ?? DEFAULT_RETRY_DELAY_SECONDS;
  }

  async function setRetryPolicy(siteId: number, maxRetries: number, retryDelaySeconds: number) {
    const input: SetRetryPolicyInput = {
      site_id: siteId,
      max_retries: maxRetries,
      retry_delay_seconds: retryDelaySeconds,
    };
    await invoke<RetryPolicyView>("set_retry_policy", { input });
    await loadRetryPolicies();
  }

  async function addSite(event: Event) {
    event.preventDefault();
    addSiteError = "";
    const input: AddSiteInput = { name: newSiteName, base_url: newSiteUrl };
    try {
      const site = await invoke<SiteSummary>("add_site", { input });
      newSiteName = "";
      newSiteUrl = "";
      await loadSites();
      await loadAccounts(site.id);
      await loadSelectors(site.id);
      await loadCheckinSteps(site.id);
      await loadLoginConfig(site.id);
      if (loginConfigBySite[site.id]) await loadLastRun(loginConfigBySite[site.id]!.account_id);
    } catch (err) {
      addSiteError = String(err);
    }
  }

  async function addAccount(siteId: number, event: Event) {
    event.preventDefault();
    addAccountError[siteId] = "";
    const input: CreateAccountInput = {
      site_id: siteId,
      label: newAccountLabel[siteId] ?? "",
      username: newAccountUsername[siteId] ?? "",
      secret: newAccountSecret[siteId] ?? "",
    };
    try {
      await invoke<AccountSummary>("create_account", { input });
      newAccountLabel[siteId] = "";
      newAccountUsername[siteId] = "";
      newAccountSecret[siteId] = "";
      await loadAccounts(siteId);
      await loadLoginConfig(siteId);
    } catch (err) {
      addAccountError[siteId] = String(err);
    }
  }

  loadSites().then(() => {
    for (const site of sites) {
      loadAccounts(site.id);
      loadSelectors(site.id);
      loadCheckinSteps(site.id);
      loadLoginConfig(site.id).then(() => {
        if (loginConfigBySite[site.id]) loadLastRun(loginConfigBySite[site.id]!.account_id);
      });
    }
  });
  loadAllowlist();
  loadComplianceFlags();
  loadRetryPolicies();

  listen<RunProgressEvent>("run_progress", (event) => {
    runPhaseByAccount[event.payload.account_id] = event.payload.phase;
  });
</script>

<h1>Sites</h1>

<ul class="site-list">
  {#each sites as site (site.id)}
    <li>
      <div class="site-header">
        <span>#{site.id} {site.name} — {site.base_url}</span>
        <label class="allow-toggle">
          <input
            type="checkbox"
            checked={isAllowed(site.id)}
            onchange={(e) => toggleAllowed(site.id, e.currentTarget.checked)}
          />
          Allowed to automate
        </label>
        <label class="allow-toggle">
          <input
            type="checkbox"
            checked={isProhibited(site.id)}
            onchange={(e) => toggleProhibited(site.id, e.currentTarget.checked)}
          />
          Prohibits automation (compliance)
        </label>
      </div>
      {#if isProhibited(site.id)}
        <p class="compliance-warning">
          This site is flagged as prohibiting automation -- manual and scheduled runs are blocked
          regardless of the allowlist.
        </p>
      {/if}

      <div class="retry-policy">
        <label>
          Max retries on a scheduled run's transient failure
          <input
            type="number"
            min="0"
            value={maxRetriesOf(site.id)}
            onchange={(e) =>
              setRetryPolicy(site.id, Number(e.currentTarget.value), retryDelaySecondsOf(site.id))}
          />
        </label>
        <label>
          Delay between retries (seconds)
          <input
            type="number"
            min="0"
            value={retryDelaySecondsOf(site.id)}
            onchange={(e) =>
              setRetryPolicy(site.id, maxRetriesOf(site.id), Number(e.currentTarget.value))}
          />
        </label>
      </div>

      <div class="accounts">
        <ul class="account-list">
          {#each accountsBySite[site.id] ?? [] as account (account.id)}
            <li>{account.label}: {account.username}</li>
          {/each}
        </ul>
        <form class="add-account" onsubmit={(e) => addAccount(site.id, e)}>
          <input placeholder="Label" bind:value={newAccountLabel[site.id]} />
          <input placeholder="Username" bind:value={newAccountUsername[site.id]} />
          <input
            type="password"
            placeholder="Password"
            bind:value={newAccountSecret[site.id]}
          />
          <button type="submit">Add account</button>
        </form>
        {#if addAccountError[site.id]}
          <p class="error">{addAccountError[site.id]}</p>
        {/if}
      </div>

      <div class="selectors">
        <div class="selectors-header">
          <span>Page selectors</span>
          {#if selectorPickerOpenFor === site.id}
            <button type="button" onclick={() => closePicker(site.id)}>Close picker</button>
          {:else}
            <button type="button" onclick={() => openPicker(site.id)}>Open picker</button>
          {/if}
        </div>
        {#each SELECTOR_KINDS as kind (kind)}
          <div class="selector-row">
            <span class="selector-kind">{kind}</span>
            <input
              placeholder="CSS selector"
              value={selectorValues[site.id]?.[kind] ?? ""}
              oninput={(e) => {
                if (!selectorValues[site.id]) selectorValues[site.id] = {};
                selectorValues[site.id][kind] = e.currentTarget.value;
              }}
            />
            <button
              type="button"
              disabled={selectorPickerOpenFor !== site.id}
              onclick={() => pickSelector(site.id, kind)}
            >
              Pick on page
            </button>
            <button type="button" onclick={() => saveSelector(site.id, kind)}>Save</button>
          </div>
        {/each}
        {#if selectorError[site.id]}
          <p class="error">{selectorError[site.id]}</p>
        {/if}
      </div>

      <div class="checkin-steps">
        <div class="checkin-steps-header">
          <span>Check-in steps (optional)</span>
          <button type="button" onclick={() => addCheckinStep(site.id)}>Add step</button>
        </div>
        {#if (checkinStepsBySite[site.id] ?? []).length === 0}
          <p class="checkin-steps-empty">
            No custom sequence — the default single click on the check-in status selector is used.
          </p>
        {/if}
        {#each checkinStepsBySite[site.id] ?? [] as step, index (index)}
          <div class="checkin-step-row">
            <span class="checkin-step-order">{index + 1}</span>
            <select
              value={step.action}
              onchange={(e) =>
                updateCheckinStep(site.id, index, { action: e.currentTarget.value as CheckinStepAction })}
            >
              <option value="click">Click</option>
              <option value="fill">Fill</option>
            </select>
            <input
              placeholder="CSS selector"
              value={step.selector}
              oninput={(e) => updateCheckinStep(site.id, index, { selector: e.currentTarget.value })}
            />
            {#if step.action === "fill"}
              <input
                placeholder="Value to fill"
                value={step.value ?? ""}
                oninput={(e) => updateCheckinStep(site.id, index, { value: e.currentTarget.value })}
              />
            {/if}
            <button type="button" disabled={index === 0} onclick={() => moveCheckinStep(site.id, index, -1)}>
              Up
            </button>
            <button
              type="button"
              disabled={index === (checkinStepsBySite[site.id]?.length ?? 0) - 1}
              onclick={() => moveCheckinStep(site.id, index, 1)}
            >
              Down
            </button>
            <button type="button" onclick={() => removeCheckinStep(site.id, index)}>Remove</button>
          </div>
        {/each}
        <button type="button" onclick={() => saveCheckinSteps(site.id)}>Save steps</button>
        {#if checkinStepsError[site.id]}
          <p class="error">{checkinStepsError[site.id]}</p>
        {/if}
      </div>

      <div class="login-config">
        <div class="login-config-header">
          <span>Login configuration</span>
        </div>
        <div class="login-config-row">
          <select bind:value={selectedLoginAccount[site.id]}>
            <option value="">Choose an account…</option>
            {#each accountsBySite[site.id] ?? [] as account (account.id)}
              <option value={String(account.id)}>{account.label} ({account.username})</option>
            {/each}
          </select>
          <button type="button" onclick={() => saveLoginConfig(site.id)}>Save</button>
        </div>
        {#if loginConfigError[site.id]}
          <p class="error">{loginConfigError[site.id]}</p>
        {/if}
        {#if loginReadinessBySite[site.id] && !loginReadinessBySite[site.id]?.ready}
          <p class="error">
            Not ready to run: {loginReadinessBySite[site.id]?.missing.join("; ")}
          </p>
        {/if}
      </div>

      {#if loginConfigBySite[site.id]}
        {@const accountId = loginConfigBySite[site.id]!.account_id}
        <div class="run">
          <div class="run-header">
            <span>Run</span>
            <div class="run-actions">
              <button
                type="button"
                disabled={!loginReadinessBySite[site.id]?.ready ||
                  runInFlightByAccount[accountId] ||
                  dryRunInFlightByAccount[accountId]}
                onclick={() => triggerRun(accountId)}
              >
                {runInFlightByAccount[accountId] ? "Running…" : "Run now"}
              </button>
              <button
                type="button"
                disabled={!loginReadinessBySite[site.id]?.ready ||
                  runInFlightByAccount[accountId] ||
                  dryRunInFlightByAccount[accountId]}
                onclick={() => testSetup(accountId)}
              >
                {dryRunInFlightByAccount[accountId] ? "Testing…" : "Test this setup"}
              </button>
            </div>
          </div>
          {#if (runInFlightByAccount[accountId] || dryRunInFlightByAccount[accountId]) && runPhaseByAccount[accountId]}
            <p class="run-phase">Status: {runPhaseByAccount[accountId]}</p>
          {/if}
          {#if runErrorByAccount[accountId]}
            <p class="error">{runErrorByAccount[accountId]}</p>
          {/if}
          {#if lastRunByAccount[accountId]}
            {@const run = lastRunByAccount[accountId]!}
            <p class="run-result" class:run-skipped={run.status === "skipped_duplicate"}>
              Last run: {run.status}{run.detail ? ` — ${run.detail}` : ""}
            </p>
          {/if}
          {#if dryRunErrorByAccount[accountId]}
            <p class="error">{dryRunErrorByAccount[accountId]}</p>
          {/if}
          {#if dryRunResultByAccount[accountId]}
            {@const dryRun = dryRunResultByAccount[accountId]!}
            <p class="run-result" class:run-skipped={dryRun.status === "skipped_duplicate"}>
              Test result: {dryRun.status}{dryRun.detail ? ` — ${dryRun.detail}` : ""} (not recorded in history)
            </p>
          {/if}
        </div>
      {/if}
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
    padding: var(--space-2) var(--space-3);
    background-color: var(--color-surface);
    border: 1px solid var(--color-border);
    border-radius: var(--radius-sm);
  }

  .site-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-3);
  }

  .allow-toggle {
    display: flex;
    align-items: center;
    gap: var(--space-1);
    font-size: 0.9em;
    color: var(--color-text-muted);
    white-space: nowrap;
  }

  .compliance-warning {
    margin: var(--space-1) 0 0;
    font-size: 0.9em;
    color: var(--color-danger);
  }

  .retry-policy {
    display: flex;
    gap: var(--space-3);
    margin-top: var(--space-2);
    font-size: 0.9em;
    color: var(--color-text-muted);
  }

  .retry-policy label {
    display: flex;
    flex-direction: column;
    gap: var(--space-1);
  }

  .retry-policy input {
    width: 4rem;
  }

  .accounts {
    margin-top: var(--space-2);
    padding-top: var(--space-2);
    border-top: 1px solid var(--color-border);
  }

  .account-list {
    list-style: none;
    margin: 0 0 var(--space-2);
    padding: 0;
    font-size: 0.9em;
    color: var(--color-text-muted);
  }

  .selectors {
    margin-top: var(--space-2);
    padding-top: var(--space-2);
    border-top: 1px solid var(--color-border);
  }

  .selectors-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    margin-bottom: var(--space-2);
    font-weight: 500;
  }

  .selector-row {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    margin-bottom: var(--space-1);
  }

  .selector-kind {
    width: 9em;
    flex-shrink: 0;
    font-size: 0.9em;
    color: var(--color-text-muted);
  }

  .selector-row input {
    flex: 1;
  }

  .checkin-steps {
    margin-top: var(--space-2);
    padding-top: var(--space-2);
    border-top: 1px solid var(--color-border);
  }

  .checkin-steps-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    margin-bottom: var(--space-2);
    font-weight: 500;
  }

  .checkin-steps-empty {
    margin: 0 0 var(--space-2);
    font-size: 0.9em;
    color: var(--color-text-muted);
  }

  .checkin-step-row {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    margin-bottom: var(--space-1);
  }

  .checkin-step-order {
    width: 1.5em;
    flex-shrink: 0;
    text-align: right;
    font-size: 0.9em;
    color: var(--color-text-muted);
  }

  .checkin-step-row input {
    flex: 1;
  }

  .login-config {
    margin-top: var(--space-2);
    padding-top: var(--space-2);
    border-top: 1px solid var(--color-border);
  }

  .login-config-header {
    margin-bottom: var(--space-2);
    font-weight: 500;
  }

  .login-config-row {
    display: flex;
    gap: var(--space-2);
  }

  .login-config-row select {
    flex: 1;
  }

  .run {
    margin-top: var(--space-2);
    padding-top: var(--space-2);
    border-top: 1px solid var(--color-border);
  }

  .run-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    font-weight: 500;
  }

  .run-actions {
    display: flex;
    gap: var(--space-2);
  }

  .run-phase,
  .run-result {
    margin: var(--space-1) 0 0;
    font-size: 0.9em;
    color: var(--color-text-muted);
  }

  .run-skipped {
    color: var(--color-text);
  }

  .add-site,
  .add-account {
    display: flex;
    gap: var(--space-2);
  }

  input,
  select,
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
