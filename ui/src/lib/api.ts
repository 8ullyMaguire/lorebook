/**
 * The typed boundary to Rust.
 *
 * Every call into the backend goes through here, for one reason: the command
 * names and payload shapes are declared in exactly one place, so a rename in
 * `src-tauri/src/lib.rs` breaks the build here instead of failing at runtime
 * with "command not found" in front of a user.
 *
 * Tauri lowercases command names by default, so `list_books` is invoked as
 * `list_books`. Arguments are a single object, matching the `rename_all =
 * "camelCase"` on the Rust DTOs.
 */
import { invoke } from '@tauri-apps/api/core';

/** One book, as `BookDto` in `src-tauri/src/lib.rs`. */
export interface Book {
  id: number;
  title: string;
  sort: string | null;
  authorSort: string | null;
  timestampMs: number | null;
  pubdateMs: number | null;
  seriesIndex: number;
  hasCover: boolean;
  authors: string[];
  tags: string[];
  series: string | null;
  formats: string[];
  publisher: string | null;
  languages: string[];
  identifiers: { scheme: string; value: string }[];
  comments: string | null;
  lastModified: string | null;
  /** Rendered built-in column templates, keyed by column name. */
  display?: Record<string, string>;
}

/** A partial edit, as `BookEdit` in `lorebook-calibre`. */
export interface BookEdit {
  title?: string;
  authors?: string[];
  series?: string;
  seriesIndex?: number;
  tags?: string[];
  publisher?: string;
  languages?: string[];
  identifiers?: { scheme: string; value: string }[];
  comments?: string;
  expectedModified?: string;
}

/** A saved command chain, as `SavedChain` in `lorebook-calibre`. */
export interface SavedChain {
  name: string;
  steps: string;
  created_at: string;
}

/** One page of books, as `BookPage`. */
export interface BookPage {
  books: Book[];
  total: number;
  offset: number;
  limit: number;
}

export function openLibrary(path: string, readOnly = false): Promise<number> {
  return invoke<number>('open_library', { path, readOnly });
}

export function createLibrary(path: string): Promise<number> {
  return invoke<number>('create_library', { path });
}

export function closeLibrary(): Promise<void> {
  return invoke<void>('close_library');
}

export function libraryPath(): Promise<string | null> {
  return invoke<string | null>('library_path');
}

/** Whether the open library refuses writes. */
export function libraryReadOnly(): Promise<boolean> {
  return invoke<boolean>('library_read_only');
}

export function listBooks(limit: number, offset: number): Promise<BookPage> {
  return invoke<BookPage>('list_books', { limit, offset });
}

export function searchBooks(query: string, limit: number, offset: number): Promise<BookPage> {
  return invoke<BookPage>('search_books', { query, limit, offset });
}

export interface FtsStatus {
  indexed: number;
  books: number;
  stale: boolean;
}

export interface FtsHit {
  book: Book;
  snippet: string;
}

export interface FtsPage {
  hits: FtsHit[];
  total: number;
}

export function ftsStatus(): Promise<FtsStatus> {
  return invoke<FtsStatus>('fts_status');
}

export function ftsReindex(): Promise<{ indexed: number }> {
  return invoke<{ indexed: number }>('fts_reindex');
}

export function ftsSearch(query: string, limit: number, offset: number): Promise<FtsPage> {
  return invoke<FtsPage>('fts_search', { query, limit, offset });
}

export function ftsTextStatus(): Promise<FtsStatus> {
  return invoke<FtsStatus>('fts_text_status');
}

export function ftsIndexText(book: number): Promise<{ book: number; chars: number }> {
  return invoke<{ book: number; chars: number }>('fts_index_text', { book });
}

export function ftsIndexAll(): Promise<{ indexed: number; failed: unknown[] }> {
  return invoke<{ indexed: number; failed: unknown[] }>('fts_index_all');
}

export function ftsTextSearch(query: string, limit: number, offset: number): Promise<FtsPage> {
  return invoke<FtsPage>('fts_text_search', { query, limit, offset });
}

export interface ProfileView {
  name: string;
  query: string;
  columns: string[];
  sort: string | null;
  groupBy: string | null;
}

export interface ColorRule {
  column: string;
  op: 'eq' | 'contains' | 'gte' | 'lte';
  value: string;
  color: string;
}

export interface Profile {
  ui: {
    theme: string;
    density: string;
    paneLayout: string;
    paneWidth: number;
    saveTemplate: string;
  };
  keys: Record<string, string>;
  views: ProfileView[];
  colors: ColorRule[];
}

export interface WasmPluginSummary {
  id: string;
  name: string;
  version: string;
  capabilities: string[];
  path: string;
  module: boolean;
  active: boolean;
}

export interface WasmPluginList {
  plugins: WasmPluginSummary[];
  errors: string[];
}

export interface PluginAction {
  id: string;
  status: string;
  error?: string | null;
}

export interface PluginActionResult {
  plugins: PluginAction[];
}

export interface CommandHistoryEntry {
  name: string;
  atMs: number;
  ok: boolean;
  error?: string | null;
}

export function commandHistory(limit = 20): Promise<CommandHistoryEntry[]> {
  return invoke<CommandHistoryEntry[]>('command_history', { limit });
}

export interface SavedSearch {
  id: number;
  name: string;
  query: string;
  created_at: string;
}

export function savedSearches(): Promise<{ searches: SavedSearch[] }> {
  return invoke<{ searches: SavedSearch[] }>('saved_searches');
}

export function saveSearch(name: string, query: string): Promise<SavedSearch> {
  return invoke<SavedSearch>('save_search', { name, query });
}

export function deleteSearch(name: string): Promise<{ deleted: boolean }> {
  return invoke<{ deleted: boolean }>('delete_search', { name });
}

export interface FacetCount {
  name: string;
  count: number;
  depth: number;
}

export type FacetName = 'authors' | 'tags' | 'series' | 'publishers' | 'languages' | 'formats';

export function facets(facet: FacetName): Promise<{ facet: FacetName; items: FacetCount[] }> {
  return invoke<{ facet: FacetName; items: FacetCount[] }>('facet_counts', { facet });
}

export interface VirtualLibrary {
  name: string;
  query: string;
  count: number;
}

export function virtualLibraries(): Promise<{ libraries: VirtualLibrary[] }> {
  return invoke<{ libraries: VirtualLibrary[] }>('virtual_libraries');
}

export function getBook(id: number): Promise<Book | null> {
  return invoke<Book | null>('get_book', { id });
}

export function updateBook(id: number, edit: BookEdit): Promise<Book> {
  return invoke<Book>('update_book', { id, edit });
}

export function setBookCover(book: number, path: string): Promise<Book> {
  return invoke<Book>('set_book_cover', { book, path });
}

export interface BulkEdit {
  addTags?: string[];
  removeTags?: string[];
  /** An empty string clears the publisher. */
  setPublisher?: string;
  /** An empty string clears the series. */
  setSeries?: string;
  seriesIndex?: number;
  addLanguages?: string[];
  removeLanguages?: string[];
}

export function bulkUpdate(books: number[], edit: BulkEdit): Promise<{ updated: number }> {
  return invoke<{ updated: number }>('bulk_update_books', { books, edit });
}

export interface ProviderSpec {
  id: string;
  name: string;
  requiresKey: boolean;
  enabled: boolean;
  reason: string | null;
  capabilities: { covers: boolean; subjects: boolean; language: boolean; freeText: boolean };
}

export interface Suggestion {
  provider: string;
  id: string | null;
  title: string;
  authors: string[];
  year: number | null;
  isbn: string | null;
  language: string | null;
  subjects: string[];
  coverUrl: string | null;
}

export function loadProfile(): Promise<Profile> {
  return invoke<Profile>('load_profile');
}

export function exportProfile(path: string): Promise<null> {
  return invoke<null>('export_profile', { path });
}

export function reorderProfileViews(names: string[]): Promise<null> {
  return invoke<null>('reorder_profile_views', { names });
}

export function saveProfileView(
  name: string,
  query: string,
  columns: string[],
  sort: string | null,
  groupBy: string | null
): Promise<null> {
  return invoke<null>('save_profile_view', { name, query, columns, sort, groupBy });
}

export function recentLibraries(): Promise<{ libraries: string[] }> {
  return invoke<{ libraries: string[] }>('recent_libraries');
}

export function metadataProviders(): Promise<{ providers: ProviderSpec[] }> {
  return invoke<{ providers: ProviderSpec[] }>('metadata_providers');
}

export function metadataSearch(
  provider: string,
  query: string,
  key?: string
): Promise<{ suggestions: Suggestion[] }> {
  return invoke<{ suggestions: Suggestion[] }>('metadata_search', { provider, query, key });
}

export function metadataApply(
  book: number,
  suggestion: Suggestion,
  fields: string[]
): Promise<Book> {
  return invoke<Book>('metadata_apply', { book, suggestion, fields });
}

export interface CustomColumn {
  id: number;
  label: string;
  name: string;
  datatype: string;
  isMultiple: boolean;
  editable: boolean;
  normalized: boolean;
  enumValues: string[];
  template: string | null;
  dateFormat: string | null;
  numberFormat: string | null;
  position: number;
  hidden: boolean;
}

export interface ColumnLayout {
  label: string;
  position: number;
  hidden: boolean;
}

export function listColumns(): Promise<{ columns: CustomColumn[] }> {
  return invoke<{ columns: CustomColumn[] }>('list_columns');
}

export function createColumn(
  label: string,
  name: string,
  datatype: string,
  multiple: boolean,
  enumValues: string[],
  template?: string
): Promise<{ id: number }> {
  return invoke<{ id: number }>('create_column', {
    label,
    name,
    datatype,
    multiple,
    enumValues,
    template: template ?? null
  });
}

export function arrangeColumns(columns: ColumnLayout[]): Promise<null> {
  return invoke<null>('arrange_columns', { columns });
}

export function renameColumn(label: string, name: string): Promise<null> {
  return invoke<null>('rename_column', { label, name });
}

export function setColumnTemplate(label: string, template: string): Promise<{ changed: boolean }> {
  return invoke<{ changed: boolean }>('set_column_template', { label, template });
}

export function setColumnFormat(
  label: string,
  dateFormat: string | null,
  numberFormat: string | null
): Promise<{ changed: boolean }> {
  return invoke<{ changed: boolean }>('set_column_format', {
    label,
    dateFormat,
    numberFormat
  });
}

export function deleteColumn(label: string): Promise<{ deleted: boolean }> {
  return invoke<{ deleted: boolean }>('delete_column', { label });
}

export function customValues(book: number): Promise<{ values: Record<string, unknown> }> {
  return invoke<{ values: Record<string, unknown> }>('custom_values', { book });
}

export function setCustomValue(book: number, label: string, value: unknown): Promise<{ ok: boolean }> {
  return invoke<{ ok: boolean }>('set_custom_value', { book, label, value });
}

export interface MergeSide {
  id: number;
  title: string;
  authors: string[];
  formats: string[];
}

export interface MergeConflict {
  field: string;
  keeper: string;
  loser: string;
}

export interface MergePreview {
  canMerge: boolean;
  reason: string | null;
  keeper: MergeSide;
  loser: MergeSide;
  conflicts: MergeConflict[];
}

export function mergePreview(keeper: number, loser: number): Promise<MergePreview> {
  return invoke<MergePreview>('merge_preview', { keeper, loser });
}

export function mergeBooks(
  keeper: number,
  loser: number
): Promise<{ book: Book; warnings: string[] }> {
  return invoke<{ book: Book; warnings: string[] }>('merge_books', { keeper, loser });
}

export interface TrashEntry {
  trashId: number;
  bookId: number;
  title: string;
  authors: string[];
  trashedAt: string;
  hasFiles: boolean;
}

export function listTrash(): Promise<{ entries: TrashEntry[] }> {
  return invoke<{ entries: TrashEntry[] }>('list_trash');
}

export function trashBooks(books: number[]): Promise<{ trashed: number }> {
  return invoke<{ trashed: number }>('trash_books', { books });
}

export function restoreBooks(trash: number[]): Promise<{ books: number[] }> {
  return invoke<{ books: number[] }>('restore_books', { trash });
}

/** One scan's result, as `ScanReport` in `lorebook-scan`. */
export interface ScanReport {
  added: number;
  updated: number;
  missing: number;
  errors: [string, string][];
  skippedSymlinks: string[];
  inboxProposed: number;
  warnings: [string, string][];
}

/** A pair the scan believes may be one work. */
export interface InboxPair {
  inboxItem: number;
  book: number;
  bookTitle: string;
  otherBook: number;
  otherBookTitle: string;
  reason: string;
  evidence: string;
  confidence: number;
  bookFormat: string | null;
  otherFormat: string | null;
}

/** An inbox item that is not a pair, e.g. a file with no parseable name. */
export interface InboxItem {
  id: number;
  book: number;
  bookTitle: string;
  reason: string;
  suggestion: string;
  confidence: number;
  createdAt: string;
}

export interface InboxView {
  pairs: InboxPair[];
  items: InboxItem[];
}

export interface MissingSource {
  source: number;
  book: number;
  bookTitle: string;
  format: string;
  path: string;
}

export interface LocatedSource {
  source: number;
  book: number;
  path: string;
  format: string;
  contentHash: string;
  state: string;
}

export function scanDirectory(
  path: string,
  recursive = true,
  followSymlinks = false
): Promise<ScanReport> {
  return invoke<ScanReport>('scan_directory', { path, recursive, followSymlinks });
}

export function listInbox(): Promise<InboxView> {
  return invoke<InboxView>('list_inbox');
}

export function resolveInbox(
  item: number,
  action: 'merge' | 'keep_separate' | 'defer'
): Promise<{ outcome: string }> {
  return invoke<{ outcome: string }>('resolve_inbox', { item, action });
}

export function missingSources(): Promise<MissingSource[]> {
  return invoke<MissingSource[]>('missing_sources');
}

/**
 * Re-point a missing source at its new path.
 *
 * `force` accepts different bytes; without it the backend refuses a hash
 * mismatch, and the UI asks before retrying. Format mismatches are always
 * refused.
 */
export function locateSource(
  source: number,
  path: string,
  force = false
): Promise<LocatedSource> {
  return invoke<LocatedSource>('locate_source', { source, path, force });
}

export function adoptSource(source: number, destination: string): Promise<string> {
  return invoke<string>('adopt_source', { source, destination });
}

export type ImportMode = 'managed' | 'symlink' | 'reference';

export interface ImportOutcome {
  book: number;
  source: number;
  kind: string;
  path: string;
  bookPath: string | null;
  warnings: string[];
}

export function importBook(book: number, mode: ImportMode = 'managed'): Promise<ImportOutcome[]> {
  return invoke<ImportOutcome[]>('import_book', { book, mode });
}

export interface CommandArg {
  name: string;
  required: boolean;
  description: string;
}

export interface CommandInfo {
  name: string;
  description: string;
  args: CommandArg[];
  undoable: boolean;
  permissions: string[];
}

export function kernelCommands(): Promise<CommandInfo[]> {
  return invoke<CommandInfo[]>('kernel_commands');
}

export function invokeCommand(
  name: string,
  args: Record<string, unknown> = {}
): Promise<unknown> {
  return invoke<unknown>('kernel_invoke', { name, args });
}

export function installBundledPlugins(overwrite = false): Promise<PluginActionResult> {
  return invokeCommand('plugins.install_bundled', { overwrite }) as Promise<PluginActionResult>;
}

export function uninstallPlugin(id: string, purgeState = false): Promise<PluginAction> {
  return invokeCommand('plugins.uninstall', { id, purgeState }) as Promise<PluginAction>;
}

export function reloadPlugin(id: string): Promise<PluginAction> {
  return invokeCommand('plugins.reload', { id }) as Promise<PluginAction>;
}


export interface Chapter {
  index: number;
  href: string;
  title: string;
  html: string;
}

export interface ReadingState {
  book: number;
  format: string;
  device: string;
  cfi: string;
  posFrac: number;
  epoch: string;
}

export function customValuesPage(
  books: number[]
): Promise<Record<string, Record<string, unknown>>> {
  return invoke<Record<string, Record<string, unknown>>>('custom_values_page', { books });
}

export function readingPage(bookIds: number[], device: string): Promise<ReadingState[]> {
  return invoke<ReadingState[]>('reading_page', { bookIds, device });
}

export function bookChapters(book: number): Promise<Chapter[]> {
  return invoke<Chapter[]>('book_chapters', { book });
}

export function getReadingState(
  book: number,
  format: string,
  device: string
): Promise<ReadingState | null> {
  return invoke<ReadingState | null>('get_reading_state', { book, format, device });
}

export function setReadingState(
  book: number,
  format: string,
  device: string,
  posFrac: number,
  cfi = '',
  chapter?: number
): Promise<ReadingState> {
  return invoke<ReadingState>('set_reading_state', { book, format, device, cfi, chapter, posFrac });
}
