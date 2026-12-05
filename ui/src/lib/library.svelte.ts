/**
 * Which library is open, and the current page of books.
 *
 * A Svelte 5 rune module rather than a context: there is exactly one library
 * open at a time (the Rust side holds a single `Option<Library>`), so a
 * module-level rune is the accurate model. A context would imply a tree of
 * libraries that cannot exist.
 */
import * as api from './api';

/** Books per request. Matches the shell's default page size. */
export const PAGE_SIZE = 100;

class LibraryStore {
  path = $state<string | null>(null);
  total = $state(0);
  books = $state<api.Book[]>([]);
  columns = $state<api.CustomColumn[]>([]);
  profile = $state<api.Profile | null>(null);
  providers = $state<api.ProviderSpec[]>([]);
  selected = $state<api.Book | null>(null);
  readOnly = $state(false);
  loading = $state(false);
  error = $state<string | null>(null);

  get isOpen() {
    return this.path !== null;
  }

  get pageCount() {
    return Math.max(1, Math.ceil(this.total / PAGE_SIZE));
  }

  private fail(e: unknown) {
    // Tauri rejects with a plain string, because the Rust side converts
    // CalibreError to a message for display. Anything else is a bug and is
    // worth seeing as such.
    this.error = typeof e === 'string' ? e : String(e);
  }

  async loadProfile(): Promise<void> {
    try {
      this.profile = await api.loadProfile();
    } catch {
      this.profile = null;
    }
  }

  async reorderViews(names: string[]): Promise<boolean> {
    this.loading = true;
    this.error = null;
    try {
      await api.reorderProfileViews(names);
      await this.loadProfile();
      return true;
    } catch (e) {
      this.fail(e);
      return false;
    } finally {
      this.loading = false;
    }
  }

  async open(path: string, readOnly = false) {
    this.loading = true;
    this.error = null;
    try {
      this.total = await api.openLibrary(path, readOnly);
      this.path = path;
      // Read the mode back instead of trusting the argument: the backend is
      // the owner of the connection, and a future open path may infer it.
      this.readOnly = await api.libraryReadOnly();
      await this.reload();
      await this.loadColumns();
      await this.loadProviders();
      await this.loadProfile();
    } catch (e) {
      this.fail(e);
    } finally {
      this.loading = false;
    }
  }

  async create(path: string) {
    this.loading = true;
    this.error = null;
    try {
      this.total = await api.createLibrary(path);
      this.path = path;
      this.readOnly = false;
      await this.reload();
      await this.loadColumns();
      await this.loadProviders();
      await this.loadProfile();
    } catch (e) {
      this.fail(e);
    } finally {
      this.loading = false;
    }
  }

  async reload() {
    if (!this.isOpen) return;
    this.loading = true;
    try {
      const page = await api.listBooks(PAGE_SIZE, 0);
      this.books = page.books;
      this.total = page.total;
    } catch (e) {
      this.fail(e);
    } finally {
      this.loading = false;
    }
  }

  async close() {
    try {
      await api.closeLibrary();
    } catch (e) {
      this.fail(e);
    }
    this.path = null;
    this.books = [];
    this.total = 0;
    this.selected = null;
    this.readOnly = false;
  }

  /** Load a book's full detail, including its formats and file sources. */
  async select(id: number) {
    try {
      this.selected = await api.getBook(id);
    } catch (e) {
      this.fail(e);
    }
  }

  /** Apply a metadata edit and keep the selected book in sync. */
  async updateBook(id: number, edit: api.BookEdit) {
    this.loading = true;
    this.error = null;
    try {
      this.selected = await api.updateBook(id, edit);
      await this.reload();
      return this.selected;
    } catch (e) {
      this.fail(e);
      return null;
    } finally {
      this.loading = false;
    }
  }

  async loadProviders() {
    try {
      this.providers = (await api.metadataProviders()).providers;
    } catch (e) {
      this.fail(e);
    }
  }

  async searchMetadata(provider: string, query: string, key?: string): Promise<api.Suggestion[]> {
    try {
      return (await api.metadataSearch(provider, query, key)).suggestions;
    } catch (e) {
      this.fail(e);
      return [];
    }
  }

  /** Apply selected fields from one suggestion, keeping the selection in sync. */
  async applySuggestion(
    id: number,
    suggestion: api.Suggestion,
    fields: string[]
  ): Promise<api.Book | null> {
    this.loading = true;
    this.error = null;
    try {
      this.selected = await api.metadataApply(id, suggestion, fields);
      await this.reload();
      return this.selected;
    } catch (e) {
      this.fail(e);
      return null;
    } finally {
      this.loading = false;
    }
  }

  async loadColumns() {
    try {
      this.columns = (await api.listColumns()).columns;
    } catch (e) {
      this.fail(e);
    }
  }

  async createColumn(
    label: string,
    name: string,
    datatype: string,
    multiple = false,
    enumValues: string[] = [],
    template?: string
  ): Promise<number | null> {
    this.loading = true;
    this.error = null;
    try {
      const report = await api.createColumn(label, name, datatype, multiple, enumValues, template);
      await this.loadColumns();
      return report.id;
    } catch (e) {
      this.fail(e);
      return null;
    } finally {
      this.loading = false;
    }
  }

  async arrangeColumns(columns: api.ColumnLayout[]): Promise<boolean> {
    this.loading = true;
    this.error = null;
    try {
      await api.arrangeColumns(columns);
      await this.loadColumns();
      return true;
    } catch (e) {
      this.fail(e);
      return false;
    } finally {
      this.loading = false;
    }
  }

  async renameColumn(label: string, name: string): Promise<boolean> {
    this.loading = true;
    this.error = null;
    try {
      await api.renameColumn(label, name);
      await this.loadColumns();
      return true;
    } catch (e) {
      this.fail(e);
      return false;
    } finally {
      this.loading = false;
    }
  }

  async setColumnFormat(
    label: string,
    dateFormat: string | null,
    numberFormat: string | null
  ): Promise<boolean> {
    this.loading = true;
    this.error = null;
    try {
      await api.setColumnFormat(label, dateFormat, numberFormat);
      await this.loadColumns();
      return true;
    } catch (e) {
      this.fail(e);
      return false;
    } finally {
      this.loading = false;
    }
  }

  async setColumnTemplate(label: string, template: string): Promise<boolean> {
    this.loading = true;
    this.error = null;
    try {
      await api.setColumnTemplate(label, template);
      await this.loadColumns();
      return true;
    } catch (e) {
      this.fail(e);
      return false;
    } finally {
      this.loading = false;
    }
  }

  async deleteColumn(label: string): Promise<boolean> {
    this.loading = true;
    this.error = null;
    try {
      await api.deleteColumn(label);
      await this.loadColumns();
      return true;
    } catch (e) {
      this.fail(e);
      return false;
    } finally {
      this.loading = false;
    }
  }

  async customValues(book: number): Promise<Record<string, unknown>> {
    try {
      return (await api.customValues(book)).values;
    } catch (e) {
      this.fail(e);
      return {};
    }
  }

  async setCustomValue(book: number, label: string, value: unknown): Promise<boolean> {
    this.loading = true;
    this.error = null;
    try {
      await api.setCustomValue(book, label, value);
      return true;
    } catch (e) {
      this.fail(e);
      return false;
    } finally {
      this.loading = false;
    }
  }

  /** Apply one edit to many books. Returns how many changed. */
  async bulkUpdate(books: number[], edit: api.BulkEdit): Promise<number | null> {
    this.loading = true;
    this.error = null;
    try {
      const report = await api.bulkUpdate(books, edit);
      await this.reload();
      return report.updated;
    } catch (e) {
      this.fail(e);
      return null;
    } finally {
      this.loading = false;
    }
  }

  async mergePreview(keeper: number, loser: number): Promise<api.MergePreview | null> {
    try {
      return await api.mergePreview(keeper, loser);
    } catch (e) {
      this.fail(e);
      return null;
    }
  }

  /** Merge `loser` into `keeper`; formats must be disjoint. */
  async merge(keeper: number, loser: number): Promise<api.Book | null> {
    this.loading = true;
    this.error = null;
    try {
      const report = await api.mergeBooks(keeper, loser);
      await this.reload();
      this.selected = report.book;
      return report.book;
    } catch (e) {
      this.fail(e);
      return null;
    } finally {
      this.loading = false;
    }
  }

  /** Move books to the trash; their files wait under .lorebook-trash. */
  async trash(books: number[]): Promise<number | null> {
    this.loading = true;
    this.error = null;
    try {
      const report = await api.trashBooks(books);
      await this.reload();
      return report.trashed;
    } catch (e) {
      this.fail(e);
      return null;
    } finally {
      this.loading = false;
    }
  }

  async listTrash(): Promise<api.TrashEntry[]> {
    try {
      return (await api.listTrash()).entries;
    } catch (e) {
      this.fail(e);
      return [];
    }
  }

  async restore(trash: number[]): Promise<number | null> {
    this.loading = true;
    this.error = null;
    try {
      const report = await api.restoreBooks(trash);
      await this.reload();
      return report.books.length;
    } catch (e) {
      this.fail(e);
      return null;
    } finally {
      this.loading = false;
    }
  }

  /** Copy an image next to the book as its cover. */
  async setCover(book: number, path: string) {
    this.loading = true;
    this.error = null;
    try {
      this.selected = await api.setBookCover(book, path);
      await this.reload();
      return this.selected;
    } catch (e) {
      this.fail(e);
      return null;
    } finally {
      this.loading = false;
    }
  }

  /** Copy a scanned book's files into the Calibre layout (managed by default). */
  async importBook(id: number, mode: api.ImportMode = 'managed') {
    this.loading = true;
    this.error = null;
    try {
      const outcomes = await api.importBook(id, mode);
      await this.reload();
      await this.select(id);
      return outcomes;
    } catch (e) {
      this.fail(e);
      return [];
    } finally {
      this.loading = false;
    }
  }

  clearError() {
    this.error = null;
  }
}

export const library = new LibraryStore();
