import { useEffect, useRef } from "react";
import type { FinalCaption, PartialCaption } from "../types/captions";

interface Props {
  lines: FinalCaption[];
  partial: PartialCaption;
  fontSize: number;
  listening: boolean;
}

/** Pixels from the bottom within which the view keeps following new text. */
const FOLLOW_THRESHOLD = 48;

export function CaptionDisplay({ lines, partial, fontSize, listening }: Props) {
  const scroller = useRef<HTMLDivElement>(null);
  const following = useRef(true);
  const hasPartial = partial.stable !== "" || partial.tentative !== "";
  const empty = lines.length === 0 && !hasPartial;

  useEffect(() => {
    const element = scroller.current;
    if (element && following.current) element.scrollTop = element.scrollHeight;
  }, [lines, partial]);

  return (
    <div
      ref={scroller}
      onScroll={(e) => {
        const el = e.currentTarget;
        following.current = el.scrollHeight - el.scrollTop - el.clientHeight < FOLLOW_THRESHOLD;
      }}
      // Focusable so keyboard users can scroll back through earlier captions.
      tabIndex={0}
      role="log"
      aria-label="Captions"
      // Only finished lines are announced; provisional text would be read repeatedly.
      aria-live="polite"
      aria-relevant="additions"
      className="min-h-0 flex-1 overflow-y-auto px-5 py-3 leading-snug outline-none focus-visible:ring-2 focus-visible:ring-sky-400 focus-visible:ring-inset"
      style={{ fontSize }}
    >
      {empty && (
        <p className="text-[0.55em] text-neutral-400">
          {listening ? "Listening for speech…" : "Press Start to caption the sound playing on this Mac."}
        </p>
      )}
      {lines.map((line) => (
        <p key={line.id} className="mb-[0.35em] font-medium text-white">
          {line.text}
        </p>
      ))}
      {hasPartial && (
        // Hidden from assistive tech until it becomes a finished line.
        <p aria-hidden="true" className="mb-[0.35em]">
          <span className="text-neutral-200">{partial.stable}</span>
          {partial.stable && partial.tentative ? " " : ""}
          <span className="text-neutral-400">{partial.tentative}</span>
        </p>
      )}
    </div>
  );
}
