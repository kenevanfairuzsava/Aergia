# Setup & safety guide

This walks through configuring Aergia for a real attendance site, from adding the site to a
first scheduled run, and explains exactly what Aergia will and will not do on your behalf.
Everything here matches the app as shipped (the **Sites**, **Schedules**, **History**, and
**Settings** screens) — nothing described is a planned or future feature.

## 1. Add a site and an account

On the **Sites** screen:

1. Fill in a site name and its base URL (`https://...`) and click **Add site**.
2. Under the new site's **accounts** section, add the account you check in with: a label (for
   your own reference), the site's username, and its password. The password is encrypted at
   rest with Windows DPAPI and is never shown again in the UI — only the label and username are
   displayed afterward.

You can add more than one site, and more than one account per site, from the same installation.

## 2. Confirm the page selectors

Still on the Sites screen, each site has a **Page selectors** section with five kinds:

- `login_username`, `login_password`, `login_submit` — the login form's fields and submit
  button
- `checkin_status` — the element whose text tells Aergia (and you) whether attendance is
  recorded
- `human_verification` — optional; only fill this in if the site sometimes shows a CAPTCHA, OTP,
  or MFA prompt (see [What Aergia refuses to do](#what-aergia-refuses-to-do) below)

Click **Open picker** to launch a real, visible browser window on the site. Click **Pick on
page** next to a kind, then click the matching element in that browser window — Aergia captures
a CSS selector for it and fills the field in. You can also type a selector in by hand and click
**Save**. Close the picker when you're done confirming selectors.

### Optional: custom check-in steps

If a single click on `checkin_status` isn't enough to check in (for example, the site needs a
checkbox ticked first, or a value typed into a field), add a **Check-in steps** sequence: each
step is either **Click** or **Fill** against a CSS selector you supply, run in the order you put
them in. Leave this empty to use the default: one click on the `checkin_status` selector.

## 3. Choose which account logs in, and allow automation

Under **Login configuration**, pick which of the site's accounts automated runs should use, and
click **Save**. If required selectors are missing, the page tells you exactly what's still
needed before a run can proceed ("Not ready to run: ...").

Two independent switches control whether Aergia will actually touch this site:

- **Allowed to automate** — the allowlist. Off by default for every new site; automation is
  blocked (manual and scheduled runs alike) until you turn this on.
- **Prohibits automation (compliance)** — a flag *you* set when a site's own terms don't permit
  automation. When this is on, runs are blocked regardless of the allowlist switch, and the
  screen shows a standing warning on that site.

A site needs the allowlist switch on, and the compliance switch off, before any run — manual or
scheduled — will launch a browser at all.

## 4. Try it: "Test this setup" and "Run now"

Once a site is ready, two buttons appear under **Run**:

- **Test this setup** runs the full login + check-in workflow exactly as a real run would, but
  its result is never written to attendance history — use it to confirm everything works without
  affecting your records.
- **Run now** runs the same workflow for real and records the result.

While a run is in progress you'll see its current phase (logging in, checking, running, verifying
one of these), and afterward its result, including whether it was skipped because attendance was
already recorded (see [Verification, not assumption](#verification-not-assumption)).

## 5. Set a schedule

On the **Schedules** screen, each site with a login configured gets a form: pick a time of day,
a timezone (defaults to your system's), and one or more days of the week, then click **Add
schedule**. A site can have several schedules. If the app wasn't running when a scheduled time
arrived, that screen shows "A scheduled run was missed" for the affected account; if the site is
compliance-prohibited, it shows a reminder to check in manually instead, and never launches a
browser.

## 6. Review history and export a report

The **History** screen lists every run (manual, scheduled, or missed), filterable by site and by
outcome (Succeeded, Failed, Skipped, Awaiting human verification, ...). Pick a date range and
click **Export** to save a CSV of the filtered attendance records to a location you choose.

## 7. Multiple profiles on one machine

If you've configured more than one site/account, the **Settings** screen lets you pick an
**active profile**. Schedules and History then scope themselves to just that profile; leave it
on "All profiles" to keep seeing everything, as before.

---

## Safety guardrails

Aergia is built to only do what you've explicitly permitted, and to never claim success it
hasn't verified. Concretely:

### What Aergia refuses to do

- **Never bypasses CAPTCHA, OTP, or MFA.** If a confirmed `human_verification` selector is
  showing text after login, Aergia pauses the run and waits — up to 5 minutes — for *you* to
  clear it in the visible browser window. It never clicks, fills, or otherwise interacts with
  that element itself. If it doesn't clear in time, the run ends with the status **"Awaiting
  human verification"** rather than retrying or guessing.
- **Never spoofs location or physical presence**, and never acts on a site you haven't
  explicitly configured selectors and an account for.
- **Never automates a site you haven't allowed.** Every site starts with automation off; you
  must turn on "Allowed to automate" yourself.
- **Always honors a compliance flag you set.** Marking a site "Prohibits automation" blocks every
  manual and scheduled run for it, even if it's also on the allowlist — the prohibition always
  wins.
- **The browser window is always visible.** Aergia drives your own already-installed Chrome or
  Edge over CDP, in a normal, visible window — never headless, and never a bundled/downloaded
  copy of Chromium.

### Verification, not assumption

Before acting, Aergia reads the `checkin_status` element to check whether attendance is already
recorded for today; if so, it skips the click entirely and records the run as **"Skipped (already
checked in)"** rather than clicking again. After acting, it reads that same element again and
reports success or failure based on what the real website actually shows — a click that didn't
error is not, by itself, treated as a success.

### If something goes wrong

A scheduled run that hits a transient failure can retry automatically: set **"Max retries"** and
the **"Delay between retries"** per site under its retry-policy fields on the Sites screen (both
default to 0 retries / 60s delay, i.e. no retry, until you set them).
