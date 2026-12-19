export const MAX_WORD_FORMS = 32;
export const WORD_FORM_PRESETS = ["computer", "map"] as const;
export type WordFormPreset = (typeof WORD_FORM_PRESETS)[number];

export function readWordForms(input: string): string[] {
  return [
    ...new Set(
      input
        .split(/\r?\n/u)
        .map((line) => line.trim())
        .filter(Boolean),
    ),
  ];
}

export function makeWordForms(
  words: string[],
  preset: WordFormPreset,
  plural: boolean,
): string[] | null {
  const forms: string[] = [];
  for (const word of words) {
    const stem = preset === "map" ? word.slice(0, -1) : word;
    // These examples describe regular hard stems, including compounds such as UI-кит.
    if (
      !/^(?:[\p{L}\d]+-)*[а-яё]*[бвгдзклмнпрстфх]$/iu.test(stem) ||
      (preset === "map" && !/а$/iu.test(word))
    ) {
      return null;
    }
    const y = /[гкх]$/iu.test(stem) ? "и" : "ы";
    const singular =
      preset === "computer" ? ["", "а", "у", "ом", "е"] : ["а", y, "е", "у", "ой", "ою"];
    const multiple = [y, preset === "computer" ? "ов" : "", "ам", "ами", "ах"];
    forms.push(...(plural ? [...singular, ...multiple] : singular).map((ending) => stem + ending));
  }
  return [...new Set(forms)];
}
