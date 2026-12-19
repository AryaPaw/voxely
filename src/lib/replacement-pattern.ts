// Match the literal engine's longest whole term, including punctuation at either edge.
export function replacementPattern(terms: string[]) {
  const variants = [...new Set(terms.filter((term) => /[^\p{White_Space}]/u.test(term)))];
  if (!variants.length) return "";
  const words = variants.every(
    (term) => /^[\p{L}\p{Nd}_]/u.test(term) && /[\p{L}\p{Nd}_]$/u.test(term),
  );
  const alternatives = variants
    .sort((left, right) => Array.from(right).length - Array.from(left).length)
    .map((term) => term.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"));
  const body = alternatives.length === 1 ? alternatives[0] : "(?:" + alternatives.join("|") + ")";
  return words ? "\\b" + body + "\\b" : "\\b{start-half}" + body + "\\b{end-half}";
}
