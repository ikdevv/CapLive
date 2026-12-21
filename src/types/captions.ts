export type AudioStatus =
  | { state: "idle" }
  | { state: "starting" }
  | { state: "listening" }
  | { state: "stopping" }
  | { state: "error"; message: string };

export interface PartialCaption {
  /** Words two recognition passes agreed on. */
  stable: string;
  /** Newest words, which may still change. */
  tentative: string;
}

export interface FinalCaption {
  id: number;
  text: string;
}

export interface Settings {
  fontSize: number;
  alwaysOnTop: boolean;
  model: string;
}

export const MIN_FONT_SIZE = 16;
export const MAX_FONT_SIZE = 96;
