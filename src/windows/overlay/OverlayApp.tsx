import { DEFAULT_ACCENT, type AccentColor } from "../../lib/accent";
import { useEffect, useLayoutEffect, useRef, useState, type PointerEvent } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { api, type AppSettings, type OverlaySnapshot, type SessionState } from "../../lib/api";
import { applyUiLocale, messagesFor, resolveUiLocale } from "../../lib/i18n";
import { overlayHudLabel, overlayIsBusy, overlayShouldRender } from "../../lib/session-copy";
import { acceptOverlayRevision, applyOverlaySnapshot } from "../../lib/overlay-snapshot";
import { overlayCancelArmed } from "../../lib/overlay-wave";
import { bindEscapeCancel } from "../../lib/escape-cancel";
import { applyTheme, watchSystemTheme } from "../../lib/theme";
import { acceptSavedSettings } from "../../lib/settings-persist";
import { OverlayWave } from "./OverlayWave";

const HIDDEN: OverlaySnapshot = {
  revision: 0,
  generation: 0,
  epoch: 0,
  visible: false,
  state: { kind: "idle" },
};

export function OverlayApp() {
  const [snapshot, setSnapshot] = useState<OverlaySnapshot>(HIDDEN);
  const [elapsed, setElapsed] = useState(0);
  const [hovered, setCancelHover] = useState(false);
  const hoverEpoch = useRef(0);
  const hoverCheckInFlight = useRef(false);
  const acceptedSettings = useRef<AppSettings | null>(null);
  const [copy, setCopy] = useState(() => messagesFor("ru"));
  const [theme, setTheme] = useState("dark");
  const [accent, setAccent] = useState<AccentColor>(DEFAULT_ACCENT);
  const state: SessionState = snapshot.state;
  const recording = state.kind === "recording" || state.kind === "startingRecording";
  const busy = overlayIsBusy(state);
  const hasCancelTicket = snapshot.generation > 0 && snapshot.epoch > 0;
  const cancelReady = overlayCancelArmed(busy && hasCancelTicket, hovered);

  function applySettings(settings: AppSettings) {
    const next = acceptSavedSettings(acceptedSettings.current, settings);
    if (next === acceptedSettings.current) return;
    acceptedSettings.current = next;
    setTheme(next.theme);
    setAccent(next.accentColor ?? DEFAULT_ACCENT);
    const locale = resolveUiLocale(next.uiLanguage ?? "auto");
    applyUiLocale(locale);
    setCopy(messagesFor(locale));
  }

  useEffect(() => {
    let cancelled = false;
    void invoke("overlay_mark_frame", { phase: "react" }).catch(() => undefined);
    const frame = window.requestAnimationFrame(() => {
      void invoke("overlay_mark_frame", { phase: "frame" }).catch(() => undefined);
    });
    void api
      .settings()
      .then((settings) => {
        if (!cancelled) applySettings(settings);
      })
      .catch(() => undefined);
    let revision = 0;
    let unlistenFn: (() => void) | undefined;
    const unlistenState = listen<OverlaySnapshot>("overlay://snapshot", (event) => {
      if (!acceptOverlayRevision(revision, event.payload.revision)) {
        return;
      }
      revision = event.payload.revision;
      setSnapshot((current) => applyOverlaySnapshot(current, event.payload));
    }).then(async (fn) => {
      if (cancelled) {
        fn();
        return;
      }
      unlistenFn = fn;
      const initial = await api.overlaySnapshot();
      if (cancelled) {
        return;
      }
      if (acceptOverlayRevision(revision, initial.revision)) {
        revision = initial.revision;
        setSnapshot(initial);
      }
    });
    const unlistenSettings = listen<AppSettings>("settings://changed", (event) => {
      if (!cancelled) applySettings(event.payload);
    });
    return () => {
      cancelled = true;
      window.cancelAnimationFrame(frame);
      unlistenFn?.();
      void unlistenState;
      void unlistenSettings.then((fn) => fn());
    };
  }, []);

  useLayoutEffect(() => {
    applyTheme(theme, accent);
    return watchSystemTheme(theme, accent);
  }, [theme, accent]);

  useEffect(() => {
    return bindEscapeCancel(() => {
      void api.cancel().catch(() => undefined);
    });
  }, []);

  const hoverContext = JSON.stringify([
    busy,
    snapshot.visible,
    snapshot.generation,
    snapshot.epoch,
  ]);
  const clockGeneration = recording ? snapshot.generation : null;
  const [previousHoverContext, setPreviousHoverContext] = useState(hoverContext);
  const [previousClockGeneration, setPreviousClockGeneration] = useState(clockGeneration);
  if (previousHoverContext !== hoverContext) {
    setPreviousHoverContext(hoverContext);
    setCancelHover(false);
  }
  if (previousClockGeneration !== clockGeneration) {
    setPreviousClockGeneration(clockGeneration);
    if (clockGeneration !== null) setElapsed(0);
  }
  useLayoutEffect(() => {
    hoverEpoch.current += 1;
    hoverCheckInFlight.current = false;
  }, [hoverContext]);

  useEffect(() => {
    if (!recording) {
      return;
    }
    const clock = window.setInterval(() => setElapsed((value) => value + 1), 1000);
    return () => window.clearInterval(clock);
  }, [recording, snapshot.generation]);

  function onPillClick() {
    if (cancelReady) {
      hoverEpoch.current += 1;
      hoverCheckInFlight.current = false;
      setCancelHover(false);
      void api.cancelOverlay(snapshot.generation, snapshot.epoch).catch(() => undefined);
    }
  }

  function checkCancelHover(event: PointerEvent<HTMLButtonElement>) {
    if (!busy || !snapshot.visible || !hasCancelTicket || hovered || hoverCheckInFlight.current) {
      return;
    }

    const epoch = hoverEpoch.current;
    hoverCheckInFlight.current = true;
    void api
      .overlayPointerMatches(event.clientX, event.clientY)
      .then((matches) => {
        if (epoch === hoverEpoch.current && busy && snapshot.visible) {
          setCancelHover(matches);
        }
      })
      .catch(() => undefined)
      .finally(() => {
        if (epoch === hoverEpoch.current) {
          hoverCheckInFlight.current = false;
        }
      });
  }

  function disarmCancelHover() {
    hoverEpoch.current += 1;
    hoverCheckInFlight.current = false;
    setCancelHover(false);
  }

  const status = overlayHudLabel(snapshot.visible, state, copy, Boolean(snapshot.limitReached));
  const showDots = busy && !cancelReady && !recording;
  const clock = recording && !cancelReady ? formatClock(elapsed) : "";
  const keepAudio =
    state.kind === "saving" ||
    state.kind === "processingAudio" ||
    state.kind === "transcribing" ||
    state.kind === "retryWaiting";
  const cancelLabel = keepAudio ? copy.overlayStopTranscription : copy.overlayCancel;
  const cancelHint = keepAudio ? copy.overlayStopTranscriptionAria : copy.overlayCancelAria;

  if (!overlayShouldRender(snapshot.visible, state)) {
    return <div className="overlay-shell overlay-shell-hidden" aria-hidden="true" />;
  }

  return (
    <div className="overlay-shell">
      <button
        type="button"
        className={`overlay-pill${cancelReady ? " overlay-pill-cancel" : ""}${busy && !cancelReady ? " overlay-pill-busy" : ""}`}
        onClick={onPillClick}
        onPointerEnter={checkCancelHover}
        onPointerMove={checkCancelHover}
        onPointerLeave={disarmCancelHover}
        aria-label={cancelReady ? cancelLabel : busy ? cancelHint : status}
      >
        {cancelReady ? (
          <span className="overlay-center overlay-cancel">{cancelLabel}</span>
        ) : (
          <>
            <span className={`overlay-dot${recording ? " overlay-dot-live" : ""}`} />
            {busy && !showDots ? <OverlayWave active={recording} /> : null}
            {showDots ? (
              <span className="overlay-center">
                {status}
                <AnimatedDots />
              </span>
            ) : (
              <div className="overlay-meta">
                <span className="overlay-status">{status}</span>
                {clock ? <span className="overlay-hint">{clock}</span> : null}
              </div>
            )}
          </>
        )}
      </button>
    </div>
  );
}

function AnimatedDots() {
  return (
    <span className="overlay-ellipsis" aria-hidden="true">
      <span>.</span>
      <span>.</span>
      <span>.</span>
    </span>
  );
}

function formatClock(seconds: number): string {
  const m = Math.floor(seconds / 60);
  const s = seconds % 60;
  return `${m}:${s.toString().padStart(2, "0")}`;
}
