/** Pure state machine for the user-initiated updater flow. */

export type UpdatePhase =
  | "idle"
  | "checking"
  | "available"
  | "downloading"
  | "installed"
  | "up-to-date"
  | "error";

export interface AvailableUpdate {
  version: string;
  currentVersion: string;
  notes: string | null;
  date: string | null;
}

export interface UpdateState {
  phase: UpdatePhase;
  update: AvailableUpdate | null;
  downloaded: number;
  total: number | null;
  error: string | null;
}

export type UpdateEvent =
  | { type: "check" }
  | { type: "available"; update: AvailableUpdate }
  | { type: "none" }
  | { type: "download" }
  | { type: "progress"; chunk: number; total: number | null }
  | { type: "finished" }
  | { type: "fail"; message: string }
  | { type: "reset" };

export const initialUpdateState: UpdateState = {
  phase: "idle",
  update: null,
  downloaded: 0,
  total: null,
  error: null,
};

export function reduceUpdate(state: UpdateState, event: UpdateEvent): UpdateState {
  switch (event.type) {
    case "reset":
      return initialUpdateState;
    case "check":
      if (state.phase === "checking" || state.phase === "downloading") return state;
      return { ...initialUpdateState, phase: "checking" };
    case "available":
      if (state.phase !== "checking") return state;
      return { ...state, phase: "available", update: event.update, error: null };
    case "none":
      if (state.phase !== "checking") return state;
      return { ...state, phase: "up-to-date", update: null, error: null };
    case "download":
      // Installing is deliberately impossible without a checked update.
      if (state.phase !== "available" || state.update === null) return state;
      return { ...state, phase: "downloading", downloaded: 0, total: null, error: null };
    case "progress":
      if (state.phase !== "downloading") return state;
      return {
        ...state,
        downloaded: state.downloaded + event.chunk,
        total: event.total ?? state.total,
      };
    case "finished":
      if (state.phase !== "downloading") return state;
      return { ...state, phase: "installed", error: null };
    case "fail":
      return { ...state, phase: "error", error: event.message };
  }
}
