import { useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import { Button } from "../../../components/ui/button";
import { Textarea } from "../../../components/ui/textarea";
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
  AlertDialogTrigger,
} from "../../../components/ui/alert-dialog";
import { replacementPattern } from "../../../lib/replacement-pattern";
import { api, type RegexInspection } from "../../../lib/api";
import type { Messages } from "../../../lib/i18n";
import { ReplacementField } from "./ReplacementField";
import { RestoreTextSearch } from "./RestoreTextSearch";

export function RegexRuleEditor({
  pattern,
  draft,
  caseSensitive,
  examples,
  fieldLabel,
  onDraftChange,
  onApply,
  onClose,
  copy,
}: {
  pattern: string | null;
  draft: string | null;
  caseSensitive: boolean;
  examples: string[];
  fieldLabel: string;
  onDraftChange: (draft: string) => void;
  onApply: (pattern: string | null, terms?: string[]) => void;
  onClose: () => void;
  copy: Messages;
}) {
  const [pending, setPending] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  const [preview, setPreview] = useState<{
    key: string;
    inspection: RegexInspection | null;
  } | null>(null);
  const inputRef = useRef<HTMLTextAreaElement>(null);
  const saveButtonRef = useRef<HTMLButtonElement>(null);
  const saveSequence = useRef(0);
  const hintId = useId();
  const value = draft ?? pattern ?? "";
  const canPreview = Boolean(value.trim());
  const previewKey = JSON.stringify([value, caseSensitive, examples]);
  const latestPreview = preview?.key === previewKey ? preview : null;
  const inspection = latestPreview?.inspection;
  const variants = inspection?.status === "valid" ? inspection.variants : undefined;
  const matches = inspection?.status === "valid" ? (variants ?? inspection.matches) : [];
  const current = useRef({ onApply, caseSensitive });
  useLayoutEffect(() => {
    current.current = { onApply, caseSensitive };
  }, [onApply, caseSensitive]);

  useEffect(() => {
    if (!canPreview) return;
    let active = true;
    function inspect() {
      void api
        .inspectTextReplacementRegex(value, caseSensitive, examples)
        .then((inspection) => {
          if (active) setPreview({ key: previewKey, inspection });
        })
        .catch(() => {
          if (active) setPreview({ key: previewKey, inspection: null });
        });
    }
    const timer = draft !== null ? window.setTimeout(inspect, 150) : undefined;
    if (timer === undefined) inspect();
    return () => {
      active = false;
      window.clearTimeout(timer);
    };
  }, [canPreview, draft, value, caseSensitive, examples, previewKey]);

  function validationMessage(reason: Extract<RegexInspection, { status: "invalid" }>["reason"]) {
    switch (reason) {
      case "invalidLengthOrControl":
        return copy.textReplacementRegexLength;
      case "invalidSyntaxOrComplexity":
        return copy.textReplacementRegexInvalid;
      case "emptyMatch":
        return copy.textReplacementRegexEmptyMatch;
    }
  }

  const visibleProblem =
    problem ?? (inspection?.status === "invalid" ? validationMessage(inspection.reason) : null);

  async function apply() {
    if (pending || draft === null || !draft.trim()) return;
    const attempt = ++saveSequence.current;
    setPending(true);
    setProblem(null);
    try {
      const validation = await api.inspectTextReplacementRegex(draft, caseSensitive, []);
      if (attempt !== saveSequence.current || !inputRef.current) return;
      if (current.current.caseSensitive !== caseSensitive) {
        setProblem(copy.textReplacementRegexCheckFailed);
      } else if (validation.status === "valid") {
        const ownsFocus =
          document.activeElement === inputRef.current ||
          document.activeElement === saveButtonRef.current;
        current.current.onApply(draft);
        if (ownsFocus) inputRef.current?.focus({ preventScroll: true });
      } else {
        setProblem(validationMessage(validation.reason));
      }
    } catch {
      if (attempt === saveSequence.current) setProblem(copy.textReplacementRegexCheckFailed);
    } finally {
      if (attempt === saveSequence.current) setPending(false);
    }
  }

  return (
    <form
      className="col-span-2 grid min-w-0 grid-cols-subgrid gap-y-1.5"
      aria-busy={pending}
      onSubmit={(event) => {
        event.preventDefault();
        void apply();
      }}
    >
      <ReplacementField
        ref={inputRef}
        autoFocus={pattern === null}
        pattern
        aria-label={fieldLabel}
        aria-invalid={Boolean(visibleProblem)}
        aria-describedby={draft === null ? undefined : hintId}
        placeholder={copy.textReplacementRegexPattern}
        readOnly={pending}
        value={value}
        onChange={(value) => {
          onDraftChange(value);
          setProblem(null);
        }}
        onEnter={() => void apply()}
      />
      {visibleProblem ? (
        <p role="alert" className="col-span-2 text-xs text-destructive">
          {visibleProblem}
        </p>
      ) : null}
      {canPreview && (
        <div
          aria-live={draft !== null ? "polite" : "off"}
          className="col-span-2 min-w-0 text-xs text-muted-foreground"
        >
          {!visibleProblem && inspection === undefined && (
            <p>{copy.textReplacementRegexChecking}</p>
          )}
          {!problem && inspection === null && <p>{copy.textReplacementRegexCheckFailed}</p>}
          {inspection?.status === "valid" &&
            (matches.length > 0 ? (
              <div className="flex flex-wrap items-baseline gap-x-1.5 gap-y-1">
                <span>{copy.textReplacementRegexExamples}</span>
                <ul className="flex min-w-0 flex-wrap gap-1">
                  {[...new Set(matches)].map((match) => (
                    <li key={match} className="min-w-0 rounded bg-muted px-1.5 py-0.5">
                      <code className="whitespace-pre-wrap wrap-anywhere text-foreground">
                        {match}
                      </code>
                    </li>
                  ))}
                </ul>
              </div>
            ) : (
              <p>{copy.textReplacementRegexNoMatches}</p>
            ))}
        </div>
      )}
      {/(?:^|[^\\])\| +/u.test(value) && (
        <p className="col-span-2 text-xs text-foreground">{copy.textReplacementRegexSpace}</p>
      )}
      {variants && !pending ? (
        <VariantBuilder
          terms={variants}
          copy={copy}
          onPattern={(next) => {
            setProblem(null);
            onDraftChange(next);
          }}
          onText={(terms) => onApply(null, terms)}
        />
      ) : inspection?.status === "valid" && !pending ? (
        <p className="col-span-2 text-xs text-muted-foreground">
          {copy.textReplacementRegexComplex}
        </p>
      ) : null}
      {draft !== null && (
        <p id={hintId} className="col-span-2 text-xs text-muted-foreground">
          {copy.textReplacementRegexHint}
        </p>
      )}
      <div className="col-span-2 flex flex-wrap gap-x-2 gap-y-1">
        {draft !== null && (
          <>
            <Button
              ref={saveButtonRef}
              type="submit"
              size="sm"
              disabled={!draft.trim()}
              aria-disabled={pending}
            >
              {copy.textReplacementRegexApply}
            </Button>
            <Button
              type="button"
              size="sm"
              variant="ghost"
              onClick={() => {
                saveSequence.current += 1;
                setPending(false);
                setProblem(null);
                onClose();
                if (pattern !== null) inputRef.current?.focus({ preventScroll: true });
              }}
            >
              {copy.cancel}
            </Button>
          </>
        )}
        {draft === null && pattern !== null && (
          <RestoreTextSearch
            copy={copy}
            title={copy.textReplacementRegexRemoveTitle}
            disabled={pending}
            onRestore={() => onApply(null)}
          />
        )}
      </div>
    </form>
  );
}

function VariantBuilder({
  terms,
  copy,
  onPattern,
  onText,
}: {
  terms: string[];
  copy: Messages;
  onPattern: (value: string) => void;
  onText: (terms: string[]) => void;
}) {
  const [lines, setLines] = useState("");
  const entries = [
    ...new Set(lines.split(/\r?\n/).filter((line) => /[^\p{White_Space}]/u.test(line))),
  ];
  const valid =
    entries.length > 0 &&
    entries.length <= 8 &&
    entries.every((line) => Array.from(line).length <= 200 && !/\p{Cc}/u.test(line));
  const generated = valid ? replacementPattern(entries) : "";
  const tooLong = Array.from(generated).length > 200;
  return (
    <AlertDialog
      onOpenChange={(open) => {
        if (open) setLines(terms.join("\n"));
      }}
    >
      <AlertDialogTrigger asChild>
        <Button
          type="button"
          variant="link"
          size="sm"
          className="col-span-2 h-auto justify-self-start p-0 text-xs"
        >
          {copy.textReplacementRegexEdit}
        </Button>
      </AlertDialogTrigger>
      <AlertDialogContent className="max-h-[90vh] overflow-y-auto">
        <AlertDialogHeader>
          <AlertDialogTitle>{copy.textReplacementRegexEdit}</AlertDialogTitle>
          <AlertDialogDescription>{copy.textReplacementRegexLines}</AlertDialogDescription>
        </AlertDialogHeader>
        <Textarea
          aria-label={copy.textReplacementRegexExamples}
          value={lines}
          onChange={(event) => setLines(event.target.value)}
          rows={4}
          className="max-h-56 min-h-28 resize-none wrap-anywhere"
        />
        {valid && (
          <code className="min-w-0 whitespace-pre-wrap rounded-md bg-muted p-2 text-sm wrap-anywhere">
            {generated}
          </code>
        )}
        {(!valid || tooLong) && (
          <p role="alert" className="text-sm text-destructive">
            {tooLong ? copy.textReplacementRegexLength : copy.textReplacementRegexLimit}
          </p>
        )}
        <AlertDialogFooter className="flex-wrap">
          <AlertDialogCancel>{copy.cancel}</AlertDialogCancel>
          <AlertDialogAction variant="outline" disabled={!valid} onClick={() => onText(entries)}>
            {copy.textReplacementRegexToText}
          </AlertDialogAction>
          <AlertDialogAction disabled={!valid || tooLong} onClick={() => onPattern(generated)}>
            {copy.textReplacementRegexBuild}
          </AlertDialogAction>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}
