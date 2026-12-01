<script lang="ts">
  import "../lib/styles/tokens.css";
  import { page } from "$app/state";
  import { Globe, Calendar, History, Settings } from "@lucide/svelte";

  let { children } = $props();

  const navItems = [
    { href: "/sites", label: "Sites", icon: Globe },
    { href: "/schedules", label: "Schedules", icon: Calendar },
    { href: "/history", label: "History", icon: History },
    { href: "/settings", label: "Settings", icon: Settings },
  ];
</script>

<div class="shell">
  <nav class="sidebar">
    <div class="brand">Aergia</div>
    <ul>
      {#each navItems as item (item.href)}
        <li>
          <a href={item.href} class:active={page.url.pathname.startsWith(item.href)}>
            <item.icon size={18} />
            <span>{item.label}</span>
          </a>
        </li>
      {/each}
    </ul>
  </nav>
  <main class="content">
    {@render children()}
  </main>
</div>

<style>
  .shell {
    display: flex;
    min-height: 100vh;
  }

  .sidebar {
    width: 200px;
    flex-shrink: 0;
    background-color: var(--color-surface);
    border-right: 1px solid var(--color-border);
    padding: var(--space-3);
  }

  .brand {
    font-weight: 700;
    font-size: 1.25rem;
    padding: var(--space-2) var(--space-2) var(--space-4);
  }

  .sidebar ul {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: var(--space-1);
  }

  .sidebar a {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    padding: var(--space-2) var(--space-3);
    border-radius: var(--radius-sm);
    color: var(--color-text);
    text-decoration: none;
    font-weight: 500;
  }

  .sidebar a:hover {
    background-color: var(--color-bg);
  }

  .sidebar a.active {
    background-color: var(--color-accent);
    color: var(--color-surface);
  }

  .content {
    flex: 1;
    padding: var(--space-5);
    overflow-y: auto;
  }
</style>
