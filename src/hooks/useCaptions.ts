import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { useCallback, useEffect, useReducer, useState } from "react";
import {
  MAX_FONT_SIZE,
  MIN_FONT_SIZE,
  type AudioStatus,
  type FinalCaption,
  type PartialCaption,
  type Settings,
} from "../types/captions";
import { captionReducer, initialState } from "./captionState";

const DEFAULT_FONT_SIZE = 32;
const message = (error: unknown) => (error instanceof Error ? error.message : String(error));

export function useCaptions() {
  const [state, dispatch] = useReducer(captionReducer, initialState);
  const [fontSize, setFontSizeState] = useState(DEFAULT_FONT_SIZE);

  useEffect(() => {
    // Listeners resolve asynchronously; if we unmount first, release them at once.
    let disposed = false;
    const unlisteners: UnlistenFn[] = [];
    const subscribe = <T,>(event: string, handler: (payload: T) => void) =>
      listen<T>(event, (e) => handler(e.payload)).then((unlisten) => {
        if (disposed) unlisten();
        else unlisteners.push(unlisten);
      });

    // Subscribe before reading the current state so no update is missed.
    Promise.all([
      subscribe<AudioStatus>("audio-status-changed", (status) => dispatch({ type: "status", status })),
      subscribe<PartialCaption>("caption-partial", (partial) => dispatch({ type: "partial", partial })),
      subscribe<FinalCaption>("caption-final", (caption) => dispatch({ type: "final", caption })),
      subscribe<{ message: string }>("transcription-error", (e) => dispatch({ type: "error", message: e.message })),
    ])
      .then(() => Promise.all([invoke<AudioStatus>("get_status"), invoke<Settings>("get_settings")]))
      .then(([status, settings]) => {
        if (disposed) return;
        dispatch({ type: "status", status });
        setFontSizeState(settings.fontSize);
      })
      .catch((e) => dispatch({ type: "error", message: `Cannot reach the Live Captions backend: ${message(e)}` }));

    return () => {
      disposed = true;
      unlisteners.forEach((unlisten) => unlisten());
    };
  }, []);

  const start = useCallback(() => {
    // Failures also arrive as status/error events; this only guards the call itself.
    invoke("start_capture").catch(() => {});
  }, []);
  const stop = useCallback(() => {
    invoke("stop_capture").catch(() => {});
  }, []);
  const clear = useCallback(() => {
    dispatch({ type: "clear" });
    invoke("clear_captions").catch(() => {});
  }, []);
  const setFontSize = useCallback((size: number) => {
    const next = Math.min(MAX_FONT_SIZE, Math.max(MIN_FONT_SIZE, Math.round(size)));
    setFontSizeState(next);
    invoke("update_settings", { patch: { fontSize: next } }).catch(() => {});
  }, []);

  return { ...state, fontSize, start, stop, clear, setFontSize };
}
