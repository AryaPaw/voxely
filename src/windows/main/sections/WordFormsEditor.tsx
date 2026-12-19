import { useId, useRef, useState } from "react";
import { Button } from "../../../components/ui/button";
import { SimpleSelect } from "../../../components/ui/simple-select";
import { Switch } from "../../../components/ui/switch";
import { Textarea } from "../../../components/ui/textarea";
import type { Messages } from "../../../lib/i18n";
import {
  makeWordForms,
  MAX_WORD_FORMS,
  readWordForms,
  WORD_FORM_PRESETS,
  type WordFormPreset,
} from "../../../lib/word-forms";
import { RestoreTextSearch } from "./RestoreTextSearch";

export function WordFormsEditor({
  forms,
  draft,
  base,
  label,
  copy,
  onDraftChange,
  onApply,
  onCancel,
}: {
  forms: string[] | null;
  draft: string | null;
  base: string;
  label: string;
  copy: Messages;
  onDraftChange: (value: string) => void;
  onApply: (value: string[] | null) => void;
  onCancel: () => void;
}) {
  const [showPreset, setShowPreset] = useState(forms === null);
  const [bases, setBases] = useState(base);
  const [preset, setPreset] = useState<WordFormPreset>("computer");
  const [plural, setPlural] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  const formInput = useRef<HTMLTextAreaElement>(null);
  const pluralId = useId();
  const hintId = useId();
  const text = draft ?? forms?.join("\n") ?? "";
  const entries = readWordForms(text);
  const valid =
    entries.length > 0 &&
    entries.length <= MAX_WORD_FORMS &&
    entries.every((entry) => Array.from(entry).length <= 200 && !/\p{Cc}/u.test(entry));
  const presetNames: Record<WordFormPreset, string> = {
    computer: copy.textReplacementFormsComputer,
    map: copy.textReplacementFormsMap,
  };

  function addGeneratedForms() {
    const suggested = makeWordForms(readWordForms(bases), preset, plural);
    if (!suggested?.length) {
      setProblem(copy.textReplacementFormsUnsupported);
      return;
    }
    const combined = [...new Set([...entries, ...suggested])];
    if (combined.length > MAX_WORD_FORMS) {
      setProblem(copy.textReplacementFormsLimits);
      return;
    }
    onDraftChange(combined.join("\n"));
    setShowPreset(false);
    setProblem(null);
    formInput.current?.focus({ preventScroll: true });
  }

  return (
    <div className="col-span-2 grid min-w-0 grid-cols-subgrid gap-y-1">
      <Textarea
        ref={formInput}
        autoFocus={forms === null}
        aria-label={label}
        aria-describedby={hintId}
        aria-invalid={draft !== null && !valid}
        value={text}
        rows={1}
        className="min-h-8 max-h-72 min-w-0 resize-none wrap-anywhere py-1 leading-[1.375rem] focus-visible:ring-0 focus-visible:inset-ring-2 focus-visible:inset-ring-ring"
        onChange={(event) => onDraftChange(event.target.value)}
      />
      <p id={hintId} className="col-span-2 text-xs text-muted-foreground">
        {draft !== null && !valid ? copy.textReplacementFormsLimits : copy.textReplacementFormsHint}
      </p>
      <div className="col-span-2 flex flex-wrap gap-1">
        {draft !== null && (
          <>
            <Button
              type="button"
              size="sm"
              disabled={!valid}
              onClick={() => {
                onApply(entries);
                formInput.current?.focus({ preventScroll: true });
              }}
            >
              {copy.textReplacementFormsSave}
            </Button>
            <Button
              type="button"
              size="sm"
              variant="ghost"
              onClick={() => {
                onCancel();
                if (forms !== null) formInput.current?.focus({ preventScroll: true });
              }}
            >
              {copy.cancel}
            </Button>
          </>
        )}
        {!showPreset && (
          <Button
            type="button"
            size="sm"
            variant="ghost"
            className="h-auto min-h-6 max-w-full whitespace-normal px-1 text-left text-xs text-primary-text"
            onClick={() => setShowPreset(true)}
          >
            {copy.textReplacementFormsPreset}
          </Button>
        )}
        {draft === null && forms !== null && (
          <RestoreTextSearch
            copy={copy}
            title={copy.textReplacementFormsRemove}
            onRestore={() => onApply(null)}
          />
        )}
      </div>
      {showPreset && (
        <div className="col-span-2 min-w-0 space-y-2 rounded-md border border-border p-2">
          <SimpleSelect
            aria-label={copy.textReplacementFormsPreset}
            value={preset}
            options={WORD_FORM_PRESETS.map((value) => ({ value, label: presetNames[value] }))}
            onValueChange={(value) => {
              const next = WORD_FORM_PRESETS.find((item) => item === value);
              if (next) setPreset(next);
              setProblem(null);
            }}
          />
          <p className="text-xs text-muted-foreground">{copy.textReplacementFormsRegularStem}</p>
          <Textarea
            aria-label={copy.textReplacementFormsBases}
            placeholder={copy.textReplacementFormsBases}
            value={bases}
            rows={1}
            className="min-h-8 max-h-28 resize-none wrap-anywhere py-1"
            onChange={(event) => {
              setBases(event.target.value);
              setProblem(null);
            }}
          />
          <div className="flex items-center gap-2">
            <Switch
              id={pluralId}
              checked={plural}
              onCheckedChange={(checked) => {
                setPlural(checked);
                setProblem(null);
              }}
            />
            <label htmlFor={pluralId} className="text-xs">
              {copy.textReplacementFormsPlural}
            </label>
          </div>
          {problem && (
            <p role="alert" className="text-xs text-destructive">
              {problem}
            </p>
          )}
          <Button
            type="button"
            size="sm"
            variant="secondary"
            className="h-auto min-h-7 max-w-full whitespace-normal text-left"
            onClick={addGeneratedForms}
          >
            {copy.textReplacementFormsGenerate}
          </Button>
        </div>
      )}
    </div>
  );
}
