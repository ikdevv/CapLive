import { useEffect } from "react";
import { useCaptions } from "../hooks/useCaptions";
import type { AudioStatus } from "../types/captions";
import { CaptionControls } from "./CaptionControls";
import { CaptionDisplay } from "./CaptionDisplay";

const STATUS_TEXT: Record<AudioStatus["state"], string> = {
  idle: "Not capturing",
  starting: "Starting…",
  listening: "Capturing system audio",
  stopping: "Stopping…",
  error: "Capture stopped",
};

export function CaptionWindow() {
  const captions = useCaptions();
  const { status, fontSize, start, stop, clear, setFontSize } = captions;
  const listening = status.state === "listening";
  const hasCaptions = captions.lines.length > 0 || captions.partial.stable !== "" || captions.partial.tentative !== "";

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (!(e.metaKey || e.ctrlKey)) return;
      if (e.key === "+" || e.key === "=") setFontSize(fontSize + 4);
      else if (e.key === "-") setFontSize(fontSize - 4);
      else if (e.key.toLowerCase() === "k") clear();
      else if (e.key === "Enter") (listening ? stop : start)();
      else return;
      e.preventDefault();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [fontSize, listening, start, stop, clear, setFontSize]);

  return (
    <main className="flex h-screen flex-col bg-neutral-950 text-white select-none">
      {/* Leaves room for the macOS window controls; dragging works anywhere on the header. */}
      <header
        data-tauri-drag-region
        className="flex shrink-0 items-center justify-between gap-3 py-2.5 pr-4 pl-20"
      >
        <h1 data-tauri-drag-region className="text-sm font-semibold tracking-wide text-neutral-300">
          Live Captions
        </h1>
        <div role="status" className="flex items-center gap-2 text-sm text-neutral-200">
          {/* Always-visible capture indicator: a shape and a label, not colour alone. */}
          <span
            aria-hidden="true"
            className={`size-2.5 rounded-full ${
              listening ? "animate-pulse bg-red-500" : status.state === "error" ? "bg-amber-400" : "border border-neutral-500"
            }`}
          />
          {STATUS_TEXT[status.state]}
        </div>
      </header>

      {captions.error && (
        <p role="alert" className="mx-4 mb-1 rounded-md bg-amber-400/15 px-3 py-2 text-sm text-amber-200 select-text">
          {captions.error}
        </p>
      )}

      <div className="flex min-h-0 flex-1 flex-col select-text">
        <CaptionDisplay lines={captions.lines} partial={captions.partial} fontSize={fontSize} listening={listening} />
      </div>

      <CaptionControls
        status={status}
        fontSize={fontSize}
        hasCaptions={hasCaptions}
        onStart={start}
        onStop={stop}
        onClear={clear}
        onFontSize={setFontSize}
      />
    </main>
  );
}
