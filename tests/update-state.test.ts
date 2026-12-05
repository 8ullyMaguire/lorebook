import assert from "node:assert/strict";
import test from "node:test";
import {
  initialUpdateState,
  reduceUpdate,
  type UpdateState,
} from "../ui/src/lib/update-state.ts";

const available = {
  version: "0.2.0",
  currentVersion: "0.1.0",
  notes: "Fixes the reader.",
  date: "2026-12-05T00:00:00Z",
};

function apply(state: UpdateState, ...events: Parameters<typeof reduceUpdate>[1][]) {
  return events.reduce(reduceUpdate, state);
}

test("checking reaches an available update with notes", () => {
  const state = apply(initialUpdateState, { type: "check" }, { type: "available", update: available });
  assert.equal(state.phase, "available");
  assert.deepEqual(state.update, available);
});

test("checking reaches up-to-date when the endpoint has no update", () => {
  const state = apply(initialUpdateState, { type: "check" }, { type: "none" });
  assert.equal(state.phase, "up-to-date");
  assert.equal(state.update, null);
});

test("download accumulates progress and finishes", () => {
  const state = apply(
    initialUpdateState,
    { type: "check" },
    { type: "available", update: available },
    { type: "download" },
    { type: "progress", chunk: 10, total: 30 },
    { type: "progress", chunk: 20, total: 30 },
    { type: "finished" },
  );
  assert.equal(state.phase, "installed");
  assert.equal(state.downloaded, 30);
  assert.equal(state.total, 30);
});

test("install cannot start without a checked update", () => {
  assert.equal(reduceUpdate(initialUpdateState, { type: "download" }), initialUpdateState);
  const failed = apply(initialUpdateState, { type: "check" }, { type: "none" });
  assert.equal(reduceUpdate(failed, { type: "download" }), failed);
});

test("a failure is visible and reset returns to idle", () => {
  const failed = apply(initialUpdateState, { type: "check" }, { type: "fail", message: "404" });
  assert.equal(failed.phase, "error");
  assert.equal(failed.error, "404");
  assert.deepEqual(reduceUpdate(failed, { type: "reset" }), initialUpdateState);
});
