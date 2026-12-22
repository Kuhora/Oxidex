import { useRef } from "react";
import type { KeyboardEvent, PointerEvent } from "react";

export function Splitter({ kind, label, controls, value, minimum, maximum, onChange }: {
  kind: "explorer" | "results" | "column"; label: string; controls: string;
  value: number; minimum: number; maximum: number; onChange: (value: number) => void;
}) {
  const vertical = kind !== "results";
  const start = useRef({ position: 0, size: 0 });
  const position = (event: PointerEvent<HTMLDivElement>) => vertical ? event.clientX : -event.clientY;
  const clamp = (size: number) => onChange(Math.max(minimum, Math.min(maximum, size)));
  function key(event: KeyboardEvent<HTMLDivElement>) {
    const amounts: Record<string, number | undefined> = vertical
      ? { ArrowLeft: -16, ArrowRight: 16 }
      : { ArrowUp: 16, ArrowDown: -16 };
    const amount = amounts[event.key];
    if (event.key === "Home" || event.key === "End") {
      event.preventDefault();
      clamp(event.key === "Home" ? minimum : maximum);
    } else if (amount !== undefined) {
      event.preventDefault();
      clamp(value + amount);
    }
  }
  function drag(event: PointerEvent<HTMLDivElement>) {
    if (event.button !== 0 || !event.isPrimary) return;
    event.preventDefault();
    event.currentTarget.focus({ preventScroll: true });
    start.current = { position: position(event), size: value };
    event.currentTarget.setPointerCapture(event.pointerId);
  }
  function move(event: PointerEvent<HTMLDivElement>) {
    if (!event.currentTarget.hasPointerCapture(event.pointerId)) return;
    clamp(start.current.size + position(event) - start.current.position);
  }
  return <div className={`splitter ${kind}-split`}
    role="separator" tabIndex={0} aria-label={label}
    aria-controls={controls} aria-orientation={vertical ? "vertical" : "horizontal"}
    aria-valuemin={minimum} aria-valuemax={maximum} aria-valuenow={Math.round(value)}
    onKeyDown={key} onPointerDown={drag} onPointerMove={move} />;
}
