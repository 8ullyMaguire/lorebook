<!--
  The app's single route, in two states: a chooser until a library is open,
  then the library view.

  One route rather than two because the choice is a mode, not a place: opening a
  library replaces the chooser, and closing it returns there. A router would add
  a navigation model for a two-state switch.
-->
<script lang="ts">
  import { open } from '@tauri-apps/plugin-dialog';
  import { library, PAGE_SIZE } from '$lib/library.svelte';
  import { inbox } from '$lib/inbox.svelte';
  import type { Book } from '$lib/api';

  let page = $state(0);
  let detail = $state<Book | null>(null);
  let view = $state<'library' | 'inbox'>('library');
  let openReadOnly = $state(false);

  /** Pick a directory and hand it to the right action. */
  async function pick(mode: 'open' | 'create') {
    const picked = await open({
      directory: true,
      multiple: false,
      title: mode === 'open' ? 'Open Calibre library' : 'Create library'
    });
    // Tauri returns null on cancel. Cancelling is not an error and must not put
    // a message on screen.
    if (typeof picked !== 'string') return;
    if (mode === 'open') await library.open(picked, openReadOnly);
    else await library.create(picked);
    page = 0;
    detail = null;
    view = 'library';
    if (library.isOpen) await inbox.refresh();
  }

  /** Pick a folder to scan, then show what the scan found. */
  async function scan() {
    const picked = await open({
      directory: true,
      multiple: false,
      title: 'Scan a folder into this library'
    });
    if (typeof picked !== 'string') return;
    await inbox.scan(picked);
    await library.reload();
    view = 'inbox';
  }

  async function resolve(item: number, action: 'merge' | 'keep_separate' | 'defer') {
    await inbox.resolve(item, action);
    await library.reload();
    detail = null;
  }

  /**
   * Pick a file for a missing source.
   *
   * The backend refuses different bytes unless `force` is set, so a wrong pick
   * is recoverable: the first attempt reports the mismatch and changes nothing,
   * and this asks once before retrying. A format mismatch is never forced.
   */
  async function locate(source: number, title: string) {
    const picked = await open({
      directory: false,
      multiple: false,
      title: `Locate ${title}`
    });
    if (typeof picked !== 'string') return;

    const located = await inbox.locate(source, picked);
    if (located) {
      await library.reload();
      return;
    }
    const why = (inbox.error ?? '').toLowerCase();
    if (why.includes('differ') && confirm('That file has different contents. Use it anyway?')) {
      if (await inbox.locate(source, picked, true)) await library.reload();
    }
  }

  async function select(id: number) {
    await library.select(id);
    detail = library.selected;
  }

  async function close() {
    await library.close();
    detail = null;
    page = 0;
    view = 'library';
  }

  const pageBooks = $derived(
    library.isOpen ? library.books.slice(page * PAGE_SIZE, (page + 1) * PAGE_SIZE) : []
  );

  function fmt(ms: number | null) {
    if (ms === null) return '\u2014';
    return new Date(ms).toISOString().slice(0, 10);
  }
</script>

{#if !library.isOpen}
  <main class="chooser">
    <h1>Lorebook</h1>
    <p class="sub">A local ebook library that reads and writes Calibre libraries directly.</p>
    <div class="actions">
      <button onclick={() => pick('open')} disabled={library.loading}>Open library\u2026</button>
      <button onclick={() => pick('create')} disabled={library.loading} class="secondary">
        Create library\u2026
      </button>
    </div>
    <label class="check">
      <input type="checkbox" bind:checked={openReadOnly} />
      read-only (no edits, no scan, no import)
    </label>
    {#if library.error}<p class="error" role="alert">{library.error}</p>{/if}
  </main>
{:else}
  <main class="library">
    <header>
      <span class="path" title={library.path ?? ''}>{library.path}</span>
      <span class="count">{library.total} books</span>
      {#if library.readOnly}<span class="badge">read-only</span>{/if}
      {#if !library.readOnly}
        <button onclick={scan} disabled={inbox.loading} class="secondary">scan\u2026</button>
      {/if}
      <button
        onclick={() => (view = view === 'inbox' ? 'library' : 'inbox')}
        class="secondary"
      >
        inbox{inbox.count > 0 ? ` (${inbox.count})` : ''}
      </button>
      <button onclick={close} class="link">close</button>
    </header>

    {#if library.error}
      <p class="error" role="alert">
        {library.error}
        <button onclick={() => library.clearError()} class="link">dismiss</button>
      </p>
    {/if}
    {#if inbox.error}
      <p class="error" role="alert">
        {inbox.error}
        <button onclick={() => inbox.clearError()} class="link">dismiss</button>
      </p>
    {/if}

    {#if view === 'inbox'}
      <section class="inbox">
        <div class="inbox-head">
          <h2>Inbox</h2>
          <span class="count">{inbox.count} unresolved</span>
        </div>

        {#if inbox.report}
          <p class="report">
            Last scan: {inbox.report.added} added, {inbox.report.updated} updated,
            {inbox.report.missing} missing, {inbox.report.inboxProposed} proposed.
            {#if inbox.report.warnings.length > 0}
              <span class="badge">{inbox.report.warnings.length} metadata warnings</span>
            {/if}
          </p>
        {/if}

        {#each inbox.view.pairs as pair (pair.inboxItem)}
          <article class="pair">
            <h3>{pair.bookTitle} <span class="versus">\u2194</span> {pair.otherBookTitle}</h3>
            <p class="evidence">{pair.evidence}</p>
            <p class="meta">
              {pair.reason} \u00b7 confidence {Math.round(pair.confidence * 100)}%
              {#if pair.bookFormat && pair.otherFormat}
                \u00b7 {pair.bookFormat} + {pair.otherFormat}
              {/if}
            </p>
            <div class="actions">
              <button onclick={() => resolve(pair.inboxItem, 'merge')} disabled={inbox.loading}>
                merge
              </button>
              <button
                onclick={() => resolve(pair.inboxItem, 'keep_separate')}
                disabled={inbox.loading}
                class="secondary"
              >
                keep separate
              </button>
              <button
                onclick={() => resolve(pair.inboxItem, 'defer')}
                disabled={inbox.loading}
                class="link"
              >
                defer
              </button>
            </div>
          </article>
        {/each}

        {#each inbox.view.items as item (item.id)}
          <article class="pair">
            <h3>{item.bookTitle || `book ${item.book}`}</h3>
            <p class="evidence">{item.reason}{item.suggestion ? `: ${item.suggestion}` : ''}</p>
            <p class="meta">confidence {Math.round(item.confidence * 100)}%</p>
          </article>
        {/each}

        {#if inbox.count === 0}
          <p class="empty">Nothing waiting. Scan a folder to add books.</p>
        {/if}

        {#if inbox.missing.length > 0}
          <div class="inbox-head">
            <h2>Missing files</h2>
            <span class="count">{inbox.missing.length}</span>
          </div>
          {#each inbox.missing as source (source.source)}
            <article class="pair">
              <h3>{source.bookTitle}</h3>
              <p class="meta">{source.format} \u00b7 {source.path}</p>
              <div class="actions">
                {#if !library.readOnly}
                  <button
                    onclick={() => locate(source.source, source.bookTitle)}
                    disabled={inbox.loading}
                  >
                    locate file\u2026
                  </button>
                {/if}
              </div>
            </article>
          {/each}
        {/if}
      </section>
    {:else}
    <div class="body">
      <section class="list">
        <table>
          <thead>
            <tr><th>Title</th><th>Authors</th><th>Formats</th></tr>
          </thead>
          <tbody>
            {#each pageBooks as book (book.id)}
              <tr class:selected={detail?.id === book.id} onclick={() => select(book.id)}>
                <td>{book.title}</td>
                <td>{book.authors.join(', ') || '\u2014'}</td>
                <td class="formats">{book.formats.join(' ') || '\u2014'}</td>
              </tr>
            {:else}
              <tr><td colspan="3" class="empty">No books in this library yet.</td></tr>
            {/each}
          </tbody>
        </table>

        {#if library.pageCount > 1}
          <nav>
            <button onclick={() => (page = Math.max(0, page - 1))} disabled={page === 0}>
              \u2039 Prev
            </button>
            <span>Page {page + 1} of {library.pageCount}</span>
            <button
              onclick={() => (page = Math.min(library.pageCount - 1, page + 1))}
              disabled={page + 1 >= library.pageCount}
            >
              Next \u203a
            </button>
          </nav>
        {/if}
      </section>

      <aside class="detail">
        {#if detail}
          <h2>{detail.title}</h2>
          <dl>
            <dt>Authors</dt><dd>{detail.authors.join(', ') || '\u2014'}</dd>
            <dt>Series</dt>
            <dd>{detail.series ? `${detail.series} #${detail.seriesIndex}` : '\u2014'}</dd>
            <dt>Formats</dt><dd>{detail.formats.join(', ') || '\u2014'}</dd>
            <dt>Tags</dt><dd>{detail.tags.join(', ') || '\u2014'}</dd>
            <dt>Added</dt><dd>{fmt(detail.timestampMs)}</dd>
            <dt>Published</dt><dd>{fmt(detail.pubdateMs)}</dd>
            <dt>Calibre id</dt><dd>{detail.id}</dd>
          </dl>
          {#if !library.readOnly}
            <button
              onclick={() => library.importBook(detail!.id)}
              disabled={library.loading}
              class="secondary"
            >
              import to Calibre
            </button>
            <p class="meta">Copies the scanned file into the library; Calibre can then open it.</p>
          {/if}
        {:else}
          <p class="empty">Select a book to see its details.</p>
        {/if}
      </aside>
    </div>
    {/if}
  </main>
{/if}

<style>
  /* Estate design tokens (rust/commons/ui/tokens). Values only: every colour and length here is a token,
     so this page cannot drift from the rest of the estate. See the estate master prompt, rule 4. */
  @import "../../../../commons/ui/tokens/tokens.css";

  :global(body) { margin: 0; background: var(--bg); color: var(--text); font-family: var(--font-sans); }
  button {
    padding: var(--space-2) var(--space-4); font: inherit; font-size: var(--size-sm);
    border: 1px solid var(--border-strong); border-radius: var(--radius-sm);
    background: var(--surface); color: var(--text); cursor: pointer;
    transition: background var(--duration-fast) var(--ease);
  }
  button:hover:not(:disabled) { background: var(--surface-raised); }
  button:disabled { color: var(--text-faint); cursor: default; }
  :focus-visible { outline: 2px solid var(--focus); outline-offset: 2px; }
  .link { background: none; border: none; color: var(--accent); cursor: pointer; padding: 0; }
  .error {
    background: color-mix(in srgb, var(--danger) 14%, var(--bg)); color: var(--danger); margin: 0;
    padding: var(--space-2) var(--space-4); display: flex; gap: var(--space-3); align-items: baseline;
  }

  .chooser {
    display: flex; flex-direction: column; align-items: center;
    justify-content: center; height: 100vh; gap: var(--space-3);
  }
  .chooser h1 { margin: 0; font-size: var(--size-2xl); line-height: var(--leading-tight); }
  .sub { margin: 0 0 var(--space-4); color: var(--text-muted); }
  .check {
    display: flex; gap: var(--space-2); align-items: center;
    color: var(--text-muted); font-size: var(--size-sm); cursor: pointer;
  }
  .actions { display: flex; gap: var(--space-3); }
  .secondary { background: transparent; }

  .library { height: 100vh; display: flex; flex-direction: column; }
  header {
    display: flex; gap: var(--space-4); align-items: center;
    padding: var(--space-2) var(--space-4); border-bottom: 1px solid var(--border);
  }
  .path { flex: 1; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--text-muted); }
  .count { color: var(--text-muted); font-variant-numeric: tabular-nums; }
  .badge {
    padding: 0 var(--space-2); border: 1px solid var(--border);
    border-radius: var(--radius-sm); color: var(--text-muted);
    font-size: var(--size-xs); text-transform: uppercase; letter-spacing: 0.04em;
  }
  .body { display: flex; flex: 1; min-height: 0; }
  .list { flex: 1; overflow: auto; }
  table { width: 100%; border-collapse: collapse; }
  th {
    text-align: left; padding: var(--space-1) var(--space-3);
    border-bottom: 1px solid var(--border); color: var(--text-muted); font-weight: 500;
    position: sticky; top: 0; background: var(--bg);
  }
  td { padding: var(--space-1) var(--space-3); border-bottom: 1px solid var(--border); }
  tbody tr { cursor: pointer; }
  tbody tr:hover { background: var(--surface); }
  tbody tr.selected { background: var(--surface-raised); }
  .formats { font-family: var(--font-mono); color: var(--text-muted); }
  .empty { color: var(--text-faint); padding: var(--space-4); }
  nav { display: flex; gap: var(--space-4); align-items: center; justify-content: center; padding: var(--space-3); }
  nav button:disabled { color: var(--text-faint); cursor: default; }
  .detail { width: 22rem; border-left: 1px solid var(--border); padding: var(--space-4); overflow: auto; }
  .detail h2 { margin-top: 0; font-size: var(--size-lg); }
  dl { display: grid; grid-template-columns: 6rem 1fr; gap: 0.35rem var(--space-3); }
  dt { color: var(--text-muted); }
  dd { margin: 0; overflow-wrap: anywhere; }

  .inbox { flex: 1; overflow: auto; padding: var(--space-4); max-width: 52rem; width: 100%; margin: 0 auto; }
  .inbox-head { display: flex; align-items: baseline; justify-content: space-between; margin: var(--space-3) 0 var(--space-2); }
  .inbox-head h2 { margin: 0; font-size: var(--size-lg); }
  .report { color: var(--text-muted); margin: 0 0 var(--space-3); }
  .pair {
    border: 1px solid var(--border); border-radius: var(--radius-sm);
    padding: var(--space-3); margin-bottom: var(--space-3);
  }
  .pair h3 { margin: 0 0 var(--space-1); font-size: var(--size-md); }
  .versus { color: var(--text-faint); }
  .evidence { margin: 0 0 var(--space-1); }
  .meta { margin: 0 0 var(--space-2); color: var(--text-muted); font-size: var(--size-sm); }
  .pair .actions { display: flex; gap: var(--space-2); }
</style>
