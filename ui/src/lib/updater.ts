/** Thin adapter from the Tauri updater plugin to the pure update state machine. */
import { invoke } from '@tauri-apps/api/core';
import { check, type DownloadEvent, type Update } from '@tauri-apps/plugin-updater';
import {
  reduceUpdate,
  type AvailableUpdate,
  type UpdateEvent,
  type UpdateState,
} from './update-state';

export type UpdateDispatch = (event: UpdateEvent) => void;

let pending: Update | null = null;

function metadata(update: Update): AvailableUpdate {
  return {
    version: update.version,
    currentVersion: update.currentVersion,
    notes: update.body ?? null,
    date: update.date ?? null,
  };
}

function message(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

/** Check the configured endpoint. No network request happens before this call. */
export async function checkForUpdate(dispatch: UpdateDispatch): Promise<Update | null> {
  dispatch({ type: 'check' });
  try {
    const update = await check();
    if (pending) await pending.close();
    pending = update;
    if (!update) {
      dispatch({ type: 'none' });
      return null;
    }
    dispatch({ type: 'available', update: metadata(update) });
    return update;
  } catch (error) {
    pending = null;
    dispatch({ type: 'fail', message: message(error) });
    throw error;
  }
}

/** Download, verify, install, then ask the shell to restart. */
export async function installUpdate(dispatch: UpdateDispatch): Promise<void> {
  if (!pending) throw new Error('no update has been checked');
  const update = pending;
  dispatch({ type: 'download' });
  try {
    await update.downloadAndInstall(
      (event: DownloadEvent) => {
        if (event.event === 'Started') {
          dispatch({ type: 'progress', chunk: 0, total: event.data.contentLength ?? null });
        } else if (event.event === 'Progress') {
          dispatch({ type: 'progress', chunk: event.data.chunkLength, total: null });
        }
      },
      { restartAfterInstall: false },
    );
    pending = null;
    dispatch({ type: 'finished' });
  } catch (error) {
    pending = null;
    dispatch({ type: 'fail', message: message(error) });
    throw error;
  }

  try {
    await invoke('restart_app');
  } catch (error) {
    dispatch({ type: 'fail', message: `installed; restart failed: ${message(error)}` });
    throw error;
  }
}

/** Release a checked update without installing it. */
export async function clearUpdate(): Promise<void> {
  if (pending) await pending.close();
  pending = null;
}

/** Convenience for callers that keep their own state object. */
export function dispatchUpdate(state: UpdateState, event: UpdateEvent): UpdateState {
  return reduceUpdate(state, event);
}
