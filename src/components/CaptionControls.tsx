import { MAX_FONT_SIZE, MIN_FONT_SIZE, type AudioStatus } from "../types/captions";

interface Props {
  status: AudioStatus;
  fontSize: number;
  hasCaptions: boolean;
  onStart: () => void;
  onStop: () => void;
  onClear: () => void;
  onFontSize: (size: number) => void;
}

const button =
  "rounded-md px-3 py-1.5 text-sm font-medium transition-colors focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-sky-400 disabled:opacity-40";

export function CaptionControls({ status, fontSize, hasCaptions, onStart, onStop, onClear, onFontSize }: Props) {
  const running = status.state === "listening";
  const busy = status.state === "starting" || status.state === "stopping";

  return (
    <footer className="flex flex-wrap items-center gap-x-4 gap-y-2 border-t border-white/10 px-4 py-2.5">
      <button
        type="button"
        onClick={running ? onStop : onStart}
        disabled={busy}
        className={`${button} min-w-20 ${running ? "bg-red-500 text-white hover:bg-red-400" : "bg-sky-500 text-black hover:bg-sky-400"}`}
        title={running ? "Stop captions (⌘↩)" : "Start captions (⌘↩)"}
      >
        {running ? "Stop" : "Start"}
      </button>

      <div role="group" aria-label="Font size" className="flex items-center gap-1">
        <button
          type="button"
          className={`${button} bg-white/10 hover:bg-white/20`}
          onClick={() => onFontSize(fontSize - 4)}
          disabled={fontSize <= MIN_FONT_SIZE}
          aria-label="Decrease font size"
          title="Smaller text (⌘−)"
        >
          A−
        </button>
        <span className="w-10 text-center text-sm tabular-nums text-neutral-300" aria-live="polite">
          {fontSize}
        </span>
        <button
          type="button"
          className={`${button} bg-white/10 hover:bg-white/20`}
          onClick={() => onFontSize(fontSize + 4)}
          disabled={fontSize >= MAX_FONT_SIZE}
          aria-label="Increase font size"
          title="Larger text (⌘+)"
        >
          A+
        </button>
      </div>

      <button
        type="button"
        onClick={onClear}
        disabled={!hasCaptions}
        className={`${button} ml-auto bg-white/10 hover:bg-white/20`}
        title="Clear captions (⌘K)"
      >
        Clear
      </button>
    </footer>
  );
}
