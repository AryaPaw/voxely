import type { Messages } from "../../lib/i18n";

export function localDay(date: Date) {
  return `${date.getFullYear()}-${String(date.getMonth() + 1).padStart(2, "0")}-${String(date.getDate()).padStart(2, "0")}`;
}

export function startOfLocalDay(value: string) {
  const [year, month, day] = value.split("-").map(Number);
  return new Date(year, month - 1, day);
}

export function shiftDay(value: string, days: number) {
  const date = startOfLocalDay(value);
  date.setDate(date.getDate() + days);
  return localDay(date);
}

export function formatDay(value: string, locale: string, withYear = false) {
  const options: Intl.DateTimeFormatOptions = withYear
    ? { day: "numeric", month: "short", year: "numeric" }
    : { day: "numeric", month: "short" };
  return new Intl.DateTimeFormat(locale, options).format(startOfLocalDay(value));
}

export function formatNumber(value: number, locale: string) {
  return new Intl.NumberFormat(locale).format(value);
}

export function formatCost(value: number, locale: string, maximumFractionDigits = 6) {
  return new Intl.NumberFormat(locale, {
    style: "currency",
    currency: "USD",
    currencyDisplay: "narrowSymbol",
    minimumFractionDigits: 2,
    maximumFractionDigits,
  }).format(value);
}

export function formatDuration(milliseconds: number, copy: Messages, locale: string) {
  const number = (value: number) => formatNumber(value, locale);
  const seconds = Math.round(milliseconds / 1_000);
  if (seconds < 60) return `${number(seconds)} ${copy.durationSeconds}`;
  const minutes = Math.floor(seconds / 60);
  if (minutes < 60) return `${number(minutes)} ${copy.durationMinutes}`;
  return `${number(Math.floor(minutes / 60))} ${copy.statisticsHours} ${number(minutes % 60)} ${copy.durationMinutes}`;
}
