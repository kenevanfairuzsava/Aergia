<script lang="ts">
  import { invoke } from "@tauri-apps/api/core";
  import { listen } from "@tauri-apps/api/event";
  import type { SiteSummary } from "$lib/bindings/SiteSummary";
  import type { LoginConfigView } from "$lib/bindings/LoginConfigView";
  import type { ScheduleView } from "$lib/bindings/ScheduleView";
  import type { CreateScheduleInput } from "$lib/bindings/CreateScheduleInput";
  import type { ScheduleMissedEvent } from "$lib/bindings/ScheduleMissedEvent";
  import type { ComplianceReminderEvent } from "$lib/bindings/ComplianceReminderEvent";

  // One scheduled run per day, per weekday checked (T19). Keyed by
  // 3-letter lowercase abbreviation, matching aergia_core::scheduler's
  // days_of_week format.
  const DAYS = [
    { key: "mon", label: "Mon" },
    { key: "tue", label: "Tue" },
    { key: "wed", label: "Wed" },
    { key: "thu", label: "Thu" },
    { key: "fri", label: "Fri" },
    { key: "sat", label: "Sat" },
    { key: "sun", label: "Sun" },
  ] as const;

  // Every IANA timezone the user can pick from (T24, AC-1) -- loaded once;
  // it's the same fixed list for every schedule form on this page.
  let timezones = $state<string[]>([]);
  const systemTimezone = Intl.DateTimeFormat().resolvedOptions().timeZone;

  let sites = $state<SiteSummary[]>([]);
  // Keyed by site_id -- a site's schedule is set against whichever
  // account its login config (T11) already uses.
  let loginConfigBySite = $state<Record<number, LoginConfigView | null>>({});
  let schedulesByAccount = $state<Record<number, ScheduleView[]>>({});
  let missedByAccount = $state<Record<number, boolean>>({});
  // T30, AC-2: when set, only that profile's site is rendered below;
  // null (no active profile) keeps showing every site, as before T30.
  let activeProfileId = $state<number | null>(null);
  // T26, AC-2: set once the scheduler blocks a fire time for a
  // compliance-prohibited site, instead of ever launching the browser.
  let complianceReminderByAccount = $state<Record<number, boolean>>({});

  let newTime = $state<Record<number, string>>({});
  let newTimezone = $state<Record<number, string>>({});
  let newDays = $state<Record<number, Set<string>>>({});
  let createError = $state<Record<number, string>>({});

  async function loadTimezones() {
    timezones = await invoke<string[]>("list_timezones");
  }

  async function loadSites() {
    sites = await invoke<SiteSummary[]>("list_sites");
  }

  async function loadLoginConfig(siteId: number) {
    loginConfigBySite[siteId] = await invoke<LoginConfigView | null>("get_login_config", { siteId });
    if (loginConfigBySite[siteId]) {
      await loadSchedules(loginConfigBySite[siteId]!.account_id);
    }
  }

  async function loadSchedules(accountId: number) {
    schedulesByAccount[accountId] = await invoke<ScheduleView[]>("list_schedules", { accountId });
  }

  function toggleDay(accountId: number, day: string) {
    const current = new Set(newDays[accountId] ?? []);
    if (current.has(day)) current.delete(day);
    else current.add(day);
    newDays[accountId] = current;
  }

  async function addSchedule(accountId: number, event: Event) {
    event.preventDefault();
    createError[accountId] = "";
    const days = Array.from(newDays[accountId] ?? []);
    if (days.length === 0) {
      createError[accountId] = "choose at least one day";
      return;
    }
    const input: CreateScheduleInput = {
      account_id: accountId,
      time_of_day: newTime[accountId] ?? "",
      timezone: newTimezone[accountId] || systemTimezone,
      days_of_week: days.join(","),
    };
    try {
      await invoke<ScheduleView>("create_schedule", { input });
      newTime[accountId] = "";
      newDays[accountId] = new Set();
      await loadSchedules(accountId);
    } catch (err) {
      createError[accountId] = String(err);
    }
  }

  loadTimezones();
  loadSites().then(() => {
    for (const site of sites) loadLoginConfig(site.id);
  });
  invoke<number | null>("get_active_profile").then((id) => {
    activeProfileId = id;
  });

  listen<ScheduleMissedEvent>("schedule_missed", (event) => {
    missedByAccount[event.payload.account_id] = true;
  });

  listen<ComplianceReminderEvent>("compliance_reminder", (event) => {
    complianceReminderByAccount[event.payload.account_id] = true;
  });
</script>

<h1>Schedules</h1>

<ul class="site-list">
  {#each sites as site (site.id)}
    {#if loginConfigBySite[site.id] && (activeProfileId === null || loginConfigBySite[site.id]!.account_id === activeProfileId)}
      {@const accountId = loginConfigBySite[site.id]!.account_id}
      <li>
        <div class="site-header">
          <span>#{site.id} {site.name}</span>
        </div>

        {#if missedByAccount[accountId]}
          <p class="missed">
            A scheduled run was missed (the app wasn't running at the scheduled time).
          </p>
        {/if}

        {#if complianceReminderByAccount[accountId]}
          <p class="missed">
            This site prohibits automation -- its scheduled run was skipped. Please check in
            manually instead.
          </p>
        {/if}

        <ul class="schedule-list">
          {#each schedulesByAccount[accountId] ?? [] as schedule (schedule.id)}
            <li>
              {schedule.time_of_day} ({schedule.timezone}) — {schedule.days_of_week}
              {#if !schedule.enabled}<span class="disabled">(disabled)</span>{/if}
            </li>
          {/each}
          {#if (schedulesByAccount[accountId] ?? []).length === 0}
            <li class="empty">No schedule set.</li>
          {/if}
        </ul>

        <form class="add-schedule" onsubmit={(e) => addSchedule(accountId, e)}>
          <input type="time" bind:value={newTime[accountId]} required />
          <select
            value={newTimezone[accountId] ?? systemTimezone}
            onchange={(e) => (newTimezone[accountId] = e.currentTarget.value)}
          >
            {#each timezones as tz (tz)}
              <option value={tz}>{tz}</option>
            {/each}
          </select>
          <div class="days">
            {#each DAYS as day (day.key)}
              <label>
                <input
                  type="checkbox"
                  checked={newDays[accountId]?.has(day.key) ?? false}
                  onchange={() => toggleDay(accountId, day.key)}
                />
                {day.label}
              </label>
            {/each}
          </div>
          <button type="submit">Add schedule</button>
        </form>
        {#if createError[accountId]}
          <p class="error">{createError[accountId]}</p>
        {/if}
      </li>
    {/if}
  {/each}
</ul>
{#if sites.length > 0 && !sites.some((s) => loginConfigBySite[s.id])}
  <p class="empty">
    No site has a login configured yet -- set one up on the Sites page first.
  </p>
{/if}

<style>
  .site-list {
    list-style: none;
    margin: 0;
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
    font-weight: 500;
    margin-bottom: var(--space-2);
  }

  .missed {
    color: var(--color-danger);
    margin: 0 0 var(--space-2);
  }

  .schedule-list {
    list-style: none;
    margin: 0 0 var(--space-2);
    padding: 0;
    font-size: 0.9em;
    color: var(--color-text-muted);
  }

  .disabled {
    color: var(--color-danger);
  }

  .empty {
    color: var(--color-text-muted);
    font-size: 0.9em;
  }

  .add-schedule {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2);
  }

  .days {
    display: flex;
    gap: var(--space-2);
    font-size: 0.9em;
    color: var(--color-text-muted);
  }

  .days label {
    display: flex;
    align-items: center;
    gap: 2px;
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
