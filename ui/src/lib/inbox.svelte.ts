/**
 * The inbox: what the scan is unsure about, and the last scan report.
 *
 * A rune module for the same reason `library` is one: the backend has one open
 * library and therefore one inbox. The store owns no business rules; merge and
 * keep-separate are backend commands, and this only carries the answer there.
 */
import * as api from './api';

class InboxStore {
  view = $state<api.InboxView>({ pairs: [], items: [] });
  missing = $state<api.MissingSource[]>([]);
  report = $state<api.ScanReport | null>(null);
  loading = $state(false);
  error = $state<string | null>(null);

  get count() {
    return this.view.pairs.length + this.view.items.length;
  }

  private fail(e: unknown) {
    this.error = typeof e === 'string' ? e : String(e);
  }

  async refresh() {
    this.loading = true;
    this.error = null;
    try {
      this.view = await api.listInbox();
      this.missing = await api.missingSources();
    } catch (e) {
      this.fail(e);
    } finally {
      this.loading = false;
    }
  }

  /** Scan a folder, then refresh both the inbox and the library page. */
  async scan(path: string, recursive = true) {
    this.loading = true;
    this.error = null;
    try {
      this.report = await api.scanDirectory(path, recursive);
      await this.refresh();
      return this.report;
    } catch (e) {
      this.fail(e);
      return null;
    } finally {
      this.loading = false;
    }
  }

  async resolve(item: number, action: 'merge' | 'keep_separate' | 'defer') {
    this.loading = true;
    this.error = null;
    try {
      await api.resolveInbox(item, action);
      await this.refresh();
    } catch (e) {
      this.fail(e);
    } finally {
      this.loading = false;
    }
  }

  async adopt(source: number, destination: string) {
    this.error = null;
    try {
      return await api.adoptSource(source, destination);
    } catch (e) {
      this.fail(e);
      return null;
    }
  }

  /**
   * Re-point a missing source. Returns null and sets `error` on refusal; the
   * view inspects a hash-mismatch message and may retry with `force`.
   */
  async locate(source: number, path: string, force = false) {
    this.loading = true;
    this.error = null;
    try {
      const located = await api.locateSource(source, path, force);
      await this.refresh();
      return located;
    } catch (e) {
      this.fail(e);
      return null;
    } finally {
      this.loading = false;
    }
  }

  clearError() {
    this.error = null;
  }
}

export const inbox = new InboxStore();
