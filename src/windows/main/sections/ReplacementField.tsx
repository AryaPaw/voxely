import type { ComponentProps } from "react";
import { cn } from "cn";
import { Textarea } from "../../../components/ui/textarea";

const fieldGeometry =
  "col-start-1 row-start-1 w-full min-w-0 min-h-8 whitespace-pre-wrap wrap-anywhere px-2.5 py-1 text-base leading-[1.375rem] md:text-sm";
const regexToken =
  /(?<escape>\\(?:[pP]\{[^{}]*\}|[xuU]\{[\da-fA-F]*\}|x[\da-fA-F]{2}|[\s\S])?)|(?<bracket>\[|\])|(?<quantifier>\{\d+(?:,\d*)?\}|[*+?])|\(\?(?:P?<[^>]*>|[imsUuxR-]*:?)|[().|^$]/gu;

function highlightPattern(pattern: string) {
  const tokens = [];
  let classDepth = 0;
  let position = 0;
  for (const match of pattern.matchAll(regexToken)) {
    const [token] = match;
    const index = match.index;
    if (index > position) {
      tokens.push(
        <span key={position} className={classDepth > 0 ? "text-primary-text" : undefined}>
          {pattern.slice(position, index)}
        </span>,
      );
    }

    const { escape, bracket, quantifier } = match.groups!;
    const color =
      escape || bracket || classDepth > 0
        ? "text-primary-text"
        : quantifier
          ? "text-success"
          : "text-muted-foreground";
    tokens.push(
      <span key={index} className={color}>
        {token}
      </span>,
    );
    if (bracket) classDepth = Math.max(0, classDepth + (bracket === "[" ? 1 : -1));
    position = index + token.length;
  }
  tokens.push(
    <span key={position} className={classDepth > 0 ? "text-primary-text" : undefined}>
      {pattern.slice(position)}
    </span>,
  );
  return tokens;
}

export function ReplacementField({
  value,
  pattern = false,
  className,
  onChange,
  onEnter,
  ...props
}: Omit<
  ComponentProps<"textarea">,
  "value" | "defaultValue" | "onChange" | "onKeyDown" | "rows" | "wrap"
> & {
  value: string;
  pattern?: boolean;
  onChange?: (text: string) => void;
  onEnter?: () => void;
}) {
  const highlighted = pattern && value.length > 0;
  const geometry = cn(fieldGeometry, pattern && "font-mono");
  return (
    <div className={cn("grid min-w-0", className)}>
      {/* The mirror sets the row height at the current column width. */}
      <div
        aria-hidden="true"
        className={cn(
          geometry,
          "pointer-events-none z-10 border border-transparent",
          highlighted ? "forced-colors:invisible" : "invisible",
        )}
      >
        {highlighted ? highlightPattern(value) : value || props.placeholder || "\u00a0"}
      </div>
      <Textarea
        {...props}
        rows={1}
        wrap="soft"
        maxLength={200}
        autoComplete="off"
        spellCheck={false}
        value={value}
        className={cn(
          geometry,
          "field-sizing-fixed h-full resize-none overflow-hidden transition-none focus-visible:ring-0 focus-visible:inset-ring-2 focus-visible:inset-ring-ring",
          highlighted && "text-transparent caret-foreground forced-colors:text-[CanvasText]",
        )}
        onChange={(event) => onChange?.(event.target.value.replace(/[\t\r\n]+/g, " "))}
        onKeyDown={(event) => {
          if (event.key !== "Enter" || event.nativeEvent.isComposing) return;
          event.preventDefault();
          onEnter?.();
        }}
      />
    </div>
  );
}
