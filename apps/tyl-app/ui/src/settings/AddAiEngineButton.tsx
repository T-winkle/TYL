import { createEffect, onCleanup, onMount } from "solid-js";

interface Props {
  ref: (button: HTMLButtonElement) => void;
  label: string;
  disabled: boolean;
  onClick: () => void;
}

const CYCLE = { duration: 1440, iterations: Infinity };
const RELEASE = { duration: 170, easing: "cubic-bezier(.22, .72, .24, 1)" };
const GLINT_OPACITY = 0.82;
const BREATH = "cubic-bezier(.37, 0, .63, 1)";

export function AddAiEngineButton(props: Props) {
  let spark!: SVGPathElement;
  let glint!: SVGPathElement;
  let hovering = false;
  let loop: Animation[] = [];
  let release: Animation[] = [];

  const start = () => {
    if (!hovering || props.disabled || loop.length || release.length) return;
    loop = [
      spark.animate([
        { offset: 0, transform: "none", easing: BREATH },
        { offset: .5, transform: "rotate(-5deg) scale(1.15)", easing: BREATH },
        { offset: 1, transform: "none" },
      ], CYCLE),
      // Offset the two peaks without inserting a stationary segment in either loop.
      glint.animate([
        { offset: 0, transform: "none", opacity: GLINT_OPACITY, easing: BREATH },
        { offset: .5, transform: "scale(1.22)", opacity: 1, easing: BREATH },
        { offset: 1, transform: "none", opacity: GLINT_OPACITY },
      ], { ...CYCLE, delay: 100 }),
    ];
  };

  const stop = () => {
    hovering = false;
    if (!loop.length) return;

    // Settle from the actual pose so leaving mid-pulse never snaps the icon.
    const sparkTransform = getComputedStyle(spark).transform;
    const { transform: glintTransform, opacity } = getComputedStyle(glint);
    loop.forEach((animation) => animation.cancel());
    loop = [];
    const returning = release = [
      spark.animate([{ transform: sparkTransform }, { transform: "none" }], RELEASE),
      glint.animate([{ transform: glintTransform, opacity }, { transform: "none", opacity: GLINT_OPACITY }], RELEASE),
    ];
    // A quick re-entry waits for this short release before starting another loop.
    void Promise.all(returning.map((animation) => animation.finished)).then(() => {
      release = [];
      start();
    }, () => { /* The window or section closed before the release finished. */ });
  };

  onMount(() => window.addEventListener("blur", stop));
  createEffect(() => { if (props.disabled) stop(); });
  onCleanup(() => {
    window.removeEventListener("blur", stop);
    hovering = false;
    for (const animation of [...loop, ...release]) animation.cancel();
  });

  return (
    <div class="add-ai-engine-slot">
      <button ref={props.ref} class="add-ai-engine" type="button" disabled={props.disabled}
        aria-label={props.label} aria-haspopup="dialog"
        onPointerEnter={(event) => {
          if (event.pointerType === "touch" || props.disabled) return;
          hovering = true;
          start();
        }}
        onPointerLeave={stop} onPointerCancel={stop}
        onClick={() => { stop(); props.onClick(); }}>
        <svg viewBox="0 0 24 24" width="19" height="19" fill="none" stroke="currentColor"
          aria-hidden="true" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round">
          <path ref={spark} class="add-ai-spark" d="M10.75 5.9c1.05 4.45 2.7 6.1 7.15 7.15-4.45 1.05-6.1 2.7-7.15 7.15-1.05-4.45-2.7-6.1-7.15-7.15 4.45-1.05 6.1-2.7 7.15-7.15Z" />
          <path ref={glint} class="add-ai-glint" opacity={GLINT_OPACITY} d="M18.3 3.8v4.4M16.1 6h4.4" />
        </svg>
      </button>
      <span class="add-ai-engine-tooltip" aria-hidden="true">{props.label}</span>
    </div>
  );
}
