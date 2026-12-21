import type { AudioStatus, FinalCaption, PartialCaption } from "../types/captions";

/** Finished lines kept in memory; older ones scroll away for good. */
export const MAX_LINES = 60;

export interface CaptionState {
  lines: FinalCaption[];
  partial: PartialCaption;
  status: AudioStatus;
  /** Latest runtime error, cleared when capture starts again. */
  error: string | null;
}

export type CaptionAction =
  | { type: "status"; status: AudioStatus }
  | { type: "partial"; partial: PartialCaption }
  | { type: "final"; caption: FinalCaption }
  | { type: "error"; message: string }
  | { type: "clear" };

const EMPTY_PARTIAL: PartialCaption = { stable: "", tentative: "" };

export const initialState: CaptionState = {
  lines: [],
  partial: EMPTY_PARTIAL,
  status: { state: "idle" },
  error: null,
};

export function captionReducer(state: CaptionState, action: CaptionAction): CaptionState {
  switch (action.type) {
    case "status":
      return {
        ...state,
        status: action.status,
        error: action.status.state === "error" ? action.status.message : action.status.state === "starting" ? null : state.error,
      };
    case "partial":
      if (action.partial.stable === state.partial.stable && action.partial.tentative === state.partial.tentative) {
        return state;
      }
      return { ...state, partial: action.partial };
    case "final": {
      // Ids rise monotonically within a session; ignore replays.
      const last = state.lines[state.lines.length - 1];
      if (last && last.id === action.caption.id && last.text === action.caption.text) return state;
      // A final line replaces the provisional text it came from.
      return { ...state, lines: [...state.lines, action.caption].slice(-MAX_LINES), partial: EMPTY_PARTIAL };
    }
    case "error":
      return { ...state, error: action.message };
    case "clear":
      return { ...state, lines: [], partial: EMPTY_PARTIAL, error: state.status.state === "error" ? state.error : null };
  }
}
