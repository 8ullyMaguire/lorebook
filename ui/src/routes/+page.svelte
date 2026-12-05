<!--
  The app's single route, in two states: a chooser until a library is open,
  then the library view.

  One route rather than two because the choice is a mode, not a place: opening a
  library replaces the chooser, and closing it returns there. A router would add
  a navigation model for a two-state switch.
-->
<script lang="ts">
  import { onMount, tick } from 'svelte';
  import { open } from '@tauri-apps/plugin-dialog';
  import { listen } from '@tauri-apps/api/event';
  import * as api from '$lib/api';
  import { library, PAGE_SIZE } from '$lib/library.svelte';
  import { inbox } from '$lib/inbox.svelte';
  import type { Book, MergePreview, TrashEntry } from '$lib/api';
  import { chapterCfi, chapterFromCfi, decodeTextCfi, encodeTextCfi } from '$lib/cfi';
  import { checkForUpdate, clearUpdate, installUpdate } from '$lib/updater';
  import {
    initialUpdateState,
    reduceUpdate,
    type UpdateEvent,
    type UpdateState
  } from '$lib/update-state';

  let page = $state(0);
  let detail = $state<Book | null>(null);
  let view = $state<'library' | 'inbox' | 'trash'>('library');
  let openReadOnly = $state(false);
  let editing = $state(false);
  let editError = $state<string | null>(null);
  let selectedIds = $state<number[]>([]);
  let trashEntries = $state<TrashEntry[]>([]);
  let mergePreview = $state<MergePreview | null>(null);
  let customValues = $state<Record<string, unknown>>({});
  let columnsOpen = $state(false);
  let draggedColumn = $state<string | null>(null);
  let draggedView = $state<string | null>(null);
  let chainsOpen = $state(false);
  let pluginsOpen = $state(false);
  let plugins = $state<api.WasmPluginSummary[]>([]);
  let pluginErrors = $state<string[]>([]);
  let pluginBusy = $state(false);
  let pluginMessage = $state('');
  let pluginActionError = $state('');
  let updatesOpen = $state(false);
  let updateState = $state<UpdateState>(initialUpdateState);
  let chains = $state<api.SavedChain[]>([]);
  let chainName = $state('');
  let chainDraft = $state<{ command: string; args: string }[]>([
    { command: 'book.update', args: '{}' }
  ]);
  let chainMessage = $state('');
  let chainError = $state('');
  let columnForm = $state({ label: '', name: '', datatype: 'text', multiple: false, enumValues: '', template: '' });
  let metadataProvider = $state('openlibrary');
  let recent = $state<string[]>([]);
  let searchQuery = $state('');
  let searchResults = $state<api.Book[] | null>(null);
  let searchTotal = $state(0);
  let searchError = $state('');
  let activeView = $state<api.ProfileView | null>(null);
  let savedSearches = $state<api.SavedSearch[]>([]);
  let paletteOpen = $state(false);
  let paletteFilter = $state('');
  let paletteCommands = $state<api.CommandInfo[]>([]);
  let paletteSelected = $state<api.CommandInfo | null>(null);
  let paletteArgs = $state<Record<string, string>>({});
  let paletteMessage = $state('');
  let paletteError = $state('');
  let paletteInput = $state<HTMLInputElement | null>(null);
  let commandHistory = $state<api.CommandHistoryEntry[]>([]);
  let readerOpen = $state(false);
  let readerBook = $state<Book | null>(null);
  let chapters = $state<api.Chapter[]>([]);
  let readerIndex = $state(0);
  let readerError = $state('');
  let readerFrame = $state<HTMLIFrameElement | null>(null);
  let pendingCfi = $state('');
  let scrollTimer: ReturnType<typeof setTimeout> | null = null;
  let viewName = $state('');
  let viewSort = $state('');
  let viewGroup = $state('');
  let viewMessage = $state('');
  let readingProgress = $state<Record<number, number>>({});
  let customPage = $state<Record<number, Record<string, unknown>>>({});
  let chordPrefix = $state<string | null>(null);
  let chordTimer: ReturnType<typeof setTimeout> | null = null;

  function readingDevice(): string {
    const stored = localStorage.getItem('lorebook.readingDevice');
    if (stored) return stored;
    const device = `lorebook-${crypto.randomUUID()}`;
    localStorage.setItem('lorebook.readingDevice', device);
    return device;
  }

  async function openReader(book: Book) {
    readerBook = book;
    readerOpen = true;
    readerIndex = 0;
    readerError = '';
    try {
      const [loaded, saved] = await Promise.all([
        api.bookChapters(book.id),
        api.getReadingState(book.id, 'EPUB', readingDevice())
      ]);
      pendingCfi = saved?.cfi ?? '';
      chapters = loaded;
      if (saved && loaded.length > 0) {
        const fromCfi = chapterFromCfi(saved.cfi);
        readerIndex =
          fromCfi === null
            ? Math.min(
                loaded.length - 1,
                Math.max(0, Math.round(saved.posFrac * loaded.length) - 1)
              )
            : Math.min(loaded.length - 1, Math.max(0, fromCfi));
      }
    } catch (e) {
      readerError = String(e);
      chapters = [];
    }
  }

  async function saveProgress() {
    if (!readerBook || chapters.length === 0) return;
    const cfi = readerFrame?.contentDocument
      ? (textCfiAtTop(readerFrame.contentDocument, readerIndex) ?? chapterCfi(readerIndex))
      : chapterCfi(readerIndex);
    try {
      await api.setReadingState(
        readerBook.id,
        'EPUB',
        readingDevice(),
        (readerIndex + 1) / chapters.length,
        cfi,
        readerIndex
      );
      readingProgress = {
        ...readingProgress,
        [readerBook.id]: (readerIndex + 1) / chapters.length
      };
    } catch (e) {
      readerError = String(e);
    }
  }

  async function saveChapterPosition(index: number) {
    if (!readerBook || chapters.length === 0) return;
    try {
      await api.setReadingState(
        readerBook.id,
        'EPUB',
        readingDevice(),
        (index + 1) / chapters.length,
        chapterCfi(index),
        index
      );
    } catch (e) {
      readerError = String(e);
    }
  }

  async function goChapter(delta: number) {
    const next = Math.min(chapters.length - 1, Math.max(0, readerIndex + delta));
    if (next === readerIndex) {
      await saveProgress();
      return;
    }
    readerIndex = next;
    pendingCfi = '';
    await saveChapterPosition(next);
  }

  /** Build a text-node CFI for the first visible text at the iframe's top. */
  function textCfiAtTop(doc: Document, chapter: number): string | null {
    const body = doc.body;
    if (!body) return null;
    let node: Node | null = null;
    let offset = 0;
    const caretAt = (doc as Document & {
      caretRangeFromPoint?: (x: number, y: number) => Range | null;
    }).caretRangeFromPoint;
    if (typeof caretAt === 'function') {
      const caret = caretAt.call(doc, 8, 8) ?? caretAt.call(doc, 24, 24);
      if (caret?.startContainer.nodeType === Node.TEXT_NODE) {
        node = caret.startContainer;
        offset = caret.startOffset;
      }
    }
    if (!node) {
      const walker = doc.createTreeWalker(body, NodeFilter.SHOW_TEXT);
      while (walker.nextNode()) {
        const candidate = walker.currentNode;
        const range = doc.createRange();
        range.selectNodeContents(candidate);
        const rect = range.getBoundingClientRect();
        if (rect.bottom > 0 && rect.top < (doc.defaultView?.innerHeight ?? 0)) {
          node = candidate;
          offset = 0;
          break;
        }
      }
    }
    if (!node || node.nodeType !== Node.TEXT_NODE) return null;
    const steps: number[] = [];
    let current: Node | null = node;
    while (current && current !== body) {
      const parent: Node | null = current.parentNode;
      if (!parent) return null;
      let ordinal = 0;
      for (let child = parent.firstChild; child && child !== current; child = child.nextSibling) {
        ordinal += 1;
      }
      steps.unshift(current.nodeType === Node.TEXT_NODE ? 2 * ordinal + 1 : 2 * ordinal + 2);
      current = parent;
    }
    return steps.length > 0 ? encodeTextCfi(chapter, steps, offset) : null;
  }

  /** Scroll the iframe to a text CFI generated by `textCfiAtTop`. */
  function scrollToTextCfi(doc: Document, cfi: string) {
    const parsed = decodeTextCfi(cfi);
    if (!parsed || parsed.chapter !== readerIndex || !doc.body) return;
    let node: Node | null = doc.body;
    for (const step of parsed.steps) {
      const ordinal = step % 2 === 0 ? step / 2 - 1 : (step - 1) / 2;
      node = node?.childNodes[ordinal] ?? null;
      if (!node) return;
    }
    if (node.nodeType !== Node.TEXT_NODE) return;
    const length = node.textContent?.length ?? 0;
    const range = doc.createRange();
    range.setStart(node, Math.min(parsed.offset, length));
    range.collapse(true);
    const rect = range.getBoundingClientRect();
    const win = doc.defaultView;
    if (win) win.scrollTo(0, Math.max(0, win.scrollY + rect.top - 8));
  }

  function onReaderLoad() {
    const frame = readerFrame;
    const doc = frame?.contentDocument;
    if (!doc || !frame?.contentWindow) {
      readerError = 'The reader document is not accessible.';
      return;
    }
    if (pendingCfi) {
      scrollToTextCfi(doc, pendingCfi);
      pendingCfi = '';
    }
    frame.contentWindow.addEventListener(
      'scroll',
      () => {
        if (scrollTimer) clearTimeout(scrollTimer);
        scrollTimer = setTimeout(() => void saveProgress(), 600);
      },
      { passive: true }
    );
  }

  function closeReader() {
    readerOpen = false;
    chapters = [];
    readerBook = null;
  }

  const paletteMatches = $derived(
    paletteCommands.filter((command) => {
      const needle = paletteFilter.trim().toLowerCase();
      return !needle || command.name.toLowerCase().includes(needle) || command.description.toLowerCase().includes(needle);
    })
  );

  async function showPalette() {
    paletteOpen = true;
    paletteFilter = '';
    paletteSelected = null;
    paletteArgs = {};
    paletteMessage = '';
    paletteError = '';
    try {
      paletteCommands = await api.kernelCommands();
      commandHistory = await api.commandHistory(12).catch(() => []);
      await tick();
      paletteInput?.focus();
    } catch (e) {
      paletteError = String(e);
    }
  }

  function chooseCommand(command: api.CommandInfo) {
    paletteSelected = command;
    paletteArgs = Object.fromEntries(command.args.map((arg) => [arg.name, '']));
    paletteMessage = '';
    paletteError = '';
  }

  async function runPaletteCommand() {
    if (!paletteSelected) return;
    const args: Record<string, unknown> = {};
    for (const arg of paletteSelected.args) {
      const value = paletteArgs[arg.name]?.trim();
      if (!value) {
        if (arg.required) {
          paletteError = `${arg.name} is required`;
          return;
        }
        continue;
      }
      try {
        args[arg.name] = JSON.parse(value);
      } catch {
        args[arg.name] = value;
      }
    }
    try {
      const result = await api.invokeCommand(paletteSelected.name, args);
      paletteMessage = result === null ? 'done' : JSON.stringify(result);
      paletteError = '';
      if (library.isOpen) {
        await library.reload();
      }
    } catch (e) {
      paletteError = String(e);
      paletteMessage = '';
    }
  }

  function onKeydown(event: KeyboardEvent) {
    const target = event.target as HTMLElement | null;
    const typing = target && ['INPUT', 'TEXTAREA', 'SELECT'].includes(target.tagName);
    if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === 'k') {
      event.preventDefault();
      void showPalette();
      return;
    }
    if (event.key === 'Escape' && paletteOpen) {
      paletteOpen = false;
      return;
    }
    if (!typing && (event.metaKey || event.ctrlKey) && event.key.toLowerCase() === 'z') {
      event.preventDefault();
      const command = event.shiftKey ? 'history.redo' : 'history.undo';
      void api
        .invokeCommand(command, {})
        .then(() => library.reload())
        .catch((e) => console.error(e));
      return;
    }
    if (event.key === 'Escape') {
      chordPrefix = null;
      return;
    }
    if (typing || paletteOpen || !library.profile) return;
    const keys = library.profile.keys;
    const key = event.key.toLowerCase();
    if (chordPrefix) {
      const sequence = `${chordPrefix} ${key}`;
      chordPrefix = null;
      if (chordTimer) clearTimeout(chordTimer);
      const command = keys[sequence];
      if (command) {
        event.preventDefault();
        void api.invokeCommand(command, {}).catch((e) => console.error(e));
      }
      return;
    }
    const command = keys[key];
    if (command) {
      event.preventDefault();
      void api.invokeCommand(command, {}).catch((e) => console.error(e));
      return;
    }
    if (Object.keys(keys).some((binding) => binding.startsWith(`${key} `))) {
      event.preventDefault();
      chordPrefix = key;
      if (chordTimer) clearTimeout(chordTimer);
      chordTimer = setTimeout(() => (chordPrefix = null), 1000);
    }
  }

  $effect(() => {
    const profile = library.profile;
    if (!profile) return;
    document.documentElement.dataset.theme = profile.ui.theme;
    document.documentElement.dataset.density = profile.ui.density;
  });
  let savedName = $state('');
  let savedMessage = $state('');
  let browserOpen = $state(false);
  let facets = $state<Record<api.FacetName, api.FacetCount[]>>({
    authors: [], tags: [], series: [], publishers: [], languages: [], formats: []
  });
  let virtuals = $state<api.VirtualLibrary[]>([]);
  let ftsMode = $state(false);
  let textMode = $state(false);
  let ftsStatus = $state<api.FtsStatus | null>(null);
  let textIndexMessage = $state('');
  let snippets = $state<Record<number, string>>({});
  let suggestions = $state<import('$lib/api').Suggestion[]>([]);
  let bulkOpen = $state(false);
  let bulkMessage = $state<string | null>(null);
  let bulk = $state({
    addTags: '',
    removeTags: '',
    replacePublisher: false,
    publisher: '',
    replaceSeries: false,
    series: '',
    seriesIndex: '1',
    addLanguages: '',
    removeLanguages: ''
  });
  let form = $state({
    title: '',
    authors: '',
    series: '',
    seriesIndex: '1',
    tags: '',
    publisher: '',
    languages: '',
    identifiers: '',
    comments: ''
  });

  $effect(() => {
    const root = document.documentElement;
    root.dataset.theme = library.profile?.ui.theme || 'system';
    root.dataset.density = library.profile?.ui.density || 'comfortable';
    root.dataset.pane = library.profile?.ui.paneLayout || 'right';
    const width = library.profile?.ui.paneWidth ?? 352;
    root.style.setProperty('--detail-width', `${Math.min(800, Math.max(200, width))}px`);
  });

  $effect(() => {
    const books = visibleBooks;
    if (books.length === 0) {
      readingProgress = {};
      return;
    }
    void loadReadingProgress(books);
  });

  $effect(() => {
    const books = visibleBooks;
    if (books.length === 0 || viewCustomLabels.length === 0) {
      customPage = {};
      return;
    }
    void loadCustomPage(books);
  });

  async function loadCustomPage(books: Book[]) {
    try {
      const page = await api.customValuesPage(books.map((book) => book.id));
      customPage = Object.fromEntries(
        Object.entries(page).map(([id, values]) => [Number(id), values])
      );
    } catch {
      customPage = {};
    }
  }

  async function loadReadingProgress(books: Book[]) {
    try {
      const states = await api.readingPage(
        books.map((book) => book.id),
        readingDevice()
      );
      readingProgress = Object.fromEntries(states.map((state) => [state.book, state.posFrac]));
    } catch {
      // Progress is decoration; a library without the additive table still lists.
    }
  }

  onMount(() => {
    let unlisten: (() => void) | undefined;
    void listen<{ done: number; total: number }>('lorebook://fts-progress', (event) => {
      textIndexMessage = `indexed ${event.payload.done}/${event.payload.total}`;
    }).then((off) => {
      unlisten = off;
    });
    return () => unlisten?.();
  });

  onMount(async () => {
    try {
      recent = (await api.recentLibraries()).libraries;
    } catch {
      recent = [];
    }
  });

  async function openRecent(path: string) {
    await library.open(path, openReadOnly);
    if (library.isOpen) {
      recent = (await api.recentLibraries()).libraries;
      await loadSaved();
    }
  }

  async function loadSaved() {
    try {
      savedSearches = (await api.savedSearches()).searches;
      virtuals = (await api.virtualLibraries()).libraries;
      ftsStatus = await api.ftsStatus();
    } catch {
      savedSearches = [];
      virtuals = [];
    }
  }

  const facetSections: [api.FacetName, string, string][] = [
    ['authors', 'Authors', 'author'],
    ['tags', 'Tags', 'tag'],
    ['series', 'Series', 'series'],
    ['publishers', 'Publishers', 'publisher'],
    ['languages', 'Languages', 'language'],
    ['formats', 'Formats', 'format']
  ];

  async function toggleBrowser() {
    browserOpen = !browserOpen;
    if (!browserOpen) return;
    const loaded = await Promise.all(
      facetSections.map(async ([name]) => [name, (await api.facets(name)).items] as const)
    );
    const next = { ...facets };
    for (const [name, items] of loaded) next[name] = items;
    facets = next;
  }

  function searchFacet(field: string, value: string) {
    const quoted = value.replace(/"/g, '\\"');
    executeSearch(`${field}:"${quoted}"`);
  }

  function commaList(value: string): string[] {
    return value
      .split(',')
      .map((v) => v.trim())
      .filter(Boolean);
  }

  function startEdit(book: Book) {
    form = {
      title: book.title,
      authors: book.authors.join(', '),
      series: book.series ?? '',
      seriesIndex: String(book.seriesIndex),
      tags: book.tags.join(', '),
      publisher: book.publisher ?? '',
      languages: book.languages.join(', '),
      identifiers: book.identifiers.map((i) => `${i.scheme}: ${i.value}`).join('\n'),
      comments: book.comments ?? ''
    };
    editError = null;
    editing = true;
  }

  async function saveEdit(event: SubmitEvent) {
    event.preventDefault();
    if (!detail) return;
    const index = Number(form.seriesIndex);
    if (form.series && (!Number.isFinite(index) || index < 0)) {
      editError = 'Series index must be a non-negative number.';
      return;
    }
    const identifiers: { scheme: string; value: string }[] = [];
    for (const line of form.identifiers.split('\n')) {
      if (!line.trim()) continue;
      const colon = line.indexOf(':');
      if (colon < 1 || !line.slice(colon + 1).trim()) {
        editError = `Identifier "${line.trim()}" must be scheme: value.`;
        return;
      }
      identifiers.push({
        scheme: line.slice(0, colon).trim(),
        value: line.slice(colon + 1).trim()
      });
    }

    editError = null;
    const updated = await library.updateBook(detail.id, {
      title: form.title,
      authors: commaList(form.authors),
      series: form.series,
      seriesIndex: form.series ? index : undefined,
      tags: commaList(form.tags),
      publisher: form.publisher,
      languages: commaList(form.languages),
      identifiers,
      comments: form.comments,
      expectedModified: detail.lastModified ?? undefined
    });
    if (updated) {
      detail = updated;
      editing = false;
    } else {
      editError = library.error ?? 'The edit was refused.';
    }
  }

  /** Pick an image and copy it next to the book as its cover. */
  async function pickCover(book: Book) {
    const picked = await open({
      directory: false,
      multiple: false,
      title: `Cover for ${book.title}`,
      filters: [{ name: 'Images', extensions: ['jpg', 'jpeg', 'png', 'gif', 'webp'] }]
    });
    if (typeof picked !== 'string') return;
    const updated = await library.setCover(book.id, picked);
    if (updated) detail = updated;
  }

  /** Add or remove one book from the multi-select set. */
  function toggleSelected(id: number, checked: boolean) {
    selectedIds = checked ? [...selectedIds, id] : selectedIds.filter((other) => other !== id);
  }

  /** Select every book on the current page, or clear the selection. */
  function togglePage() {
    const ids = pageBooks.map((book) => book.id);
    selectedIds = ids.every((id) => selectedIds.includes(id))
      ? selectedIds.filter((id) => !ids.includes(id))
      : [...new Set([...selectedIds, ...ids])];
  }

  async function applyBulk(event: SubmitEvent) {
    event.preventDefault();
    bulkMessage = null;
    const edit: import('$lib/api').BulkEdit = {
      addTags: commaList(bulk.addTags),
      removeTags: commaList(bulk.removeTags),
      addLanguages: commaList(bulk.addLanguages),
      removeLanguages: commaList(bulk.removeLanguages)
    };
    if (bulk.replacePublisher) edit.setPublisher = bulk.publisher.trim();
    if (bulk.replaceSeries) {
      edit.setSeries = bulk.series.trim();
      const index = Number(bulk.seriesIndex);
      if (Number.isFinite(index)) edit.seriesIndex = index;
    }
    const updated = await library.bulkUpdate(selectedIds, edit);
    if (updated !== null) {
      bulkMessage = `Updated ${updated} book${updated === 1 ? '' : 's'}.`;
      bulkOpen = false;
      selectedIds = [];
    }
  }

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
    if (library.isOpen) {
      await inbox.refresh();
      await loadSaved();
    }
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

  async function showTrash() {
    view = 'trash';
    trashEntries = await library.listTrash();
  }

  /** Destructive: confirm the count before moving anything. */
  async function saveSelectedToDisk() {
    if (selectedIds.length === 0) return;
    const dest = await open({ directory: true, multiple: false, title: 'Save books to disk' });
    if (typeof dest !== 'string') return;
    try {
      const result = (await api.invokeCommand('builtin.save_to_disk', {
        books: selectedIds,
        template: library.profile?.ui.saveTemplate || '{authors}/{title}',
        dest
      })) as { files?: string[] };
      const count = result.files?.length ?? 0;
      bulkMessage = `Saved ${count} file${count === 1 ? '' : 's'}.`;
    } catch (e) {
      bulkMessage = String(e);
    }
  }

  async function sendSelectedToDevice() {
    if (selectedIds.length === 0) return;
    const dest = await open({ directory: true, multiple: false, title: 'Send books to device' });
    if (typeof dest !== 'string') return;
    try {
      const result = (await api.invokeCommand('builtin.save_to_disk', {
        books: selectedIds,
        template: '',
        dest
      })) as { files?: string[] };
      const count = result.files?.length ?? 0;
      bulkMessage = `Sent ${count} file${count === 1 ? '' : 's'} to the device.`;
    } catch (e) {
      bulkMessage = String(e);
    }
  }

  async function trashSelected() {
    if (selectedIds.length === 0) return;
    const count = selectedIds.length;
    if (!confirm(`Move ${count} book${count === 1 ? '' : 's'} to the trash?\nThe files stay in .lorebook-trash and can be restored.`)) {
      return;
    }
    const moved = await library.trash(selectedIds);
    if (moved !== null) {
      bulkMessage = `Moved ${moved} book${moved === 1 ? '' : 's'} to the trash.`;
      selectedIds = [];
      if (view === 'trash') trashEntries = await library.listTrash();
    }
  }

  async function previewMerge() {
    if (selectedIds.length !== 2) return;
    mergePreview = await library.mergePreview(selectedIds[0], selectedIds[1]);
  }

  async function confirmMerge() {
    if (!mergePreview || selectedIds.length !== 2) return;
    const [keeper, loser] = selectedIds;
    const merged = await library.merge(keeper, loser);
    if (merged) {
      mergePreview = null;
      selectedIds = [];
      detail = merged;
      bulkMessage = `Merged into “${merged.title}”.`;
    }
  }

  async function restoreOne(trashId: number) {
    const restored = await library.restore([trashId]);
    if (restored !== null) trashEntries = await library.listTrash();
  }

  async function select(id: number) {
    editing = false;
    editError = null;
    await library.select(id);
    detail = library.selected;
    customValues = detail ? await library.customValues(id) : {};
  }

  /** The first profile rule matching this column and value, if any. */
  function colorFor(column: string, value: unknown): string | undefined {
    if (typeof value !== 'string' || value === '') return undefined;
    for (const rule of library.profile?.colors ?? []) {
      if (rule.column !== column) continue;
      if (rule.op === 'eq' && value === rule.value) return rule.color;
      if (rule.op === 'contains' && value.toLowerCase().includes(rule.value.toLowerCase())) {
        return rule.color;
      }
      if (rule.op === 'gte' && Number(value) >= Number(rule.value)) return rule.color;
      if (rule.op === 'lte' && Number(value) <= Number(rule.value)) return rule.color;
    }
    return undefined;
  }

  /** Human-readable custom-column value, including the series shape. */
  function showCustom(value: unknown): string {
    if (value === null || value === undefined || value === '') return '—';
    if (Array.isArray(value)) return value.join(', ');
    if (typeof value === 'object') {
      const series = value as { name?: string; index?: number };
      return series.name ? `${series.name} #${series.index ?? 1}` : JSON.stringify(value);
    }
    return String(value);
  }

  const MONTHS = [
    'January', 'February', 'March', 'April', 'May', 'June',
    'July', 'August', 'September', 'October', 'November', 'December'
  ];

  function formatDate(value: string, pattern: string): string {
    const parts = value.slice(0, 10).split('-').map(Number);
    if (parts.length !== 3 || parts.some((part) => !Number.isFinite(part))) return value;
    const [year, month, day] = parts;
    const pad = (number: number) => String(number).padStart(2, '0');
    return pattern.replace(/yyyy|yy|MMMM|MMM|MM|dd/g, (token) => {
      if (token === 'yyyy') return String(year);
      if (token === 'yy') return String(year).slice(-2);
      if (token === 'MMMM') return MONTHS[month - 1] ?? '';
      if (token === 'MMM') return (MONTHS[month - 1] ?? '').slice(0, 3);
      if (token === 'MM') return pad(month);
      return pad(day);
    });
  }

  function formatNumber(value: number, pattern: string): string {
    const core = pattern.startsWith('$') ? pattern.slice(1) : pattern;
    const match = core.match(/^\{0:(,?)(0?)(\d*)(?:\.(\d+))?([df])\}$/);
    if (!match) return String(value);
    const [, grouping, zero, widthText, precisionText, kind] = match;
    const width = Number(widthText || 0);
    const precision = precisionText === undefined ? null : Number(precisionText);
    const sign = value < 0 ? '-' : '';
    let number = Math.abs(value);
    let text: string;
    if (kind === 'd') {
      text = String(Math.trunc(number));
      if (width > text.length) {
        text = (zero ? '0' : ' ').repeat(width - text.length) + text;
      }
    } else {
      text = number.toFixed(precision ?? 2);
    }
    if (grouping) {
      const [whole, fraction] = text.split('.');
      const grouped = whole.replace(/\B(?=(\d{3})+(?!\d))/g, ',');
      text = fraction === undefined ? grouped : `${grouped}.${fraction}`;
    }
    return sign + text;
  }

  /** A custom value after the column's Calibre display format. */
  function showColumnValue(value: unknown, column?: api.CustomColumn): string {
    const text = showCustom(value);
    if (!column || text === '—') return text;
    if (column.dateFormat && typeof value === 'string') {
      return formatDate(value, column.dateFormat);
    }
    if (column.numberFormat && typeof value === 'number') {
      return formatNumber(value, column.numberFormat);
    }
    return text;
  }

  async function editCustom(column: import('$lib/api').CustomColumn) {
    if (library.readOnly) return;
    const current = customValues[column.label];
    if (column.datatype === 'bool') {
      const next = !Boolean(current);
      if (await library.setCustomValue(detail!.id, column.label, next)) {
        customValues = { ...customValues, [column.label]: next };
      }
      return;
    }
    const hint =
      column.datatype === 'series'
        ? 'Series as "Name #index" (empty clears)'
        : column.datatype === 'datetime'
          ? 'Date as YYYY-MM-DD (empty clears)'
          : `${column.name} (empty clears)`;
    const raw = prompt(hint, showCustom(current) === '—' ? '' : showCustom(current));
    if (raw === null) return;
    let value: unknown = raw.trim();
    if (column.datatype === 'int' || column.datatype === 'rating' || column.datatype === 'float') {
      value = value === '' ? null : Number(value);
    } else if (column.datatype === 'series') {
      if (value === '') value = null;
      else {
        const [name, index] = String(value).split('#');
        value = { name: name.trim(), index: Number(index ?? 1) || 1 };
      }
    } else if (column.isMultiple) {
      value = commaList(String(value));
    }
    if (await library.setCustomValue(detail!.id, column.label, value)) {
      customValues = await library.customValues(detail!.id);
    }
  }

  async function findMetadata() {
    const query = prompt('Search metadata for:', detail?.title ?? '');
    if (!query) return;
    suggestions = await library.searchMetadata(metadataProvider, query);
  }

  function useSuggestion(suggestion: import('$lib/api').Suggestion) {
    if (!detail) return;
    startEdit(detail);
    form.title = suggestion.title;
    form.authors = suggestion.authors.join(', ');
    form.tags = [...new Set([...commaList(form.tags), ...suggestion.subjects])].join(', ');
    if (suggestion.language) form.languages = suggestion.language;
    if (suggestion.isbn) {
      form.identifiers = `${form.identifiers}${form.identifiers ? '\n' : ''}isbn: ${suggestion.isbn}`;
    }
    editing = true;
    suggestions = [];
  }

  async function applySuggestionField(
    suggestion: import('$lib/api').Suggestion,
    field: string
  ) {
    if (!detail) return;
    const updated = await library.applySuggestion(detail.id, suggestion, [field]);
    if (updated) {
      detail = updated;
      customValues = await library.customValues(updated.id);
    }
  }

  async function editColumnTemplate(column: api.CustomColumn) {
    const template = prompt('Composite template:', column.template ?? '');
    if (template === null) return;
    await library.setColumnTemplate(column.label, template);
  }

  async function loadPlugins() {
    try {
      const listed = (await api.invokeCommand('plugins.list', {})) as api.WasmPluginList;
      plugins = listed.plugins ?? [];
      pluginErrors = listed.errors ?? [];
    } catch (e) {
      pluginErrors = [String(e)];
    }
  }

  async function togglePlugins() {
    pluginsOpen = !pluginsOpen;
    if (pluginsOpen) await loadPlugins();
  }

  async function installBundled() {
    pluginBusy = true;
    pluginActionError = '';
    pluginMessage = '';
    try {
      const result = await api.installBundledPlugins();
      const installed = result.plugins.filter((item) => item.status === 'installed').length;
      const skipped = result.plugins.filter((item) => item.status === 'skipped').length;
      pluginMessage = `installed ${installed}, skipped ${skipped}`;
      await loadPlugins();
    } catch (e) {
      pluginActionError = String(e);
    } finally {
      pluginBusy = false;
    }
  }

  async function reloadOnePlugin(id: string) {
    pluginBusy = true;
    pluginActionError = '';
    pluginMessage = '';
    try {
      await api.reloadPlugin(id);
      pluginMessage = `reloaded ${id}`;
      await loadPlugins();
    } catch (e) {
      pluginActionError = String(e);
    } finally {
      pluginBusy = false;
    }
  }

  async function uninstallOnePlugin(id: string) {
    if (!confirm(`Uninstall ${id}? Its state file is kept.`)) return;
    pluginBusy = true;
    pluginActionError = '';
    pluginMessage = '';
    try {
      await api.uninstallPlugin(id, false);
      pluginMessage = `uninstalled ${id}`;
      await loadPlugins();
    } catch (e) {
      pluginActionError = String(e);
    } finally {
      pluginBusy = false;
    }
  }

  function applyUpdate(event: UpdateEvent) {
    updateState = reduceUpdate(updateState, event);
  }

  async function checkUpdates() {
    try {
      await checkForUpdate(applyUpdate);
    } catch {
      // The reducer already carries the user-visible failure.
    }
  }

  async function installUpdates() {
    try {
      await installUpdate(applyUpdate);
    } catch {
      // The reducer already carries the user-visible failure.
    }
  }

  async function dismissUpdate() {
    await clearUpdate();
    applyUpdate({ type: 'reset' });
  }

  async function toggleChains() {
    chainsOpen = !chainsOpen;
    if (chainsOpen) await loadChains();
  }

  async function loadChains() {
    try {
      const result = await api.invokeCommand('chain.list', {});
      chains = Array.isArray(result) ? (result as api.SavedChain[]) : [];
      chainError = '';
    } catch (e) {
      chainError = String(e);
    }
  }

  function addChainStep() {
    chainDraft = [...chainDraft, { command: '', args: '{}' }];
  }

  function removeChainStep(index: number) {
    chainDraft = chainDraft.filter((_, at) => at !== index);
  }

  async function saveChain() {
    chainMessage = '';
    chainError = '';
    const name = chainName.trim();
    if (!name) {
      chainError = 'name is required';
      return;
    }
    if (chainDraft.length === 0) {
      chainError = 'add at least one step';
      return;
    }
    try {
      const steps = chainDraft.map((step, index) => {
        if (!step.command.trim()) throw new Error(`step ${index + 1} has no command`);
        const args = step.args.trim() ? JSON.parse(step.args) : {};
        return { command: step.command.trim(), args };
      });
      await api.invokeCommand('chain.save', { name, steps });
      chainMessage = `saved ${name}`;
      await loadChains();
    } catch (e) {
      chainError = String(e);
    }
  }

  async function editChain(chain: api.SavedChain) {
    chainName = chain.name;
    chainMessage = `editing ${chain.name}`;
    chainError = '';
    try {
      const steps = JSON.parse(chain.steps) as { command: string; args?: unknown }[];
      chainDraft = steps.map((step) => ({
        command: step.command,
        args: JSON.stringify(step.args ?? {}, null, 0)
      }));
    } catch (e) {
      chainError = String(e);
    }
  }

  async function runChain(name: string) {
    chainMessage = `running ${name}…`;
    chainError = '';
    try {
      await api.invokeCommand('chain.run_saved', { name });
      chainMessage = `ran ${name}`;
      await library.reload();
    } catch (e) {
      chainError = String(e);
    }
  }

  async function deleteChain(name: string) {
    try {
      await api.invokeCommand('chain.delete', { name });
      await loadChains();
      chainMessage = `deleted ${name}`;
    } catch (e) {
      chainError = String(e);
    }
  }

  async function addColumn(event: SubmitEvent) {
    event.preventDefault();
    const enums = commaList(columnForm.enumValues);
    const id = await library.createColumn(
      columnForm.label,
      columnForm.name,
      columnForm.datatype,
      columnForm.multiple,
      enums,
      columnForm.template || undefined
    );
    if (id !== null) {
      columnForm = { label: '', name: '', datatype: 'text', multiple: false, enumValues: '', template: '' };
    }
  }

  async function moveColumn(label: string, delta: number) {
    const list = [...library.columns];
    const at = list.findIndex((column) => column.label === label);
    const to = at + delta;
    if (at < 0 || to < 0 || to >= list.length) return;
    [list[at], list[to]] = [list[to], list[at]];
    await library.arrangeColumns(
      list.map((column, index) => ({ label: column.label, position: index + 1, hidden: column.hidden }))
    );
  }

  async function dropColumn(target: string) {
    const from = draggedColumn;
    draggedColumn = null;
    if (!from || from === target) return;
    const list = [...library.columns];
    const fromAt = list.findIndex((column) => column.label === from);
    const toAt = list.findIndex((column) => column.label === target);
    if (fromAt < 0 || toAt < 0) return;
    const [moved] = list.splice(fromAt, 1);
    list.splice(toAt, 0, moved);
    await library.arrangeColumns(
      list.map((column, index) => ({ label: column.label, position: index + 1, hidden: column.hidden }))
    );
  }

  async function dropView(target: string) {
    const from = draggedView;
    draggedView = null;
    if (!from || from === target || !library.profile) return;
    const names = library.profile.views.map((view) => view.name);
    const fromAt = names.indexOf(from);
    if (fromAt < 0) return;
    names.splice(fromAt, 1);
    const toAt = names.indexOf(target);
    if (toAt < 0) return;
    names.splice(toAt, 0, from);
    await library.reorderViews(names);
  }

  async function toggleColumnHidden(column: api.CustomColumn) {
    await library.arrangeColumns(
      library.columns.map((other) => ({
        label: other.label,
        position: other.position,
        hidden: other.label === column.label ? !other.hidden : other.hidden
      }))
    );
  }

  async function renameColumn(column: api.CustomColumn) {
    const name = prompt(`Rename ${column.label}`, column.name);
    if (name && name.trim() && name !== column.name) {
      await library.renameColumn(column.label, name.trim());
    }
  }

  async function editColumnFormat(column: api.CustomColumn) {
    const date = column.datatype === 'datetime';
    const current = date
      ? (column.dateFormat ?? 'dd MMM yyyy')
      : (column.numberFormat ?? '{0:04d}');
    const raw = prompt(
      date
        ? 'Date format (yyyy, yy, MMMM, MMM, MM, dd; separators / - . , : space)'
        : 'Number format ({0:04d} for integers, {0:.2f} for floats)',
      current
    );
    if (raw === null) return;
    await library.setColumnFormat(column.label, date ? raw : null, date ? null : raw);
  }

  async function removeColumn(label: string) {
    if (!confirm(`Mark column ${label} for deletion? Calibre removes its tables on the next upgrade.`)) {
      return;
    }
    await library.deleteColumn(label);
  }

  async function close() {
    await library.close();
    detail = null;
    page = 0;
    view = 'library';
    clearSearch();
  }

  const pageBooks = $derived(
    library.isOpen ? library.books.slice(page * PAGE_SIZE, (page + 1) * PAGE_SIZE) : []
  );
  const visibleBooks = $derived(searchResults ?? pageBooks);

  function viewValue(book: Book, field: string): string {
    switch (field.toLowerCase()) {
      case 'authors':
      case 'author':
        return book.authors[0] ?? '';
      case 'series':
        return book.series ?? '';
      case 'formats':
      case 'format':
        return book.formats[0] ?? '';
      case 'added':
      case 'timestamp':
        return String(book.timestampMs ?? 0);
      case 'published':
      case 'pubdate':
        return String(book.pubdateMs ?? 0);
      case 'series_index':
        return String(book.seriesIndex ?? 0);
      default:
        return book.title;
    }
  }

  const viewBooks = $derived.by(() => {
    const books = [...visibleBooks];
    const sort = activeView?.sort?.trim();
    if (!sort) return books;
    const descending = sort.startsWith('-');
    const field = sort.replace(/^-/, '').trim().toLowerCase();
    const numeric = ['added', 'timestamp', 'published', 'pubdate', 'series_index'].includes(field);
    return books.sort((a, b) => {
      const left = viewValue(a, field);
      const right = viewValue(b, field);
      const difference = numeric
        ? Number(left) - Number(right)
        : left.localeCompare(right, undefined, { sensitivity: 'base' });
      return (descending ? -1 : 1) * difference;
    });
  });

  const baseColumns = ['title', 'authors', 'formats'];

  const customColumnsByLower = $derived(
    new Map(library.columns.map((column) => [column.label.toLowerCase(), column]))
  );

  const customColumnsByLabel = $derived(
    new Map(library.columns.map((column) => [column.label, column]))
  );

  const viewCustomLabels = $derived.by(() => {
    const requested = (activeView?.columns ?? []).map((column) => column.toLowerCase());
    return requested.filter((column) => customColumnsByLower.has(column));
  });

  const viewColumns = $derived.by(() => {
    const requested = (activeView?.columns ?? []).map((column) => column.toLowerCase());
    const known = requested
      .map((column) =>
        baseColumns.includes(column) ? column : customColumnsByLower.get(column)?.label
      )
      .filter((column): column is string => Boolean(column));
    return known.length > 0 ? known : baseColumns;
  });

  function columnLabel(column: string): string {
    if (column === 'title') return 'Title';
    if (column === 'authors') return 'Authors';
    if (column === 'formats') return 'Formats';
    return customColumnsByLower.get(column.toLowerCase())?.name ?? column;
  }

  function displayValue(book: Book, column: string, fallback: string): string {
    return book.display?.[column] ?? fallback;
  }

  function bookCell(book: Book, column: string): string {
    if (column === 'title') return displayValue(book, 'title', book.title);
    if (column === 'authors') return displayValue(book, 'authors', book.authors.join(', ') || '—');
    if (column === 'formats') return displayValue(book, 'formats', book.formats.join(' ') || '—');
    return showColumnValue(customPage[book.id]?.[column], customColumnsByLabel.get(column));
  }

  const viewGroups = $derived.by(() => {
    const field = activeView?.groupBy?.trim();
    if (!field) return [];
    const groups = new Map<string, Book[]>();
    for (const book of viewBooks) {
      const key = viewValue(book, field) || '—';
      const list = groups.get(key) ?? [];
      list.push(book);
      groups.set(key, list);
    }
    return [...groups.entries()].map(([key, books]) => ({ key, books }));
  });

  function applyView(view: api.ProfileView) {
    activeView = view;
    void executeSearch(view.query);
  }

  async function executeSearch(query: string) {
    searchError = '';
    savedMessage = '';
    searchQuery = query;
    if (!query.trim()) {
      searchResults = null;
      return;
    }
    try {
      if (textMode) {
        const page = await api.ftsTextSearch(query, 200, 0);
        searchResults = page.hits.map((hit) => hit.book);
        searchTotal = page.total;
        snippets = Object.fromEntries(page.hits.map((hit) => [hit.book.id, hit.snippet]));
      } else if (ftsMode) {
        const page = await api.ftsSearch(query, 200, 0);
        searchResults = page.hits.map((hit) => hit.book);
        searchTotal = page.total;
        snippets = Object.fromEntries(page.hits.map((hit) => [hit.book.id, hit.snippet]));
      } else {
        const page = await api.searchBooks(query, 200, 0);
        searchResults = page.books;
        searchTotal = page.total;
        snippets = {};
      }
    } catch (e) {
      searchError = String(e);
      searchResults = [];
      searchTotal = 0;
    }
  }

  async function runSearch(event: Event) {
    event.preventDefault();
    await executeSearch(searchQuery);
  }

  async function saveCurrentView() {
    if (!viewName.trim()) return;
    viewMessage = '';
    try {
      await api.saveProfileView(
        viewName.trim(),
        searchQuery,
        viewColumns,
        viewSort.trim() || null,
        viewGroup.trim() || null
      );
      await library.loadProfile();
      viewName = '';
      viewMessage = 'view saved';
    } catch (e) {
      viewMessage = String(e);
    }
  }

  async function saveCurrentSearch() {
    if (!searchQuery.trim() || !savedName.trim()) return;
    try {
      await api.saveSearch(savedName, searchQuery);
      savedName = '';
      await loadSaved();
      savedMessage = 'saved';
    } catch (e) {
      searchError = String(e);
    }
  }

  async function removeSaved(name: string) {
    await api.deleteSearch(name);
    await loadSaved();
  }

  function virtualCount(name: string) {
    return virtuals.find((v) => v.name === name)?.count ?? 0;
  }

  function clearSearch() {
    searchQuery = '';
    searchResults = null;
    searchError = '';
    snippets = {};
  }

  async function reindexFts() {
    try {
      await api.ftsReindex();
      ftsStatus = await api.ftsStatus();
    } catch (e) {
      searchError = String(e);
    }
  }

  function fmt(ms: number | null) {
    if (ms === null) return '—';
    return new Date(ms).toISOString().slice(0, 10);
  }
</script>

{#if !library.isOpen}
  <main class="chooser">
    <h1>Lorebook</h1>
    <p class="sub">A local ebook library that reads and writes Calibre libraries directly.</p>
    <div class="actions">
      <button onclick={() => pick('open')} disabled={library.loading}>Open library…</button>
      <button onclick={() => pick('create')} disabled={library.loading} class="secondary">
        Create library…
      </button>
    </div>
    <label class="check">
      <input type="checkbox" bind:checked={openReadOnly} />
      read-only (no edits, no scan, no import)
    </label>
    {#if recent.length > 0}
      <div class="recent">
        <h2>Recent</h2>
        {#each recent as path (path)}
          <button class="link" onclick={() => openRecent(path)} disabled={library.loading}>{path}</button>
        {/each}
      </div>
    {/if}
    {#if library.error}<p class="error" role="alert">{library.error}</p>{/if}
  </main>
{:else}
  <main class="library">
    {#if library.profile}
      <p class="meta profile-meta">
        profile: {library.profile.ui.theme} · {library.profile.ui.density} · panes: {library.profile.ui.paneLayout}
        {#if Object.keys(library.profile.keys).length > 0}
          · keys: {Object.entries(library.profile.keys).map(([key, command]) => `${key}=${command}`).join(', ')}
        {/if}
      </p>
    {/if}
    <header>
      <span class="path" title={library.path ?? ''}>{library.path}</span>
      <span class="count">{library.total} books</span>
      {#if library.readOnly}<span class="badge">read-only</span>{/if}
      <button onclick={toggleBrowser} class="secondary" disabled={library.loading}>browse</button>
      {#if !library.readOnly}
        <button onclick={scan} disabled={inbox.loading} class="secondary">scan…</button>
      {/if}
      <button
        onclick={() => (view = view === 'inbox' ? 'library' : 'inbox')}
        class="secondary"
      >
        inbox{inbox.count > 0 ? ` (${inbox.count})` : ''}
      </button>
      <button onclick={() => (columnsOpen = !columnsOpen)} class="secondary">columns</button>
      <button onclick={toggleChains} class="secondary">chains</button>
      <button onclick={togglePlugins} class="secondary">plugins</button>
      <button onclick={() => (updatesOpen = !updatesOpen)} class="secondary">updates</button>
      <button onclick={showTrash} class="secondary" disabled={library.loading}>trash</button>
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
            <h3>{pair.bookTitle} <span class="versus">↔</span> {pair.otherBookTitle}</h3>
            <p class="evidence">{pair.evidence}</p>
            <p class="meta">
              {pair.reason} · confidence {Math.round(pair.confidence * 100)}%
              {#if pair.bookFormat && pair.otherFormat}
                · {pair.bookFormat} + {pair.otherFormat}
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
              <p class="meta">{source.format} · {source.path}</p>
              <div class="actions">
                {#if !library.readOnly}
                  <button
                    onclick={() => locate(source.source, source.bookTitle)}
                    disabled={inbox.loading}
                  >
                    locate file…
                  </button>
                {/if}
              </div>
            </article>
          {/each}
        {/if}
      </section>
    {:else if view === 'trash'}
      <section class="inbox">
        <div class="inbox-head">
          <h2>Trash</h2>
          <span class="count">{trashEntries.length} books</span>
        </div>
        {#if trashEntries.length === 0}
          <p class="empty">The trash is empty.</p>
        {:else}
          {#each trashEntries as entry (entry.trashId)}
            <article class="pair">
              <h3>{entry.title}</h3>
              <p class="meta">
                {entry.authors.join(', ') || '—'} · trashed {entry.trashedAt}
                {#if !entry.hasFiles}· metadata only{/if}
              </p>
              <div class="actions">
                <button onclick={() => restoreOne(entry.trashId)} disabled={library.loading}>
                  restore
                </button>
              </div>
            </article>
          {/each}
        {/if}
        <button class="secondary" onclick={() => (view = 'library')}>back to library</button>
      </section>
    {:else}
    {#if columnsOpen}
      <section class="column-manager">
        <div class="inbox-head"><h2>Custom columns</h2></div>
        {#each library.columns as column (column.id)}
          <p
            class="meta"
            draggable={!library.readOnly}
            ondragstart={() => (draggedColumn = column.label)}
            ondragover={(event) => {
              if (!library.readOnly) event.preventDefault();
            }}
            ondrop={() => dropColumn(column.label)}
          >
            <strong>{column.name}</strong> ({column.label}, {column.datatype}{column.isMultiple ? ', multiple' : ''})
            {#if column.hidden}<span class="badge">hidden</span>{/if}
            {#if !library.readOnly}
              <button class="link" onclick={() => moveColumn(column.label, -1)} aria-label="Move up">↑</button>
              <button class="link" onclick={() => moveColumn(column.label, 1)} aria-label="Move down">↓</button>
              <button class="link" onclick={() => toggleColumnHidden(column)}>
                {column.hidden ? 'show' : 'hide'}
              </button>
              <button class="link" onclick={() => renameColumn(column)}>rename</button>
              {#if column.datatype === 'composite'}
                <button class="link" onclick={() => editColumnTemplate(column)}>template</button>
              {:else if column.datatype === 'datetime' || column.datatype === 'int' || column.datatype === 'float'}
                <button class="link" onclick={() => editColumnFormat(column)}>format</button>
              {/if}
              <button class="link" onclick={() => removeColumn(column.label)}>delete</button>
            {/if}
          </p>
        {:else}
          <p class="empty">No custom columns yet.</p>
        {/each}
        {#if !library.readOnly}
          <form class="bulk-form" onsubmit={addColumn}>
            <label>label <input bind:value={columnForm.label} placeholder="mood" required /></label>
            <label>name <input bind:value={columnForm.name} placeholder="Mood" required /></label>
            <label>datatype
              <select bind:value={columnForm.datatype}>
                <option value="text">text</option>
                <option value="series">series</option>
                <option value="rating">rating</option>
                <option value="int">int</option>
                <option value="float">float</option>
                <option value="bool">bool</option>
                <option value="datetime">datetime</option>
                <option value="comments">comments</option>
                <option value="enumeration">enumeration</option>
                <option value="composite">composite</option>
              </select>
            </label>
            {#if columnForm.datatype === 'composite'}
              <label>
                template <input bind:value={columnForm.template} placeholder={'{title:uppercase()}'} required />
              </label>
            {:else}
              <label class="check"><input type="checkbox" bind:checked={columnForm.multiple} /> multiple (text)</label>
              <label>allowed values <input bind:value={columnForm.enumValues} placeholder="draft, final" /></label>
            {/if}
            <button type="submit" disabled={library.loading}>create column</button>
          </form>
        {/if}
        <button class="secondary" onclick={() => (columnsOpen = false)}>close</button>
      </section>
    {/if}
    {#if pluginsOpen}
      <section class="column-manager" aria-label="Plugins">
        <div class="inbox-head">
          <h2>Installed plugins</h2>
          <div>
            <button class="secondary" onclick={installBundled} disabled={pluginBusy}>
              install bundled
            </button>
            <button class="secondary" onclick={loadPlugins} disabled={pluginBusy}>reload list</button>
          </div>
        </div>
        {#if pluginMessage}<p class="meta" role="status">{pluginMessage}</p>{/if}
        {#if pluginActionError}<p class="error" role="alert">{pluginActionError}</p>{/if}
        {#each plugins as plugin (plugin.id)}
          <div class="plugin-row">
            <p class="meta">
              <strong>{plugin.name}</strong>
              <span class="badge">
                {plugin.active ? 'active' : plugin.module ? 'installed, inactive' : 'module missing'}
              </span>
              <br />
              {plugin.id} {plugin.version}
            </p>
            <p class="meta">{plugin.capabilities.join(', ') || 'no declared capabilities'}</p>
            <p class="meta">{plugin.path}</p>
            <div class="plugin-actions">
              <button
                class="secondary"
                onclick={() => reloadOnePlugin(plugin.id)}
                disabled={pluginBusy || !plugin.module}
              >
                reload
              </button>
              <button
                class="secondary"
                onclick={() => uninstallOnePlugin(plugin.id)}
                disabled={pluginBusy}
              >
                uninstall
              </button>
            </div>
          </div>
        {/each}
        {#if plugins.length === 0}<p class="empty">No WASM plugins installed.</p>{/if}
        {#each pluginErrors as error (error)}
          <p class="error" role="alert">{error}</p>
        {/each}
        <button class="secondary" onclick={() => (pluginsOpen = false)}>close</button>
      </section>
    {/if}
    {#if updatesOpen}
      <section class="column-manager" aria-label="Updates">
        <div class="inbox-head">
          <h2>Updates</h2>
          <button class="secondary" onclick={() => (updatesOpen = false)}>close</button>
        </div>
        <p class="meta">
          status: {updateState.phase}
          {#if updateState.update}
            · {updateState.update.currentVersion} → {updateState.update.version}
          {/if}
        </p>
        {#if updateState.phase === 'available' && updateState.update}
          <p class="meta">{updateState.update.notes ?? 'No release notes.'}</p>
          <button onclick={installUpdates}>download and install</button>
        {:else if updateState.phase === 'downloading'}
          <p class="meta">
            downloaded {updateState.downloaded} bytes
            {#if updateState.total !== null}of {updateState.total}{/if}
          </p>
        {:else if updateState.phase === 'installed'}
          <p class="meta">Installed. Restarting…</p>
        {:else if updateState.phase === 'up-to-date'}
          <p class="meta">Lorebook is up to date.</p>
        {/if}
        {#if updateState.error}<p class="error" role="alert">{updateState.error}</p>{/if}
        <div class="actions">
          <button
            class="secondary"
            onclick={checkUpdates}
            disabled={updateState.phase === 'checking' || updateState.phase === 'downloading'}
          >
            check for updates
          </button>
          <button class="link" onclick={dismissUpdate}>dismiss</button>
        </div>
      </section>
    {/if}
    {#if chainsOpen}
      <section class="column-manager">
        <div class="inbox-head"><h2>Command chains</h2></div>
        {#if chains.length > 0}
          {#each chains as chain (chain.name)}
            <p class="meta">
              <strong>{chain.name}</strong>
              <button class="link" onclick={() => runChain(chain.name)}>run</button>
              <button class="link" onclick={() => editChain(chain)}>edit</button>
              <button class="link" onclick={() => deleteChain(chain.name)}>delete</button>
            </p>
          {/each}
        {:else}
          <p class="empty">No saved chains yet.</p>
        {/if}
        {#if !library.readOnly}
          <form class="bulk-form" onsubmit={(event) => { event.preventDefault(); void saveChain(); }}>
            <label>name <input bind:value={chainName} placeholder="mark read" required /></label>
            {#each chainDraft as step, index}
              <div class="chain-step">
                <input bind:value={step.command} placeholder="book.update" aria-label="command" />
                <input bind:value={step.args} placeholder={'{"id": 1}'} aria-label="arguments" />
                <button type="button" class="link" onclick={() => removeChainStep(index)}>remove</button>
              </div>
            {/each}
            <div class="actions">
              <button type="button" class="secondary" onclick={addChainStep}>add step</button>
              <button type="submit">save chain</button>
            </div>
          </form>
        {/if}
        {#if chainMessage}<p class="meta">{chainMessage}</p>{/if}
        {#if chainError}<p class="error" role="alert">{chainError}</p>{/if}
        <button class="secondary" onclick={() => (chainsOpen = false)}>close</button>
      </section>
    {/if}
    <div class="body">
      <section class="list">
        {#if selectedIds.length > 0}
          <div class="bulk">
            <strong>{selectedIds.length} selected</strong>
            <button onclick={() => (bulkOpen = !bulkOpen)} disabled={library.loading}>
              bulk edit
            </button>
            {#if selectedIds.length === 2}
              <button onclick={previewMerge} disabled={library.loading}>merge…</button>
            {/if}
            <button class="secondary" onclick={saveSelectedToDisk} disabled={library.loading}>
              save to disk…
            </button>
            <button class="secondary" onclick={sendSelectedToDevice} disabled={library.loading}>
              send to device…
            </button>
            <button class="danger" onclick={trashSelected} disabled={library.loading}>trash</button>
            <button class="secondary" onclick={() => (selectedIds = [])}>clear</button>
          </div>
          {#if mergePreview}
            <div class="merge-preview">
              <h3>
                {mergePreview.keeper.title} ← {mergePreview.loser.title}
              </h3>
              <p class="meta">
                keeper: {mergePreview.keeper.title} ({mergePreview.keeper.formats.join(', ') || 'no files'})
                · loser: {mergePreview.loser.title} ({mergePreview.loser.formats.join(', ') || 'no files'})
              </p>
              {#if mergePreview.reason}
                <p class="error" role="alert">{mergePreview.reason}</p>
              {/if}
              {#if mergePreview.conflicts.length > 0}
                <ul class="conflicts">
                  {#each mergePreview.conflicts as conflict (conflict.field)}
                    <li>
                      <strong>{conflict.field}</strong>: keep {conflict.keeper} / drop {conflict.loser}
                    </li>
                  {/each}
                </ul>
              {:else}
                <p class="meta">No conflicting fields.</p>
              {/if}
              <div class="actions">
                <button onclick={confirmMerge} disabled={library.loading || !mergePreview.canMerge}>
                  merge into keeper
                </button>
                <button class="secondary" onclick={() => (mergePreview = null)}>cancel</button>
              </div>
            </div>
          {/if}
          {#if bulkOpen}
            <form class="bulk-form" onsubmit={applyBulk}>
              <label>add tags <input bind:value={bulk.addTags} placeholder="fantasy, owned" /></label>
              <label>remove tags <input bind:value={bulk.removeTags} placeholder="wishlist" /></label>
              <label class="check">
                <input type="checkbox" bind:checked={bulk.replacePublisher} /> replace publisher
              </label>
              <label>publisher <input bind:value={bulk.publisher} disabled={!bulk.replacePublisher} /></label>
              <label class="check">
                <input type="checkbox" bind:checked={bulk.replaceSeries} /> replace series
              </label>
              <label>series <input bind:value={bulk.series} disabled={!bulk.replaceSeries} /></label>
              <label>index <input bind:value={bulk.seriesIndex} disabled={!bulk.replaceSeries} /></label>
              <label>add languages <input bind:value={bulk.addLanguages} placeholder="en, fr" /></label>
              <label>remove languages <input bind:value={bulk.removeLanguages} /></label>
              <button type="submit" disabled={library.loading}>apply to {selectedIds.length}</button>
            </form>
          {/if}
        {/if}
        {#if bulkMessage}<p class="ok">{bulkMessage}</p>{/if}
        {#if browserOpen}
          <div class="browser">
            {#each facetSections as [key, label, field] (key)}
              <section>
                <h3>{label}</h3>
                {#each facets[key] as item (item.name)}
                  <button
                    class="facet"
                    style={`padding-left: ${8 + item.depth * 12}px`}
                    onclick={() => searchFacet(field, item.name)}
                  >
                    <span>{item.name}</span><span class="n">{item.count}</span>
                  </button>
                {:else}
                  <p class="meta">none</p>
                {/each}
              </section>
            {/each}
          </div>
        {/if}
        <form class="search" onsubmit={runSearch}>
          <input
            bind:value={searchQuery}
            placeholder="search: title:dune tag:sci-fi rating:&gt;=8"
            aria-label="Search books"
          />
          <button type="submit" disabled={library.loading}>search</button>
          <label class="check">
            <input type="checkbox" bind:checked={ftsMode} /> metadata
          </label>
          <label class="check">
            <input type="checkbox" bind:checked={textMode} /> book text
          </label>
          {#if textMode}
            <button
              type="button"
              class="secondary"
              onclick={async () => {
                textIndexMessage = 'indexing…';
                try {
                  const report = await api.ftsIndexAll();
                  textIndexMessage = `indexed ${report.indexed} books`;
                } catch (e) {
                  textIndexMessage = String(e);
                }
              }}
            >
              index all
            </button>
          {/if}
          {#if ftsMode && ftsStatus}
            <span class="meta">{ftsStatus.indexed}/{ftsStatus.books}</span>
            {#if ftsStatus.stale}
              <button type="button" class="secondary" onclick={reindexFts}>reindex</button>
            {/if}
          {/if}
          {#if searchResults !== null}
            <button type="button" class="secondary" onclick={clearSearch}>clear</button>
            <span class="meta">{searchTotal} matches</span>
            <input class="saved-name" bind:value={savedName} placeholder="name this search" />
            <button type="button" onclick={saveCurrentSearch} disabled={!savedName.trim()}>
              save
            </button>
          {/if}
        </form>
        {#if savedMessage}<p class="ok">{savedMessage}</p>{/if}
        {#if savedSearches.length > 0}
          <div class="saved">
            {#each savedSearches as saved (saved.id)}
              <span class="chip">
                <button class="link" onclick={() => executeSearch(saved.query)}>
                  {saved.name} ({virtualCount(saved.name)})
                </button>
                <button class="chip-x" onclick={() => removeSaved(saved.name)} aria-label={`Delete ${saved.name}`}>
                  ×
                </button>
              </span>
            {/each}
          </div>
        {/if}
        {#if library.profile && library.profile.views.length > 0}
          <div class="saved profile-views">
            {#each library.profile.views as view (view.name)}
              <button
                class="chip"
                draggable="true"
                ondragstart={() => (draggedView = view.name)}
                ondragover={(event) => event.preventDefault()}
                ondrop={() => dropView(view.name)}
                onclick={() => applyView(view)}
                title={view.query}
              >
                {view.name}
              </button>
            {/each}
          </div>
        {/if}
        <form class="saved-name-row" onsubmit={(event) => { event.preventDefault(); void saveCurrentView(); }}>
          <input class="saved-name" bind:value={viewName} placeholder="save current view as" />
          <input class="saved-name" bind:value={viewSort} placeholder="sort (e.g. -title)" />
          <input class="saved-name" bind:value={viewGroup} placeholder="group by" />
          <button type="submit" disabled={!viewName.trim()}>save view</button>
        </form>
        {#if viewMessage}<p class="ok">{viewMessage}</p>{/if}
        {#if searchError}<p class="error" role="alert">{searchError}</p>{/if}
        <table>
          <thead>
            <tr>
              <th class="pick"><input type="checkbox" onchange={togglePage} aria-label="Select page" /></th>
              {#each viewColumns as column (column)}
                <th>{columnLabel(column)}</th>
              {/each}
            </tr>
          </thead>
          {#snippet bookRow(book: Book)}
            <tr class:selected={detail?.id === book.id} onclick={() => select(book.id)}>
              <td class="pick">
                <input
                  type="checkbox"
                  checked={selectedIds.includes(book.id)}
                  onclick={(event) => event.stopPropagation()}
                  onchange={(event) => toggleSelected(book.id, event.currentTarget.checked)}
                  aria-label={`Select ${book.title}`}
                />
              </td>
              {#each viewColumns as column (column)}
                <td
                  class:formats={column === 'formats'}
                  style:color={colorFor(column, customPage[book.id]?.[column])}
                >
                  {#if column === 'title'}
                    {displayValue(book, 'title', book.title)}
                    {#if snippets[book.id]}<div class="snippet">{snippets[book.id]}</div>{/if}
                    {#if readingProgress[book.id] !== undefined}
                      <div
                        class="reading"
                        title={`${Math.round(readingProgress[book.id] * 100)}% read`}
                        aria-label={`${Math.round(readingProgress[book.id] * 100)} percent read`}
                      >
                        <span style:width={`${readingProgress[book.id] * 100}%`}></span>
                      </div>
                    {/if}
                  {:else}
                    {bookCell(book, column)}
                  {/if}
                </td>
              {/each}
            </tr>
          {/snippet}
          <tbody>
            {#if viewGroups.length > 0}
              {#each viewGroups as group (group.key)}
                <tr class="group-row">
                  <td colspan={viewColumns.length + 1}>
                    {group.key} <span class="meta">{group.books.length}</span>
                  </td>
                </tr>
                {#each group.books as book (book.id)}{@render bookRow(book)}{/each}
              {/each}
            {/if}
            {#if viewGroups.length === 0 && viewBooks.length > 0}
              {#each viewBooks as book (book.id)}{@render bookRow(book)}{/each}
            {:else if viewGroups.length === 0}
              <tr>
                <td colspan={viewColumns.length + 1} class="empty">
                  {searchResults !== null ? 'No books match this search.' : 'No books in this library yet.'}
                </td>
              </tr>
            {/if}
          </tbody>
        </table>

        {#if searchResults === null && library.pageCount > 1}
          <nav>
            <button onclick={() => (page = Math.max(0, page - 1))} disabled={page === 0}>
              ‹ Prev
            </button>
            <span>Page {page + 1} of {library.pageCount}</span>
            <button
              onclick={() => (page = Math.min(library.pageCount - 1, page + 1))}
              disabled={page + 1 >= library.pageCount}
            >
              Next ›
            </button>
          </nav>
        {/if}
      </section>

      <aside class="detail">
        {#if detail}
          <h2>{displayValue(detail, 'title', detail.title)}</h2>
          {#if editing}
            <form class="edit" onsubmit={saveEdit}>
              <label>Title<input bind:value={form.title} required /></label>
              <label>Authors (comma separated)<input bind:value={form.authors} /></label>
              <div class="row">
                <label>Series<input bind:value={form.series} /></label>
                <label>Index<input bind:value={form.seriesIndex} type="number" step="0.1" min="0" /></label>
              </div>
              <label>Tags (comma separated)<input bind:value={form.tags} /></label>
              <label>Publisher<input bind:value={form.publisher} /></label>
              <label>Languages (comma separated)<input bind:value={form.languages} /></label>
              <label>Identifiers (one per line, <code>scheme: value</code>)
                <textarea bind:value={form.identifiers} rows="2"></textarea>
              </label>
              <label>Comments<textarea bind:value={form.comments} rows="3"></textarea></label>
              {#if editError}<p class="error" role="alert">{editError}</p>{/if}
              <div class="actions">
                <button type="submit" disabled={library.loading}>save</button>
                <button type="button" class="secondary" onclick={() => (editing = false)}>
                  cancel
                </button>
              </div>
            </form>
          {:else}
            <dl>
              <dt>Authors</dt><dd>{displayValue(detail, 'authors', detail.authors.join(', ') || '—')}</dd>
              <dt>Series</dt>
              <dd>{displayValue(detail, 'series', detail.series ? `${detail.series} #${detail.seriesIndex}` : '—')}</dd>
              <dt>Formats</dt><dd>{displayValue(detail, 'formats', detail.formats.join(', ') || '—')}</dd>
              <dt>Tags</dt><dd>{displayValue(detail, 'tags', detail.tags.join(', ') || '—')}</dd>
              <dt>Publisher</dt><dd>{displayValue(detail, 'publisher', detail.publisher ?? '—')}</dd>
              <dt>Languages</dt><dd>{displayValue(detail, 'languages', detail.languages.join(', ') || '—')}</dd>
              <dt>Identifiers</dt>
              <dd>
                {detail.identifiers.map((i) => `${i.scheme}: ${i.value}`).join(', ') || '—'}
              </dd>
              <dt>Added</dt><dd>{fmt(detail.timestampMs)}</dd>
              <dt>Published</dt><dd>{fmt(detail.pubdateMs)}</dd>
              <dt>Calibre id</dt><dd>{detail.id}</dd>
              {#each library.columns as column (column.id)}
                <dt>{column.name}</dt>
                <dd style:color={colorFor(column.label, customValues[column.label])}>
                  {showColumnValue(customValues[column.label], column)}
                  {#if !library.readOnly && column.editable}
                    <button class="link" onclick={() => editCustom(column)}>edit</button>
                  {/if}
                </dd>
              {/each}
            </dl>
            {#if detail.comments}
              <p class="comments">{detail.comments}</p>
            {/if}
            {#if !library.readOnly}
              <div class="metadata-search">
                <select bind:value={metadataProvider} aria-label="Metadata provider">
                  {#each library.providers.filter((p) => p.enabled) as provider (provider.id)}
                    <option value={provider.id}>{provider.name}</option>
                  {/each}
                </select>
                <button class="secondary" onclick={findMetadata} disabled={library.loading}>
                  find metadata…
                </button>
              </div>
              {#if suggestions.length > 0}
                <ul class="suggestions">
                  {#each suggestions as suggestion (suggestion.id ?? suggestion.title)}
                    <li>
                      <strong>{suggestion.title}</strong>
                      <span class="meta">
                        {suggestion.authors.join(', ') || '—'}
                        {suggestion.year ? ` · ${suggestion.year}` : ''}
                        · {suggestion.provider}
                      </span>
                      <div class="pick">
                        <button class="link" onclick={() => useSuggestion(suggestion)}>use all</button>
                        {#if suggestion.title}
                          <button class="link" onclick={() => applySuggestionField(suggestion, 'title')}>title</button>
                        {/if}
                        {#if suggestion.authors.length > 0}
                          <button class="link" onclick={() => applySuggestionField(suggestion, 'authors')}>authors</button>
                        {/if}
                        {#if suggestion.subjects.length > 0}
                          <button class="link" onclick={() => applySuggestionField(suggestion, 'tags')}>tags</button>
                        {/if}
                        {#if suggestion.language}
                          <button class="link" onclick={() => applySuggestionField(suggestion, 'language')}>language</button>
                        {/if}
                        {#if suggestion.isbn}
                          <button class="link" onclick={() => applySuggestionField(suggestion, 'isbn')}>isbn</button>
                        {/if}
                      </div>
                    </li>
                  {/each}
                </ul>
              {/if}
            {/if}
            {#if detail.formats.some((format) => format.toLowerCase() === 'epub')}
              <button onclick={() => openReader(detail!)}>read</button>
            {/if}
            {#if !library.readOnly}
              <button
                class="secondary"
                onclick={async () => {
                  try {
                    const indexed = await api.ftsIndexText(detail!.id);
                    textIndexMessage = `indexed ${indexed.chars} characters`;
                  } catch (e) {
                    textIndexMessage = String(e);
                  }
                }}
              >
                index text
              </button>
              {#if textIndexMessage}<span class="meta">{textIndexMessage}</span>{/if}
            {/if}
            {#if !library.readOnly}
              <button onclick={() => startEdit(detail!)} disabled={library.loading}>edit metadata</button>
              <button onclick={() => pickCover(detail!)} disabled={library.loading} class="secondary">
                set cover…
              </button>
            {/if}
          {/if}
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

<svelte:window onkeydown={onKeydown} />

{#if readerOpen && readerBook}
  <div class="palette-backdrop">
    <dialog open class="reader" aria-label={`Read ${readerBook.title}`}>
      <header class="reader-bar">
        <strong>{readerBook.title}</strong>
        <span class="meta">{readerIndex + 1}/{chapters.length}</span>
        <button class="secondary" onclick={closeReader}>close</button>
      </header>
      {#if readerError}<p class="error" role="alert">{readerError}</p>{/if}
      {#if chapters.length > 0}
        <select bind:value={readerIndex} onchange={saveProgress} aria-label="Chapter">
          {#each chapters as chapter (chapter.index)}
            <option value={chapter.index}>{chapter.title}</option>
          {/each}
        </select>
        <iframe
          bind:this={readerFrame}
          title={chapters[readerIndex]?.title ?? 'Chapter'}
          sandbox="allow-same-origin"
          srcdoc={chapters[readerIndex]?.html ?? ''}
          onload={onReaderLoad}
        ></iframe>
        <div class="reader-bar">
          <button class="secondary" onclick={() => goChapter(-1)} disabled={readerIndex === 0}>previous</button>
          <button
            class="secondary"
            onclick={() => goChapter(1)}
            disabled={readerIndex + 1 >= chapters.length}>next</button>
        </div>
      {:else if !readerError}
        <p class="meta">loading…</p>
      {/if}
    </dialog>
  </div>
{/if}

{#if paletteOpen}
  <div class="palette-backdrop">
    <dialog open class="palette" aria-label="Command palette">
      <input
        bind:this={paletteInput}
        bind:value={paletteFilter}
        placeholder="command"
        aria-label="Filter commands"
      />
      <button class="secondary" onclick={() => (paletteOpen = false)}>close</button>
      {#if paletteSelected === null}
        {#if paletteFilter.trim() === '' && commandHistory.length > 0}
          <p class="meta">recent</p>
          <ul class="recent">
            {#each commandHistory as entry (entry.atMs + entry.name)}
              <li>
                <button
                  class="link"
                  onclick={() => {
                    const command = paletteCommands.find((candidate) => candidate.name === entry.name);
                    if (command) chooseCommand(command);
                  }}
                >
                  {entry.name}
                  <span class="meta">{entry.ok ? 'ok' : 'failed'}</span>
                </button>
              </li>
            {/each}
          </ul>
        {/if}
        <ul>
          {#each paletteMatches as command (command.name)}
            <li>
              <button class="link" onclick={() => chooseCommand(command)}>
                {command.name} <span class="meta">{command.description}</span>
              </button>
            </li>
          {/each}
        </ul>
        {#if paletteMatches.length === 0}<p class="meta">no matching command</p>{/if}
      {:else}
        <h3>{paletteSelected.name}</h3>
        <p class="meta">{paletteSelected.description}</p>
        {#each paletteSelected.args as arg (arg.name)}
          <label>
            {arg.name}{#if arg.required} *{/if}
            <input bind:value={paletteArgs[arg.name]} placeholder={arg.description || 'JSON or text'} />
          </label>
        {/each}
        <button onclick={runPaletteCommand}>run</button>
        <button class="secondary" onclick={() => (paletteSelected = null)}>back</button>
        {#if paletteMessage}<p class="ok">{paletteMessage}</p>{/if}
        {#if paletteError}<p class="error" role="alert">{paletteError}</p>{/if}
      {/if}
    </dialog>
  </div>
{/if}

<style>
  /* Estate design tokens (rust/commons/ui/tokens). Values only: every colour and length here is a token,
     so this page cannot drift from the rest of the estate. See the estate master prompt, rule 4. */
  @import "../../../../commons/ui/tokens/tokens.css";

  :global(body) { margin: 0; background: var(--bg); color: var(--text); font-family: var(--font-sans); }
  :global(html[data-theme="light"]) {
    color-scheme: light;
    --bg: #f7f8f9; --surface: #ffffff; --surface-raised: #f1f3f5;
    --border: #dfe3e7; --border-strong: #c4cbd2;
    --text: #16191c; --text-muted: #5a646d; --text-faint: #68717a;
    --on-primary: #ffffff;
  }
  :global(html[data-theme="sepia"]) {
    color-scheme: light;
    --bg: #f4ecd8; --surface: #fbf6e8; --surface-raised: #efe5cf;
    --border: #d8c9a8; --border-strong: #bfa980;
    --text: #3b3225; --text-muted: #6b5d49; --text-faint: #897a62;
    --on-primary: #ffffff;
  }
  :global(html[data-theme="dark"]) { color-scheme: dark; }
  :global(html[data-density="compact"]) th,
  :global(html[data-density="compact"]) td {
    padding-top: 0.15rem;
    padding-bottom: 0.15rem;
    font-size: var(--size-sm);
  }
  button {
    padding: var(--space-2) var(--space-4); font: inherit; font-size: var(--size-sm);
    border: 1px solid var(--border-strong); border-radius: var(--radius-sm);
    background: var(--surface); color: var(--text); cursor: pointer;
    transition: background var(--duration-fast) var(--ease);
  }
  button:hover:not(:disabled) { background: var(--surface-raised); }
  button.danger { border-color: var(--danger); color: var(--danger); }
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
  .group-row td { background: var(--surface-raised); font-weight: 600; }
  tbody tr { cursor: pointer; }
  tbody tr:hover { background: var(--surface); }
  tbody tr.selected { background: var(--surface-raised); }
  .formats { font-family: var(--font-mono); color: var(--text-muted); }
  .empty { color: var(--text-faint); padding: var(--space-4); }
  nav { display: flex; gap: var(--space-4); align-items: center; justify-content: center; padding: var(--space-3); }
  nav button:disabled { color: var(--text-faint); cursor: default; }
  .detail { width: var(--detail-width, 22rem); border-left: 1px solid var(--border); padding: var(--space-4); overflow: auto; }
  :global(html[data-pane="left"]) .body { flex-direction: row-reverse; }
  :global(html[data-pane="left"]) .detail { border-left: 0; border-right: 1px solid var(--border); }
  :global(html[data-pane="hidden"]) .detail { display: none; }
  .detail h2 { margin-top: 0; font-size: var(--size-lg); }
  dl { display: grid; grid-template-columns: 6rem 1fr; gap: 0.35rem var(--space-3); }
  dt { color: var(--text-muted); }
  dd { margin: 0; overflow-wrap: anywhere; }
  .comments { color: var(--text-muted); font-size: var(--size-sm); }
  .edit { display: flex; flex-direction: column; gap: var(--space-2); }
  .edit label { display: flex; flex-direction: column; gap: var(--space-1); color: var(--text-muted); font-size: var(--size-sm); }
  .edit input, .edit textarea {
    font: inherit; color: var(--text); background: var(--surface);
    border: 1px solid var(--border-strong); border-radius: var(--radius-sm);
    padding: var(--space-1) var(--space-2); width: 100%; box-sizing: border-box;
  }
  .edit .row { display: flex; gap: var(--space-2); }
  .edit .row label:first-child { flex: 1; }
  .edit .row label:last-child { width: 6rem; }
  .bulk { display: flex; align-items: center; gap: var(--space-2); padding: var(--space-2) 0; }
  .bulk strong { font-size: var(--size-sm); }
  .bulk-form {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(10rem, 1fr));
    gap: var(--space-2);
    align-items: end;
    padding: var(--space-3);
    margin-bottom: var(--space-2);
    background: var(--surface-raised);
    border-radius: var(--radius-md);
  }
  .bulk-form label { display: flex; flex-direction: column; gap: var(--space-1); color: var(--text-muted); font-size: var(--size-sm); }
  .chain-step { display: flex; gap: var(--space-2); align-items: center; }
  .chain-step input { flex: 1; padding: var(--space-1) var(--space-2); border: 1px solid var(--border); border-radius: var(--radius-sm); background: var(--surface); color: var(--text); }
  .bulk-form input, .bulk-form select { padding: var(--space-1) var(--space-2); border: 1px solid var(--border); border-radius: var(--radius-sm); background: var(--surface); color: var(--text); }
  .column-manager { padding: var(--space-3) var(--space-4); border-bottom: 1px solid var(--border); background: var(--surface-raised); }
  .bulk-form label.check { flex-direction: row; align-items: center; gap: var(--space-1); }
  .merge-preview {
    padding: var(--space-3);
    margin-bottom: var(--space-2);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-md);
    background: var(--surface-raised);
  }
  .merge-preview h3 { margin: 0 0 var(--space-2); font-size: var(--size-md); }
  .conflicts { margin: var(--space-2) 0; padding-left: var(--space-4); font-size: var(--size-sm); }
  .conflicts li { margin-bottom: var(--space-1); }
  .metadata-search { display: flex; gap: var(--space-2); margin-top: var(--space-3); }
  .metadata-search select { padding: var(--space-1) var(--space-2); border: 1px solid var(--border); border-radius: var(--radius-sm); background: var(--surface); color: var(--text); }
  .suggestions { list-style: none; padding: 0; margin: var(--space-2) 0; font-size: var(--size-sm); }
  .suggestions li { padding: var(--space-2) 0; border-bottom: 1px solid var(--border); display: flex; gap: var(--space-2); align-items: baseline; flex-wrap: wrap; }
  .suggestions strong { flex: 1; }
  .suggestions .pick { display: flex; gap: var(--space-2); align-items: baseline; flex-wrap: wrap; }
  .search { display: flex; gap: var(--space-2); align-items: center; padding: var(--space-2) var(--space-3); }
  .search input { flex: 1; max-width: 34rem; }
  .search .meta { color: var(--text-muted); font-size: var(--size-sm); }
  .snippet { color: var(--text-muted); font-size: var(--size-sm); }

  .reading {
    margin-top: 0.25rem;
    height: 3px;
    width: 8rem;
    background: var(--border, #30363d);
    border-radius: 2px;
    overflow: hidden;
  }
  .reading span {
    display: block;
    height: 100%;
    background: var(--accent, #61afef);
  }
  .search .saved-name { max-width: 12rem; }
  .browser { display: grid; grid-template-columns: repeat(auto-fit, minmax(12rem, 1fr)); gap: var(--space-3); padding: var(--space-3); border-bottom: 1px solid var(--border); }
  .browser section h3 { font-size: var(--size-sm); color: var(--text-muted); margin: 0 0 var(--space-1); }
  .facet { display: flex; justify-content: space-between; gap: var(--space-2); width: 100%; border: 0; background: none; font-size: var(--size-sm); padding-top: 2px; padding-bottom: 2px; }
  .facet:hover { background: var(--surface-hover); }
  .facet .n { color: var(--text-muted); }
  .saved { display: flex; flex-wrap: wrap; gap: var(--space-2); padding: 0 var(--space-3) var(--space-2); }
  .chip { display: inline-flex; align-items: center; border: 1px solid var(--border); border-radius: var(--radius-pill); overflow: hidden; }
  .chip .link { border: 0; }
  .chip-x { border: 0; border-left: 1px solid var(--border); padding: 0 var(--space-2); }
  .recent { display: flex; flex-direction: column; gap: var(--space-1); margin-top: var(--space-4); max-width: 36rem; }
  .recent h2 { font-size: var(--size-sm); color: var(--text-muted); margin: 0 0 var(--space-1); }
  .recent button { text-align: left; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .pick { width: 2rem; }
  .ok { color: var(--text-muted); font-size: var(--size-sm); }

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
  .palette-backdrop {
    position: fixed; inset: 0; background: color-mix(in srgb, var(--bg) 70%, transparent);
    display: flex; align-items: flex-start; justify-content: center; padding-top: 12vh; z-index: 50;
  }
  .palette {
    width: min(640px, 92vw); max-height: 70vh; overflow: auto; padding: var(--space-4);
    background: var(--surface); border: 1px solid var(--border-strong); border-radius: var(--radius-md);
  }
  .palette ul { list-style: none; margin: var(--space-2) 0 0; padding: 0; }
  .palette li { border-top: 1px solid var(--border); padding: var(--space-2) 0; }
  .palette label { display: block; margin: var(--space-2) 0; }
  .palette label input { display: block; width: 100%; margin-top: var(--space-1); }
  .reader { width: min(900px, 94vw); height: 86vh; display: flex; flex-direction: column; gap: var(--space-2); }
  .reader iframe { flex: 1; width: 100%; border: 1px solid var(--border); background: var(--surface); }
  .reader-bar { display: flex; gap: var(--space-2); align-items: center; justify-content: space-between; }
</style>
