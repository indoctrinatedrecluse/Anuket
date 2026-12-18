// Journal viewer controller for the demo workspace.
//
// The viewer fetches entries from the local journal endpoint and renders
// them next to the `agent` status bar. It intentionally mirrors the
// `storage` record shape (kind | detail) so no translation layer is needed.

export interface JournalEntry {
  kind: string;
  detail: string;
  createdAt: number;
}

export interface ViewerState {
  entries: JournalEntry[];
  filter: string;
  loading: boolean;
}

export function createState(): ViewerState {
  return { entries: [], filter: "", loading: false };
}

export async function loadEntries(endpoint: string): Promise<JournalEntry[]> {
  const response = await fetch(endpoint);
  if (!response.ok) {
    throw new Error(`journal request failed: ${response.status}`);
  }
  return (await response.json()) as JournalEntry[];
}

export function filterEntries(entries: JournalEntry[], query: string): JournalEntry[] {
  const needle = query.trim().toLowerCase();
  if (!needle) {
    return entries;
  }
  return entries.filter((entry) => {
    const haystack = `${entry.kind} ${entry.detail}`.toLowerCase();
    return haystack.includes(needle);
  });
}

export function formatDetail(entry: JournalEntry): string {
  if (entry.kind === "denied") {
    return `awaiting approval · ${entry.detail}`;
  }
  if (entry.kind === "summary") {
    return `✓ ${entry.detail}`;
  }
  return entry.detail;
}

export function renderList(state: ViewerState, target: HTMLElement): void {
  const visible = filterEntries(state.entries, state.filter);
  if (visible.length === 0) {
    target.innerHTML = `<p class="empty">No ${
      state.loading ? "loaded" : "matching"
    } journal entries.</p>`;
    return;
  }
  const rows = visible.map((entry) => {
    const detail = formatDetail(entry);
    return `<li class="entry entry-${entry.kind}"><span class="kind">${entry.kind}</span><span class="detail">${detail}</span></li>`;
  });
  target.innerHTML = `<ul class="entries">${rows.join("")}</ul>`;
}

export function collectStats(entries: JournalEntry[]): Record<string, number> {
  const counts: Record<string, number> = {};
  for (const entry of entries) {
    counts[entry.kind] = (counts[entry.kind] ?? 0) + 1;
  }
  return counts;
}

export function statusLine(state: ViewerState): string {
  if (state.loading) {
    return "loading journal…";
  }
  const stats = collectStats(state.entries);
  const parts = Object.keys(stats)
    .sort()
    .map((kind) => `${kind}: ${stats[kind]}`);
  return parts.length > 0 ? parts.join(" · ") : "journal empty";
}
