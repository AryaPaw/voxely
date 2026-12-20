import { useState, type ReactElement } from "react";
import { TooltipProvider } from "../../../components/ui/tooltip";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { AppSettings, DspPreset, DspPreview } from "../../../lib/api";
import { api } from "../../../lib/api";
import { replacementPattern } from "../../../lib/replacement-pattern";
import { localizedError, messagesFor } from "../../../lib/i18n";
import { FilterSettings } from "./FilterSettings";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(async (cmd: string) => {
    if (cmd === "preview_dsp") {
      return {
        originalPath: "a.wav",
        processedPath: "b.wav",
        peak: 0.5,
        rms: 0.1,
        clipCount: 0,
        nonce: 1,
      };
    }
    return [];
  }),
  convertFileSrc: (path: string) => path,
}));

const filterSampleHandlers: Array<(event: { payload: boolean }) => void> = [];

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async (event: string, handler: (event: { payload: boolean }) => void) => {
    if (event === "filter://sample") {
      filterSampleHandlers.push(handler);
    }
    return () => undefined;
  }),
}));

afterEach(() => {
  cleanup();
  filterSampleHandlers.length = 0;
  vi.restoreAllMocks();
});

function chooseReplacementMode(label: string) {
  const prototype = HTMLElement.prototype;
  const original = Object.getOwnPropertyDescriptor(prototype, "scrollIntoView");
  Object.defineProperty(prototype, "scrollIntoView", { configurable: true, value: vi.fn() });
  try {
    fireEvent.keyDown(screen.getByRole("combobox", { name: "Search mode for rule 1" }), {
      key: "ArrowDown",
    });
    fireEvent.click(screen.getByRole("option", { name: label }));
  } finally {
    if (original) Object.defineProperty(prototype, "scrollIntoView", original);
    else Reflect.deleteProperty(prototype, "scrollIntoView");
  }
}

function preset(): DspPreset {
  return {
    id: "stt-fast",
    name: "Fast",
    order: [
      { id: "highpass", kind: "highPass", enabled: true },
      { id: "gain", kind: "gain", enabled: true },
      { id: "limiter", kind: "limiter", enabled: true },
    ],
    highPass: { cutoffHz: 80, sampleRate: 48000 },
    gain: { db: 1.5 },
    compressor: {
      thresholdDb: -18,
      ratio: 3,
      attackMs: 6,
      releaseMs: 120,
      makeupDb: 3,
      sampleRate: 48000,
    },
    expander: {
      thresholdDb: -45,
      ratio: 2,
      attackMs: 8,
      releaseMs: 80,
      makeupDb: 0,
      sampleRate: 48000,
    },
    gate: {
      openThresholdDb: -48,
      closeThresholdDb: -52,
      holdMs: 250,
      releaseMs: 200,
      sampleRate: 48000,
    },
    limiter: { thresholdDb: -1, releaseMs: 40, sampleRate: 48000 },
    rnnoiseMix: 1,
  };
}

function settings(): AppSettings {
  return {
    hotkey: "Ctrl+Shift+Space",
    startWithWindows: false,
    closeToTray: true,
    notifications: true,
    inputDevice: "default",
    keepOriginalRecordings: true,
    theme: "dark",
    language: "ru",
    model: "openai/gpt-transcribe",
    customModel: null,
    insertionMode: "unicode",
    retention: "3d",
    storageLimit: "1gb",
    debugLogging: false,
    retry: {
      automaticRetries: true,
      additionalRetries: 2,
      connectTimeoutMs: 8000,
      requestTimeoutMs: 20000,
      initialRetryDelayMs: 500,
      maxRetryDelayMs: 8000,
      totalOperationTimeoutMs: 720000,
    },
    textReplacements: {
      enabled: false,
      groups: [
        { id: "custom", name: "My rules", enabled: true, presetId: null, rules: [] },
        { id: "system-russian-formal", name: "", enabled: false, presetId: "russian-formal" },
      ],
    },
    activePresetId: "stt-fast",
    presets: [preset()],
    firstRunComplete: true,
  };
}

function renderAudio(ui: ReactElement) {
  const result = render(<TooltipProvider>{ui}</TooltipProvider>);
  fireEvent.mouseDown(screen.getByRole("tab", { name: "Audio" }), { button: 0 });
  return result;
}

function ReplacementHarness({
  initial = settings(),
  onChange,
  restoreInitial = false,
}: {
  initial?: AppSettings;
  onChange?: (patch: Partial<AppSettings>) => void;
  restoreInitial?: boolean;
}) {
  const [value, setValue] = useState(initial);
  return (
    <TooltipProvider>
      <FilterSettings
        settings={restoreInitial ? initial : value}
        copy={messagesFor("en")}
        onChange={(patch) => {
          onChange?.(patch);
          setValue((previous) => ({ ...previous, ...structuredClone(patch) }));
        }}
      />
    </TooltipProvider>
  );
}

describe("FilterSettings", () => {
  it("enables silence compression by default, adjusts retained pause and disables the control", () => {
    const changed = vi.fn();
    renderAudio(<ReplacementHarness onChange={changed} />);
    const enabled = screen.getByRole("switch", { name: "Shorten silence" });
    expect(enabled).toHaveAttribute("aria-checked", "true");
    let slider = screen.getByRole("slider", { name: "Retain pauses: 2 s" });
    expect(slider).toHaveAttribute("aria-valuenow", "2000");
    slider.focus();
    fireEvent.keyDown(slider, { key: "ArrowRight" });
    expect(changed).toHaveBeenLastCalledWith({
      silenceCompression: { enabled: true, maxPauseMs: 2500 },
    });
    fireEvent.click(enabled);
    expect(changed).toHaveBeenLastCalledWith({
      silenceCompression: { enabled: false, maxPauseMs: 2500 },
    });
    slider = screen.getByRole("slider", { name: "Retain pauses: 2.5 s" });
    expect(slider.closest('[data-slot="slider"]')).toHaveAttribute("data-disabled");
    fireEvent.click(enabled);
    expect(changed).toHaveBeenLastCalledWith({
      silenceCompression: { enabled: true, maxPauseMs: 2500 },
    });
  });

  it("renders a saved disabled option and Russian labels", () => {
    const initial = settings();
    initial.silenceCompression = { enabled: false, maxPauseMs: 1500 };
    renderAudio(<FilterSettings settings={initial} copy={messagesFor("en")} onChange={vi.fn()} />);
    expect(screen.getByRole("switch", { name: "Shorten silence" })).toHaveAttribute(
      "aria-checked",
      "false",
    );
    expect(screen.getByRole("slider", { name: "Retain pauses: 1.5 s" })).toHaveAttribute(
      "aria-valuenow",
      "1500",
    );
    cleanup();
    initial.uiLanguage = "ru";
    render(
      <TooltipProvider>
        <FilterSettings settings={initial} copy={messagesFor("ru")} onChange={vi.fn()} />
      </TooltipProvider>,
    );
    fireEvent.mouseDown(screen.getByRole("tab", { name: messagesFor("ru").audioFiltersTitle }), {
      button: 0,
    });
    expect(
      screen.getByRole("switch", { name: messagesFor("ru").silenceCompressionTitle }),
    ).toBeInTheDocument();
    expect(screen.getByText(messagesFor("ru").silenceCompressionHint)).toBeInTheDocument();
    expect(screen.getByRole("slider", { name: "Оставлять паузу: 1,5 с" })).toHaveAttribute(
      "aria-valuenow",
      "1500",
    );
  });
  it("keeps sample controls usable after start failure", async () => {
    const copy = messagesFor("en");
    let resolvePreview!: (preview: DspPreview) => void;
    const start = vi
      .spyOn(api, "startFilterSample")
      .mockRejectedValue({ code: "AudioCaptureFailed" });
    const preview = vi
      .spyOn(api, "previewDsp")
      .mockImplementation(() => new Promise((resolve) => (resolvePreview = resolve)));
    renderAudio(<FilterSettings settings={settings()} copy={copy} onChange={vi.fn()} />);
    fireEvent.click(screen.getByRole("button", { name: copy.recordSample }));
    await waitFor(() => expect(start).toHaveBeenCalledOnce());
    expect(await screen.findByRole("alert")).toHaveTextContent(
      localizedError("AudioCaptureFailed", copy),
    );
    await waitFor(() => expect(preview).toHaveBeenCalledOnce());
    resolvePreview({
      originalPath: "original.wav",
      processedPath: "processed.wav",
      peak: 0.2,
      rms: 0.1,
      clipCount: 0,
      nonce: 1,
    });
    expect(await screen.findByRole("button", { name: copy.playOriginal })).toBeInTheDocument();
    expect(screen.getByRole("alert")).toHaveTextContent(localizedError("AudioCaptureFailed", copy));
    expect(screen.getByRole("button", { name: copy.recordSample })).toBeEnabled();
    expect(screen.queryByText(copy.recordingSample)).not.toBeInTheDocument();
  });

  it("reports stop failure and releases the busy button so stop can be retried", async () => {
    vi.spyOn(api, "startFilterSample").mockResolvedValue(undefined);
    const stop = vi.spyOn(api, "stopFilterSample").mockRejectedValue({ code: "StorageFailed" });
    vi.spyOn(api, "meter").mockResolvedValue({ peak: 0.1, rms: 0.05, levels: [] });
    const copy = messagesFor("en");
    renderAudio(<FilterSettings settings={settings()} copy={copy} onChange={vi.fn()} />);
    const sampleButton = screen.getByRole("button", { name: copy.recordSample });
    fireEvent.click(sampleButton);
    await waitFor(() => {
      expect(sampleButton).toHaveAccessibleName(copy.stopSample);
      expect(sampleButton).toBeEnabled();
    });
    fireEvent.click(sampleButton);
    expect(await screen.findByRole("alert")).toHaveTextContent(
      localizedError("StorageFailed", copy),
    );
    expect(sampleButton).toHaveAccessibleName(copy.stopSample);
    expect(sampleButton).toBeEnabled();
    expect(stop).toHaveBeenCalledOnce();
    fireEvent.click(sampleButton);
    await waitFor(() => expect(stop).toHaveBeenCalledTimes(2));
    await waitFor(() => expect(sampleButton).toBeEnabled());
  });

  it("shows a normal empty state when there is no preview sample", async () => {
    const preview = vi.spyOn(api, "previewDsp").mockResolvedValue(null);
    const copy = messagesFor("en");
    renderAudio(<FilterSettings settings={settings()} copy={copy} onChange={vi.fn()} />);
    await waitFor(() => expect(preview).toHaveBeenCalled());
    expect(screen.getByText(copy.noFilterSample)).toBeInTheDocument();
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: copy.playOriginal })).not.toBeInTheDocument();
  });

  it("retains real serialized preview storage failures", async () => {
    vi.spyOn(api, "previewDsp").mockRejectedValue({
      code: "StorageFailed",
      detail: "permission denied",
    });
    const copy = messagesFor("en");
    renderAudio(<FilterSettings settings={settings()} copy={copy} onChange={vi.fn()} />);
    expect(await screen.findByRole("alert")).toHaveTextContent(copy.errStorage);
  });

  it("handles rejected playback and resets both players when stopped", async () => {
    const play = vi
      .spyOn(HTMLAudioElement.prototype, "play")
      .mockRejectedValue(new Error("blocked"));
    const pause = vi.spyOn(HTMLAudioElement.prototype, "pause").mockImplementation(() => undefined);
    const copy = messagesFor("en");
    const { container } = renderAudio(
      <FilterSettings settings={settings()} copy={copy} onChange={vi.fn()} />,
    );
    fireEvent.click(await screen.findByRole("button", { name: copy.playOriginal }));
    expect(await screen.findByText(copy.playbackFailed)).toBeInTheDocument();
    expect(play).toHaveBeenCalledOnce();
    const clips = container.querySelectorAll("audio");
    clips.forEach((clip) => {
      clip.currentTime = 4;
    });
    fireEvent.click(screen.getByRole("button", { name: copy.stopListen }));
    clips.forEach((clip) => expect(clip.currentTime).toBe(0));
    expect(pause).toHaveBeenCalled();
  });

  it("shows factory preset labels in the active UI language", () => {
    const russianStored = settings();
    russianStored.presets = [
      { ...preset(), id: "stt-fast", name: "Быстрая диктовка" },
      { ...preset(), id: "stt-optimized", name: "Качество (медленнее)" },
    ];
    renderAudio(
      <FilterSettings
        settings={russianStored}
        copy={messagesFor("en")}
        onChange={() => undefined}
      />,
    );
    expect(screen.getByRole("combobox", { name: "Active preset" })).toHaveTextContent(
      "Fast dictation",
    );
    expect(screen.queryByText("Быстрая диктовка")).not.toBeInTheDocument();
    expect(screen.queryByText("Качество (медленнее)")).not.toBeInTheDocument();
    expect(screen.queryByText(/OBS/)).not.toBeInTheDocument();
  });

  it("edits the stored preset instead of micTune sliders", async () => {
    const onChange = vi.fn();
    renderAudio(
      <FilterSettings settings={settings()} copy={messagesFor("en")} onChange={onChange} />,
    );
    expect(screen.getByRole("slider", { name: /Gain 1.5 dB/ })).toBeInTheDocument();
    expect(screen.getByRole("switch", { name: "Noise reduction" })).toHaveAttribute(
      "aria-checked",
      "false",
    );
    fireEvent.click(screen.getByRole("switch", { name: "Noise reduction" }));
    fireEvent.click(screen.getByRole("switch", { name: "Compressor" }));
    fireEvent.click(screen.getByRole("switch", { name: "Expander" }));
    fireEvent.click(screen.getByRole("switch", { name: "Gate" }));
    fireEvent.click(screen.getByRole("switch", { name: "Limiter" }));
    expect(onChange).toHaveBeenCalled();
    await waitFor(
      () => {
        expect(screen.getByRole("button", { name: "Original" })).toBeInTheDocument();
      },
      { timeout: 1500 },
    );
    fireEvent.click(screen.getByRole("button", { name: "Original" }));
    fireEvent.click(screen.getByRole("button", { name: "After filters" }));
    const clips = document.querySelectorAll("audio");
    expect(clips).toHaveLength(2);
    expect(clips[0]).toHaveAttribute("src", "a.wav?n=1");
    expect(clips[1]).toHaveAttribute("src", "b.wav?n=1");
  });

  it("follows filter sample events from the backend", async () => {
    renderAudio(
      <FilterSettings settings={settings()} copy={messagesFor("en")} onChange={() => undefined} />,
    );
    await waitFor(() => {
      expect(filterSampleHandlers.length).toBeGreaterThan(0);
    });
    filterSampleHandlers[0]({ payload: true });
    expect(await screen.findByRole("button", { name: "Stop" })).toBeInTheDocument();
  });
});

describe("compact replacement editor", () => {
  it("deletes a renamed empty group with blank draft rules immediately", () => {
    const changed = vi.fn();
    render(<ReplacementHarness onChange={changed} />);
    fireEvent.click(screen.getAllByRole("button", { name: "Create group" })[0]);
    const names = screen.getAllByRole("textbox", { name: "Group name" });
    fireEvent.change(names[1], { target: { value: "Terms" } });
    fireEvent.blur(names[1]);
    expect(screen.getByRole("region", { name: "Terms" })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("switch", { name: "Enable group Terms" }));
    expect(screen.getByRole("switch", { name: "Enable group Terms" })).toHaveAttribute(
      "aria-checked",
      "false",
    );
    const terms = screen.getByRole("region", { name: "Terms" });
    fireEvent.click(within(terms).getByRole("button", { name: "Add rule" }));
    fireEvent.change(within(terms).getByRole("textbox", { name: "Find 1" }), {
      target: { value: "  " },
    });
    fireEvent.click(within(terms).getByRole("button", { name: "Delete group" }));
    expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
    expect(terms).not.toBeInTheDocument();
    expect(changed.mock.lastCall![0].textReplacements.groups).toHaveLength(2);
  });

  it.each(["Mi Home", "\uFEFF"])(
    "protects variant-only data (%j) in a collapsed group",
    (variant) => {
      const initial = settings();
      initial.textReplacements.groups[0].rules = [
        { from: "", alternatives: [variant], to: "", caseSensitive: false },
      ];
      const changed = vi.fn();
      render(<ReplacementHarness initial={initial} onChange={changed} />);
      const group = screen.getByRole("region", { name: "My rules" });
      fireEvent.click(
        within(group).getByRole("button", { name: messagesFor("en").replacementHideRules }),
      );
      fireEvent.click(within(group).getByRole("button", { name: "Delete group" }));
      const dialog = screen.getByRole("alertdialog", { name: "Delete group “My rules”?" });
      expect(changed).not.toHaveBeenCalled();
      fireEvent.click(within(dialog).getByRole("button", { name: "Delete" }));
      expect(group).not.toBeInTheDocument();
      expect(changed.mock.lastCall![0].textReplacements.groups).toEqual([
        initial.textReplacements.groups[1],
      ]);
    },
  );

  it.each(["commit", "cancel"] as const)(
    "reorders groups with keyboard and %s without partial saves",
    async (action) => {
      const initial = settings();
      const changed = vi.fn();
      const originalRect = HTMLElement.prototype.getBoundingClientRect;
      vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (
        this: HTMLElement,
      ) {
        if (this.tagName !== "SECTION" || !this.getAttribute("aria-label"))
          return originalRect.call(this);
        const index = Array.from(this.parentElement!.children).indexOf(this);
        return new DOMRect(0, 100 + index * 100, 600, 80);
      });
      render(<ReplacementHarness initial={initial} onChange={changed} />);
      const handle = screen.getByRole("button", { name: "Move group My rules" });
      handle.focus();
      fireEvent.keyDown(handle, { key: " ", code: "Space" });
      await waitFor(() => expect(handle).toHaveAttribute("aria-pressed", "true"));
      await act(async () => {
        await new Promise((resolve) => setTimeout(resolve, 0));
      });
      fireEvent.keyDown(document, { key: "ArrowDown", code: "ArrowDown" });
      await screen.findByText("Group position 2.");
      expect(changed).not.toHaveBeenCalled();
      fireEvent.keyDown(
        document,
        action === "commit" ? { key: " ", code: "Space" } : { key: "Escape", code: "Escape" },
      );
      await waitFor(() => expect(handle).not.toHaveAttribute("aria-pressed", "true"));
      if (action === "commit") {
        expect(changed).toHaveBeenCalledOnce();
        expect(
          changed.mock.lastCall![0].textReplacements.groups.map(
            (group: { id: string }) => group.id,
          ),
        ).toEqual(["system-russian-formal", "custom"]);
      } else expect(changed).not.toHaveBeenCalled();
    },
  );

  it("adds a rule from beneath the list and respects the shared limit", () => {
    const initial = settings();
    initial.textReplacements.groups[0].rules! = Array.from({ length: 99 }, (_, i) => ({
      from: `word${i}`,
      to: "replacement",
      caseSensitive: false,
    }));
    render(<ReplacementHarness initial={initial} />);
    const addButtons = () => screen.getAllByText("Add rule", { selector: "button" });
    const buttons = addButtons();
    expect(buttons).toHaveLength(2);
    expect(
      screen.getByRole("list").compareDocumentPosition(buttons[1]) &
        Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();
    fireEvent.click(buttons[1]);
    const list = screen.getByRole("list");
    expect(list.children).toHaveLength(100);
    const field = screen.getByLabelText("Find 100");
    expect(list.children[99]).toContainElement(field);
    expect(field).toHaveValue("");
    const disabled = addButtons();
    expect(disabled).toHaveLength(2);
    for (const button of disabled) expect(button).toBeDisabled();
  });
  it("confirms variant deletion and keeps the other variant's field", async () => {
    const initial = settings();
    initial.textReplacements.groups[0].rules = [
      { from: "Versel", alternatives: ["Versal"], to: "Vercel", caseSensitive: false },
    ];
    const onChange = vi.fn();
    const view = render(<ReplacementHarness initial={initial} onChange={onChange} />);
    fireEvent.click(screen.getByRole("button", { name: "Add search variant" }));
    fireEvent.change(screen.getByRole("textbox", { name: "Search variant 3, rule 1" }), {
      target: { value: "Versell" },
    });
    const saved = onChange.mock.lastCall![0] as AppSettings;
    expect(saved.textReplacements.groups[0].rules).toEqual([
      { from: "Versel", alternatives: ["Versal", "Versell"], to: "Vercel", caseSensitive: false },
    ]);
    view.unmount();
    render(<ReplacementHarness initial={saved} onChange={onChange} />);
    const survivor = screen.getByRole("textbox", { name: "Search variant 3, rule 1" });
    const remove = screen.getByRole("button", { name: "Remove search variant 2, rule 1" });
    onChange.mockClear();
    fireEvent.click(remove);
    const dialog = screen.getByRole("alertdialog", { name: "Delete search variant?" });
    expect(dialog).toHaveTextContent("Versal");
    expect(onChange).not.toHaveBeenCalled();
    fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(remove).toHaveFocus());
    expect(onChange).not.toHaveBeenCalled();
    expect(screen.getByRole("textbox", { name: "Search variant 2, rule 1" })).toHaveValue("Versal");
    fireEvent.click(remove);
    fireEvent.click(
      within(screen.getByRole("alertdialog")).getByRole("button", { name: "Delete" }),
    );
    expect(screen.getByRole("textbox", { name: "Search variant 2, rule 1" })).toBe(survivor);
    expect(survivor).toHaveValue("Versell");
    await waitFor(() => expect(screen.getByRole("textbox", { name: "Find 1" })).toHaveFocus());
    expect(onChange.mock.lastCall![0].textReplacements.groups[0].rules).toEqual([
      { from: "Versel", alternatives: ["Versell"], to: "Vercel", caseSensitive: false },
    ]);
  });

  it("removes whitespace-only variants and rules without opening a dialog", () => {
    const initial = settings();
    initial.textReplacements.groups[0].rules = [
      { from: " ", alternatives: ["  "], to: " ", caseSensitive: false },
    ];
    const changed = vi.fn();
    render(<ReplacementHarness initial={initial} onChange={changed} />);
    const primary = screen.getByRole("textbox", { name: "Find 1" });
    fireEvent.click(screen.getByRole("button", { name: "Remove search variant 2, rule 1" }));
    expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
    expect(screen.queryByRole("textbox", { name: "Search variant 2, rule 1" })).toBeNull();
    expect(primary).toHaveFocus();
    fireEvent.click(screen.getByRole("button", { name: "Remove rule 1" }));
    expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
    expect(primary).not.toBeInTheDocument();
    expect(changed.mock.lastCall![0].textReplacements.groups[0].rules).toEqual([]);
  });

  it("builds an escaped longest-first pattern without interpreting literal punctuation", () => {
    expect(replacementPattern(["Foo", "Foo bar", "Foo"])).toBe("\\b(?:Foo bar|Foo)\\b");
    expect(replacementPattern(["C++", ".NET"])).toBe(
      "\\b{start-half}(?:\\.NET|C\\+\\+)\\b{end-half}",
    );
    expect(replacementPattern(["a|b", ""])).toBe("\\ba\\|b\\b");
    expect(replacementPattern(["м²"])).toBe("\\b{start-half}м²\\b{end-half}");
  });

  it("opens a generated draft and converts its edited variants back into actual text searches", async () => {
    const initial = settings();
    const literal = { from: "GPU UI", alternatives: ["GPU AI"], to: "GPUI", caseSensitive: false };
    initial.textReplacements.groups[0].rules = [literal];
    vi.spyOn(api, "inspectTextReplacementRegex").mockImplementation(async (pattern) => ({
      status: "valid",
      matches: [],
      variants: pattern.includes("GPU UX") ? ["GPU UI", "GPU AI", "GPU UX"] : ["GPU UI", "GPU AI"],
    }));
    const changed = vi.fn();
    render(<ReplacementHarness initial={initial} onChange={changed} />);
    chooseReplacementMode("Regular expression");
    expect(screen.getByRole("textbox", { name: "Search pattern" })).toHaveValue(
      "\\b(?:GPU UI|GPU AI)\\b",
    );
    fireEvent.click(await screen.findByRole("button", { name: "Edit variants" }));
    const rows = screen.getByRole("textbox", { name: "Matching variants" });
    expect(rows).toHaveValue("GPU UI\nGPU AI");
    fireEvent.change(rows, { target: { value: "GPU UI\nGPU AI\nGPU UX" } });
    fireEvent.click(screen.getByRole("button", { name: "Build pattern" }));
    expect(changed).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Save pattern" }));
    await screen.findByRole("textbox", { name: "Regex for rule 1" });
    expect(changed.mock.lastCall![0].textReplacements.groups[0].rules[0].regex).toBe(
      "\\b(?:GPU UI|GPU AI|GPU UX)\\b",
    );
    fireEvent.click(await screen.findByRole("button", { name: "Edit variants" }));
    fireEvent.click(screen.getByRole("button", { name: "Save as text" }));
    expect(changed.mock.lastCall![0].textReplacements.groups[0].rules).toEqual([
      { ...literal, alternatives: ["GPU AI", "GPU UX"], regex: null },
    ]);
    expect(screen.getByRole("textbox", { name: "Search variant 3, rule 1" })).toHaveValue("GPU UX");
  });

  it("warns about a leading separator space and never converts a partial preview", async () => {
    const initial = settings();
    initial.textReplacements.groups[0].rules = [
      {
        from: "shadcn ui",
        to: "shadcn/ui",
        caseSensitive: false,
        regex: "\\b(?:shadcn ui| Shad CN UI)\\b",
      },
    ];
    vi.spyOn(api, "inspectTextReplacementRegex").mockResolvedValue({
      status: "valid",
      matches: ["shadcn ui"],
    });
    render(<ReplacementHarness initial={initial} onChange={vi.fn()} />);
    expect(screen.getByText(/A space after/)).toBeVisible();
    await screen.findByText(/Only simple whole-word patterns/);
    expect(screen.queryByRole("button", { name: "Edit variants" })).toBeNull();
  });

  it("keeps an invalid regex draft and restores the original text searches after using a pattern", async () => {
    const initial = settings();
    const literal = {
      from: "Фигма",
      to: "Figma",
      caseSensitive: false,
      alternatives: ["Фигму", "Фигме"],
    };
    initial.textReplacements.groups[0].rules = [literal];
    const checked = vi
      .spyOn(api, "inspectTextReplacementRegex")
      .mockImplementation(async (pattern) =>
        pattern === "["
          ? { status: "invalid", reason: "invalidSyntaxOrComplexity" }
          : { status: "valid", matches: [] },
      );
    const changed = vi.fn();
    render(<ReplacementHarness initial={initial} onChange={changed} />);
    chooseReplacementMode("Regular expression");
    const draft = screen.getByRole("textbox", { name: "Search pattern" });
    expect(screen.getByRole("button", { name: "Move rule 1" })).toBeDisabled();
    fireEvent.change(draft, { target: { value: "[" } });
    fireEvent.click(screen.getByRole("button", { name: "Save pattern" }));
    await screen.findByRole("alert");
    expect(draft).toHaveValue("[");
    expect(changed).not.toHaveBeenCalled();

    const pattern = String.raw`\bфигм[ауе]\b`;
    fireEvent.change(draft, { target: { value: pattern } });
    expect(draft.parentElement?.querySelector('[aria-hidden="true"]')).toHaveTextContent(pattern);
    fireEvent.keyDown(draft, { key: "Enter" });
    const saved = await screen.findByRole("textbox", { name: "Regex for rule 1" });
    expect(saved).toHaveValue(pattern);
    expect(checked).toHaveBeenCalledWith(pattern, false, []);
    expect(changed.mock.lastCall![0].textReplacements.groups[0].rules).toEqual([
      { ...literal, regex: pattern },
    ]);
    expect(screen.queryByRole("textbox", { name: "Search variant 2, rule 1" })).toBeNull();
    expect(saved).toHaveFocus();

    fireEvent.click(screen.getByRole("button", { name: "Restore text search" }));
    const confirmation = screen.getByRole("alertdialog", { name: "Remove the saved pattern?" });
    fireEvent.click(within(confirmation).getByRole("button", { name: "Delete" }));
    expect(screen.getByRole("textbox", { name: "Find 1" })).toHaveValue("Фигма");
    expect(screen.getByRole("textbox", { name: "Search variant 3, rule 1" })).toHaveValue("Фигме");
    expect(changed.mock.lastCall![0].textReplacements.groups[0].rules).toEqual([
      { ...literal, regex: null },
    ]);
  });

  it("keeps wrapped rule fields single-line in persisted settings", () => {
    const initial = settings();
    initial.textReplacements.groups[0].rules = [
      { from: "Foo", alternatives: [""], to: "Bar", caseSensitive: false },
    ];
    const changed = vi.fn();
    render(<ReplacementHarness initial={initial} onChange={changed} />);
    const fields = ["Find 1", "Search variant 2, rule 1", "Replace with 1"];
    for (const name of fields) {
      const field = screen.getByRole("textbox", { name });
      expect(field).toHaveAttribute("wrap", "soft");
      fireEvent.change(field, { target: { value: "One long\n\tphrase" } });
      expect(field).toHaveValue("One long phrase");
    }
    expect(changed.mock.lastCall![0].textReplacements.groups[0].rules[0]).toMatchObject({
      from: "One long phrase",
      alternatives: ["One long phrase"],
      to: "One long phrase",
    });
  });

  it("applies an asynchronously validated pattern without undoing other group edits", async () => {
    const initial = settings();
    initial.textReplacements.groups[0].rules = [{ from: "Foo", to: "Bar", caseSensitive: false }];
    let finish!: (valid: boolean) => void;
    vi.spyOn(api, "inspectTextReplacementRegex").mockImplementation(
      (_pattern, _caseSensitive, samples) =>
        samples.length > 0
          ? Promise.resolve({ status: "valid", matches: [] })
          : new Promise((resolve) => {
              finish = (valid) =>
                resolve(
                  valid
                    ? { status: "valid", matches: [] }
                    : { status: "invalid", reason: "invalidSyntaxOrComplexity" },
                );
            }),
    );
    const changed = vi.fn();
    render(<ReplacementHarness initial={initial} onChange={changed} />);
    chooseReplacementMode("Regular expression");
    fireEvent.change(screen.getByRole("textbox", { name: "Search pattern" }), {
      target: { value: "F[o]o" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Save pattern" }));
    fireEvent.click(screen.getByRole("switch", { name: "Enable group My rules" }));
    await act(async () => finish(true));
    expect(changed).toHaveBeenCalledTimes(2);
    expect(changed.mock.lastCall![0].textReplacements.groups[0]).toMatchObject({
      enabled: false,
      rules: [{ from: "Foo", to: "Bar", regex: "F[o]o" }],
    });
  });

  it("previews saved search variants and cancels an edited pattern without changing the rule", async () => {
    const initial = settings();
    const pattern = String.raw`\bvers[ea]l\b`;
    const rules = [
      {
        from: "Versel",
        alternatives: ["Versal"],
        to: "Vercel",
        caseSensitive: false,
        regex: pattern,
      },
    ];
    initial.textReplacements.groups[0].rules = rules;
    const checked = vi
      .spyOn(api, "inspectTextReplacementRegex")
      .mockImplementation(async (draft) => ({
        status: "valid",
        matches: draft === pattern ? ["Versel", "Versal"] : [],
      }));
    const changed = vi.fn();
    render(<ReplacementHarness initial={initial} onChange={changed} />);
    const editor = screen.getByRole("textbox", { name: "Regex for rule 1" });
    expect(editor).toHaveValue(pattern);
    expect(screen.queryByRole("button", { name: "Save pattern" })).toBeNull();
    await screen.findByText("Matching variants");
    expect(screen.getByText("Versel")).toBeVisible();
    expect(screen.getByText("Versal")).toBeVisible();
    expect(checked).toHaveBeenLastCalledWith(pattern, false, ["Versel", "Versal"]);

    expect(screen.queryByRole("textbox", { name: "Test text" })).toBeNull();
    fireEvent.change(editor, { target: { value: "different" } });
    expect(screen.getByRole("button", { name: "Save pattern" })).toBeEnabled();
    expect(screen.queryByText("Matching variants")).toBeNull();
    await screen.findByText("No matches in the examples being checked.");
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(editor).toHaveValue(pattern);
    await screen.findByText("Matching variants");
    expect(changed).not.toHaveBeenCalled();
  });

  it("generates visible forms from a declension and persists the manually edited list", () => {
    const initial = settings();
    initial.textReplacements.groups[0].rules = [
      { from: "флексбокс", to: "flexbox", caseSensitive: false },
    ];
    const changed = vi.fn();
    render(<ReplacementHarness initial={initial} onChange={changed} />);
    chooseReplacementMode("Word forms");
    const editor = screen.getByRole("textbox", { name: "Word forms for rule 1" });
    expect(editor).toHaveValue("флексбокс");
    fireEvent.click(screen.getByRole("switch", { name: "Include plural" }));
    fireEvent.click(screen.getByRole("button", { name: "Add generated forms" }));
    expect(editor).toHaveValue(
      "флексбокс\nфлексбокса\nфлексбоксу\nфлексбоксом\nфлексбоксе\nфлексбоксы\nфлексбоксов\nфлексбоксам\nфлексбоксами\nфлексбоксах",
    );
    expect(changed).not.toHaveBeenCalled();
    fireEvent.change(editor, { target: { value: "флексбокса\nфлекс-бокс\nфлексбокса" } });
    fireEvent.click(screen.getByRole("button", { name: "Save forms" }));
    expect(editor).toHaveValue("флексбокса\nфлекс-бокс");
    expect(changed.mock.lastCall![0].textReplacements.groups[0].rules[0]).toMatchObject({
      from: "флексбокс",
      to: "flexbox",
      wordForms: ["флексбокса", "флекс-бокс"],
    });
  });

  it("discards a pending save when editing an existing regex is cancelled", async () => {
    const initial = settings();
    initial.textReplacements.groups[0].rules = [
      { from: "Foo", to: "Bar", caseSensitive: false, regex: "F[o]o" },
    ];
    let finish!: () => void;
    vi.spyOn(api, "inspectTextReplacementRegex").mockImplementation(
      (_pattern, _caseSensitive, samples) =>
        samples.length > 0
          ? Promise.resolve({ status: "valid", matches: ["Foo"] })
          : new Promise((resolve) => {
              finish = () => resolve({ status: "valid", matches: [] });
            }),
    );
    const changed = vi.fn();
    render(<ReplacementHarness initial={initial} onChange={changed} />);
    const editor = screen.getByRole("textbox", { name: "Regex for rule 1" });
    fireEvent.change(editor, { target: { value: "F[o]{2}" } });
    fireEvent.click(screen.getByRole("button", { name: "Save pattern" }));
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    await act(async () => finish());
    expect(editor).toHaveValue("F[o]o");
    expect(changed).not.toHaveBeenCalled();
  });

  it.each(["keyboard drop", "keyboard cancel", "pointer drop"] as const)(
    "handles %s within the current rule's variants",
    async (action) => {
      const initial = settings();
      const rules = [
        { from: "Versel", alternatives: ["Versal", "Versell"], to: "Vercel", caseSensitive: false },
        { from: "Figma", alternatives: ["Фигма", "Фигму"], to: "Figma", caseSensitive: true },
      ];
      initial.textReplacements.groups[0].rules = rules;
      const originalRect = HTMLElement.prototype.getBoundingClientRect;
      vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (
        this: HTMLElement,
      ) {
        const variant = this.querySelector<HTMLTextAreaElement>(
          ':scope > div > textarea[aria-label^="Search variant"]',
        );
        if (!variant) return originalRect.call(this);
        const [, position, rule] = variant.getAttribute("aria-label")!.match(/(\d+), rule (\d+)/)!;
        return new DOMRect(0, Number(rule) * 100 + Number(position) * 30, 200, 28);
      });
      const changed = vi.fn();
      render(<ReplacementHarness initial={initial} onChange={changed} />);
      const firstVariant = screen.getByRole("textbox", { name: "Search variant 2, rule 1" });
      const handle = screen.getByRole("button", { name: "Move search variant 2, rule 1" });
      if (action === "pointer drop") {
        const pointer = { pointerId: 1, pointerType: "mouse", isPrimary: true, clientX: 14 };
        fireEvent.pointerDown(handle, { ...pointer, button: 0, clientY: 174 });
        fireEvent.pointerMove(document, { ...pointer, clientY: 184 });
        await waitFor(() => expect(handle).toHaveAttribute("aria-pressed", "true"));
        fireEvent.pointerMove(document, { ...pointer, clientY: 204 });
        await screen.findByText("Search variant position 3.");
        expect(changed).not.toHaveBeenCalled();
        fireEvent.pointerUp(document, { ...pointer, clientY: 204 });
      } else {
        handle.focus();
        fireEvent.keyDown(handle, { key: " ", code: "Space" });
        await waitFor(() => expect(handle).toHaveAttribute("aria-pressed", "true"));
        await act(async () => {
          await new Promise((resolve) => setTimeout(resolve, 0));
        });
        fireEvent.keyDown(document, { key: "ArrowDown", code: "ArrowDown" });
        await screen.findByText("Search variant position 3.");
        fireEvent.keyDown(document, { key: "ArrowDown", code: "ArrowDown" });
        expect(changed).not.toHaveBeenCalled();
        fireEvent.keyDown(
          document,
          action === "keyboard drop"
            ? { key: " ", code: "Space" }
            : { key: "Escape", code: "Escape" },
        );
      }
      await waitFor(() => expect(handle).not.toHaveAttribute("aria-pressed", "true"));
      if (action !== "keyboard cancel") {
        expect(changed).toHaveBeenCalledOnce();
        const saved = changed.mock.lastCall![0].textReplacements.groups[0].rules;
        expect(saved).toEqual([{ ...rules[0], alternatives: ["Versell", "Versal"] }, rules[1]]);
        expect(screen.getByRole("textbox", { name: "Search variant 3, rule 1" })).toBe(
          firstVariant,
        );
        expect(firstVariant).toHaveValue("Versal");
        fireEvent.change(firstVariant, { target: { value: "Versal edited" } });
        expect(changed.mock.lastCall![0].textReplacements.groups[0].rules[0].alternatives).toEqual([
          "Versell",
          "Versal edited",
        ]);
      } else {
        expect(changed).not.toHaveBeenCalled();
        expect(screen.getByRole("textbox", { name: "Search variant 2, rule 1" })).toBe(
          firstVariant,
        );
      }
    },
  );

  function sortableRules() {
    const initial = settings();
    initial.textReplacements.groups[0].rules! = [
      { from: "alpha", to: "A", caseSensitive: false },
      { from: "beta", to: "B", caseSensitive: true },
      { from: "gamma", to: "C", caseSensitive: false },
    ];
    const originalRect = HTMLElement.prototype.getBoundingClientRect;
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (
      this: HTMLElement,
    ) {
      if (this.tagName !== "LI") return originalRect.call(this);
      const index = Array.from(this.parentElement!.children).indexOf(this);
      return new DOMRect(0, 100 + index * 40, 600, 32);
    });
    return initial;
  }

  async function pickUpFirstRule(group?: HTMLElement) {
    const handle = (group ? within(group) : screen).getByRole("button", {
      name: messagesFor("en").textReplacementDrag.replace("{index}", "1"),
    });
    handle.focus();
    fireEvent.keyDown(handle, { key: " ", code: "Space" });
    await waitFor(() => expect(handle).toHaveAttribute("aria-pressed", "true"));
    // KeyboardSensor attaches its document listener on the next task
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 0));
    });
    return handle;
  }

  it("reorders complete saved rules through the keyboard sensor and preserves row identity", async () => {
    const initial = sortableRules();
    const onChange = vi.fn();
    render(<ReplacementHarness initial={initial} onChange={onChange} />);
    const firstInput = screen.getByRole("textbox", { name: "Find 1" });
    const handle = await pickUpFirstRule();
    fireEvent.keyDown(document, { key: "ArrowDown", code: "ArrowDown" });
    await screen.findByText("Position 2.");
    fireEvent.keyDown(document, { key: " ", code: "Space" });
    await waitFor(() =>
      expect(screen.getByRole("textbox", { name: "Find 1" })).toHaveValue("beta"),
    );
    expect(onChange).toHaveBeenCalledOnce();
    expect(onChange).toHaveBeenLastCalledWith({
      textReplacements: {
        ...initial.textReplacements,
        groups: [
          {
            ...initial.textReplacements.groups[0],
            rules: [
              initial.textReplacements.groups[0].rules![1],
              initial.textReplacements.groups[0].rules![0],
              initial.textReplacements.groups[0].rules![2],
            ],
          },
          initial.textReplacements.groups[1],
        ],
      },
    });
    expect(screen.getByRole("textbox", { name: "Find 2" })).toBe(firstInput);
    expect(
      screen.getByRole("button", {
        name: messagesFor("en").textReplacementDrag.replace("{index}", "2"),
      }),
    ).toBe(handle);
    fireEvent.change(firstInput, { target: { value: "moved alpha" } });
    expect(screen.getByRole("textbox", { name: "Find 1" })).toHaveValue("beta");
    expect(screen.getByRole("textbox", { name: "Find 2" })).toHaveValue("moved alpha");
    expect(screen.getByRole("button", { name: "Match case, 1" })).toHaveAttribute(
      "aria-pressed",
      "true",
    );
  });

  it("cancels a moved drag with Escape without saving or changing the rule order", async () => {
    const initial = sortableRules();
    const onChange = vi.fn();
    render(<ReplacementHarness initial={initial} onChange={onChange} />);
    const firstInput = screen.getByRole("textbox", { name: "Find 1" });
    const handle = await pickUpFirstRule();
    fireEvent.keyDown(document, { key: "ArrowDown", code: "ArrowDown" });
    await screen.findByText("Position 2.");
    fireEvent.keyDown(document, { key: "Escape", code: "Escape" });
    await waitFor(() => expect(handle).not.toHaveAttribute("aria-pressed", "true"));
    expect(onChange).not.toHaveBeenCalled();
    expect(screen.getByRole("textbox", { name: "Find 1" })).toBe(firstInput);
    expect(firstInput).toHaveValue("alpha");
    expect(screen.getByRole("textbox", { name: "Find 2" })).toHaveValue("beta");
    expect(screen.getByRole("textbox", { name: "Find 3" })).toHaveValue("gamma");
    expect(
      await screen.findByText(messagesFor("en").textReplacementDragCancelled),
    ).toBeInTheDocument();
  });

  it.each([
    "pointer to row",
    "pointer to empty group",
    "pointer with save rollback",
    "keyboard to closed group",
    "pointer to preset",
    "keyboard cancel",
  ] as const)("moves a rule between groups only on a valid drop (%s)", async (action) => {
    const initial = settings();
    const [source, preset] = initial.textReplacements.groups;
    const moved = {
      from: "Mi Home",
      alternatives: ["mihome", "Mi-Home"],
      to: "mihomo",
      caseSensitive: true,
    };
    source.rules = [moved];
    const existing = { from: "foo", to: "bar", caseSensitive: false };
    const target = {
      id: "target",
      name: "Destination",
      enabled: false,
      presetId: null,
      rules:
        action === "pointer to row" || action === "pointer with save rollback" ? [existing] : [],
    };
    initial.textReplacements.groups = [source, preset, target];
    const originalRect = HTMLElement.prototype.getBoundingClientRect;
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (
      this: HTMLElement,
    ) {
      const group = this.closest("section[aria-label]");
      if (!group || !group.parentElement) return originalRect.call(this);
      const index = Array.from(group.parentElement.children).indexOf(group);
      const top = 100 + index * 200;
      if (group === this) return new DOMRect(0, top, 600, 150);
      if (group.firstElementChild === this) return new DOMRect(0, top, 600, 40);
      if (this.tagName === "LI") {
        const row = Array.from(this.parentElement!.children).indexOf(this);
        return new DOMRect(0, top + 60 + row * 36, 600, 32);
      }
      return originalRect.call(this);
    });
    const changed = vi.fn();
    const view = render(<ReplacementHarness initial={initial} onChange={changed} />);
    const sourceRegion = screen.getByRole("region", { name: "My rules" });
    const targetRegion = screen.getByRole("region", { name: "Destination" });
    if (action.startsWith("keyboard")) {
      fireEvent.click(
        within(targetRegion).getByRole("button", { name: messagesFor("en").replacementHideRules }),
      );
    }

    const pointer = { pointerId: 1, pointerType: "mouse", isPrimary: true, clientX: 14 };
    async function startPointerDrag(group: HTMLElement, clientY: number) {
      const handle = within(group).getByRole("button", { name: "Move rule 1" });
      fireEvent.pointerDown(handle, { ...pointer, button: 0, clientY });
      fireEvent.pointerMove(document, { ...pointer, clientY: clientY + 10 });
      await waitFor(() => expect(handle).toHaveAttribute("aria-pressed", "true"));
    }

    if (action.startsWith("pointer")) {
      await startPointerDrag(sourceRegion, 176);
      const clientY = action === "pointer to preset" ? 322 : 576;
      fireEvent.pointerMove(document, { ...pointer, clientY });
      if (action !== "pointer to preset") await screen.findByText("Group Destination.");
      expect(changed).not.toHaveBeenCalled();
      fireEvent.pointerUp(document, { ...pointer, clientY });
    } else {
      await pickUpFirstRule(sourceRegion);
      fireEvent.keyDown(document, { key: "ArrowDown", code: "ArrowDown" });
      await screen.findByText("Group Destination.");
      expect(changed).not.toHaveBeenCalled();
      fireEvent.keyDown(
        document,
        action === "keyboard cancel"
          ? { key: "Escape", code: "Escape" }
          : { key: " ", code: "Space" },
      );
    }

    if (action === "pointer to preset" || action === "keyboard cancel") {
      expect(changed).not.toHaveBeenCalled();
      expect(within(sourceRegion).getByRole("textbox", { name: "Find 1" })).toHaveValue("Mi Home");
      return;
    }
    const expected = [
      { ...source, rules: [] },
      preset,
      { ...target, rules: [moved, ...target.rules] },
    ];
    expect(changed).toHaveBeenCalledOnce();
    expect(changed).toHaveBeenLastCalledWith({
      textReplacements: { ...initial.textReplacements, groups: expected },
    });
    expect(within(sourceRegion).queryByRole("textbox", { name: "Find 1" })).toBeNull();
    expect(within(targetRegion).getByRole("textbox", { name: "Find 1" })).toHaveValue("Mi Home");
    if (action === "pointer with save rollback") {
      await startPointerDrag(targetRegion, 576);
      view.rerender(<ReplacementHarness initial={initial} onChange={changed} restoreInitial />);
      expect(within(sourceRegion).getByRole("textbox", { name: "Find 1" })).toHaveValue("Mi Home");
      expect(within(targetRegion).getByRole("textbox", { name: "Find 1" })).toHaveValue("foo");
      fireEvent.pointerMove(document, { ...pointer, clientY: 176 });
      fireEvent.pointerUp(document, { ...pointer, clientY: 176 });
      expect(changed).toHaveBeenCalledOnce();
      expect(within(sourceRegion).getAllByRole("listitem")).toHaveLength(1);
      expect(within(targetRegion).getAllByRole("listitem")).toHaveLength(1);
      return;
    }
    if (action === "keyboard to closed group") {
      await waitFor(() =>
        expect(within(targetRegion).getByRole("button", { name: "Move rule 1" })).toHaveFocus(),
      );
    }
    view.unmount();
    render(<ReplacementHarness initial={{ ...initial, ...changed.mock.lastCall![0] }} />);
    expect(
      within(screen.getByRole("region", { name: "Destination" })).getByRole("textbox", {
        name: "Search variant 3, rule 1",
      }),
    ).toHaveValue("Mi-Home");
  });

  it("opens word rules without starting audio preview", () => {
    const preview = vi.spyOn(api, "previewDsp");
    render(<ReplacementHarness />);
    expect(screen.getByRole("tab", { name: "Word replacement" })).toHaveAttribute(
      "aria-selected",
      "true",
    );
    expect(screen.queryByRole("button", { name: "Record sample" })).not.toBeInTheDocument();
    expect(preview).not.toHaveBeenCalled();
  });

  it("copies a system preset without altering custom rules and disables the source", () => {
    const initial = settings();
    initial.textReplacements.groups[0].rules = [{ from: "вы", to: "CUSTOM", caseSensitive: false }];
    initial.textReplacements.groups[1].enabled = true;
    const changed = vi.fn();
    render(<ReplacementHarness initial={initial} onChange={changed} />);
    fireEvent.click(screen.getByRole("button", { name: messagesFor("en").replacementCopy }));
    const groups = changed.mock.lastCall![0].textReplacements.groups;
    expect(groups[0].rules[0].to).toBe("CUSTOM");
    expect(groups[1].enabled).toBe(false);
    expect(groups[2].presetId).toBeNull();
    expect(groups[2].rules).toHaveLength(16);
    expect(screen.getByRole("switch", { name: "Enable word replacement" })).toHaveAttribute(
      "aria-checked",
      "true",
    );
  });

  it("preserves edits and surviving inputs after confirming deletion of a populated rule", async () => {
    const initial = settings();
    initial.textReplacements.groups[0].rules! = [
      { from: "", to: "A", caseSensitive: false },
      { from: "beta", to: "B", caseSensitive: false },
    ];
    render(<ReplacementHarness initial={initial} />);
    const secondInput = screen.getByRole("textbox", { name: "Find 2" });
    secondInput.focus();
    fireEvent.change(secondInput, { target: { value: "betatron" } });
    expect(screen.getByRole("textbox", { name: "Find 2" })).toBe(secondInput);
    expect(secondInput).toHaveFocus();
    const remove = screen.getByRole("button", { name: "Remove rule 1" });
    fireEvent.click(remove);
    const dialog = screen.getByRole("alertdialog", { name: "Delete rule 1?" });
    expect(secondInput).toHaveValue("betatron");
    fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(remove).toHaveFocus());
    expect(screen.getByRole("textbox", { name: "Find 2" })).toBe(secondInput);
    fireEvent.click(remove);
    fireEvent.click(
      within(screen.getByRole("alertdialog")).getByRole("button", { name: "Delete" }),
    );
    expect(screen.getByRole("textbox", { name: "Find 1" })).toBe(secondInput);
    expect(secondInput).toHaveValue("betatron");
    await waitFor(() => expect(screen.getByRole("textbox", { name: "Group name" })).toHaveFocus());
    fireEvent.click(screen.getByRole("button", { name: "Match case, 1" }));
    expect(screen.getByRole("button", { name: "Match case, 1" })).toHaveAttribute(
      "aria-pressed",
      "true",
    );
  });

  it("stops a sample whose start resolves after leaving the audio tab", async () => {
    let resolveStart!: () => void;
    vi.spyOn(api, "startFilterSample").mockImplementation(
      () =>
        new Promise((resolve) => {
          resolveStart = resolve;
        }),
    );
    const stop = vi.spyOn(api, "stopFilterSample").mockResolvedValue({
      originalPath: "a.wav",
      processedPath: "b.wav",
      peak: 0,
      rms: 0,
      clipCount: 0,
      nonce: 1,
    });
    renderAudio(
      <FilterSettings settings={settings()} copy={messagesFor("en")} onChange={vi.fn()} />,
    );
    fireEvent.click(screen.getByRole("button", { name: "Record sample" }));
    await waitFor(() => expect(api.startFilterSample).toHaveBeenCalledOnce());
    fireEvent.mouseDown(screen.getByRole("tab", { name: "Word replacement" }), { button: 0 });
    expect(stop).not.toHaveBeenCalled();
    resolveStart();
    await waitFor(() => expect(stop).toHaveBeenCalledTimes(1));
    expect(screen.queryByRole("button", { name: "Stop" })).not.toBeInTheDocument();
  });

  it("doesn't issue an idle cleanup stop when reopening the audio tab", async () => {
    const start = vi.spyOn(api, "startFilterSample").mockResolvedValue(undefined);
    const stop = vi.spyOn(api, "stopFilterSample");
    renderAudio(
      <FilterSettings settings={settings()} copy={messagesFor("en")} onChange={vi.fn()} />,
    );
    fireEvent.mouseDown(screen.getByRole("tab", { name: "Word replacement" }), { button: 0 });
    fireEvent.mouseDown(screen.getByRole("tab", { name: "Audio" }), { button: 0 });
    fireEvent.click(screen.getByRole("button", { name: "Record sample" }));
    expect(await screen.findByRole("button", { name: "Stop" })).toBeInTheDocument();
    expect(start).toHaveBeenCalledOnce();
    expect(stop).not.toHaveBeenCalled();
  });

  it("waits for an owned cleanup stop before starting a sample in the reopened tab", async () => {
    const preview = {
      originalPath: "a.wav",
      processedPath: "b.wav",
      peak: 0,
      rms: 0,
      clipCount: 0,
      nonce: 1,
    };
    let resolveStop!: () => void;
    const start = vi.spyOn(api, "startFilterSample").mockResolvedValue(undefined);
    const stop = vi
      .spyOn(api, "stopFilterSample")
      .mockImplementationOnce(
        () =>
          new Promise((resolve) => {
            resolveStop = () => {
              filterSampleHandlers.forEach((handler) => handler({ payload: false }));
              resolve(preview);
            };
          }),
      )
      .mockResolvedValue(preview);
    renderAudio(
      <FilterSettings settings={settings()} copy={messagesFor("en")} onChange={vi.fn()} />,
    );
    fireEvent.click(screen.getByRole("button", { name: "Record sample" }));
    await screen.findByRole("button", { name: "Stop" });
    fireEvent.mouseDown(screen.getByRole("tab", { name: "Word replacement" }), { button: 0 });
    await waitFor(() => expect(stop).toHaveBeenCalledOnce());
    fireEvent.mouseDown(screen.getByRole("tab", { name: "Audio" }), { button: 0 });
    fireEvent.click(screen.getByRole("button", { name: "Record sample" }));
    expect(start).toHaveBeenCalledTimes(1);
    resolveStop();
    await waitFor(() => expect(start).toHaveBeenCalledTimes(2));
    expect(await screen.findByRole("button", { name: "Stop" })).toBeInTheDocument();
  });
});
