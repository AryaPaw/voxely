import { useEffect, useMemo, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { ChartNoAxesCombined, LoaderCircle } from "lucide-react";
import { PageHeader } from "../../components/settings/PageHeader";
import { Button } from "../../components/ui/button";
import { Card, CardContent } from "../../components/ui/card";
import { Input } from "../../components/ui/input";
import { api, type UsageStatistics } from "../../lib/api";
import { formatInvokeError, type Messages } from "../../lib/i18n";
import { HISTORY_CHANGED } from "../../lib/history-sync";
import { StatisticsDashboard } from "./StatisticsDashboard";
import { localDay, shiftDay, startOfLocalDay, formatDay } from "./statistics-format";

type Period = "7" | "30" | "90" | "custom";
type StatisticsRange = {
  firstDay: string;
  lastDay: string;
  start: string;
  end: string;
};
type StatisticsSnapshot = {
  data: UsageStatistics;
  range: StatisticsRange;
};

export function StatisticsPane({ copy }: { copy: Messages }) {
  const today = localDay(new Date());
  const [period, setPeriod] = useState<Period>("30");
  const [from, setFrom] = useState(shiftDay(today, -29));
  const [to, setTo] = useState(today);
  const [reload, setReload] = useState(0);
  const [snapshot, setSnapshot] = useState<StatisticsSnapshot | null>(null);
  const [isLoading, setIsLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const earliest = shiftDay(today, -89);
  const customRangeValid =
    period !== "custom" ||
    (from.length === today.length &&
      to.length === today.length &&
      from >= earliest &&
      from <= to &&
      to <= today);
  const [previousRangeValid, setPreviousRangeValid] = useState(customRangeValid);
  if (previousRangeValid !== customRangeValid) {
    setPreviousRangeValid(customRangeValid);
    if (!customRangeValid) {
      setSnapshot(null);
      setIsLoading(false);
      setError(null);
    }
  }

  const range = useMemo(() => {
    if (!customRangeValid) return null;
    const days = period === "custom" ? 0 : Number(period);
    const firstDay = period === "custom" ? from : shiftDay(today, -(days - 1));
    const lastDay = period === "custom" ? to : today;
    return {
      firstDay,
      lastDay,
      start: startOfLocalDay(firstDay).toISOString(),
      end: startOfLocalDay(shiftDay(lastDay, 1)).toISOString(),
    };
  }, [period, from, to, today, customRangeValid]);

  useEffect(() => {
    if (!range) return;

    let active = true;
    let latestRequest = 0;
    let unlisten: (() => void) | undefined;
    const refresh = () => {
      const request = ++latestRequest;
      setError(null);
      setIsLoading(true);
      void api
        .usageStatistics(range.start, range.end)
        .then((result) => {
          if (active && request === latestRequest) {
            setSnapshot({ data: result, range });
            setIsLoading(false);
          }
        })
        .catch((reason: unknown) => {
          if (active && request === latestRequest) {
            setError(formatInvokeError(reason, copy));
            setIsLoading(false);
          }
        });
    };

    queueMicrotask(() => {
      if (active && latestRequest === 0) refresh();
    });
    void listen(HISTORY_CHANGED, refresh)
      .then((stop) => {
        if (active) unlisten = stop;
        else stop();
      })
      .catch(() => undefined);
    return () => {
      active = false;
      unlisten?.();
    };
  }, [range, copy, reload]);

  const displayedRange = snapshot?.range ?? range;
  const rangeDescription = displayedRange
    ? `${formatDay(displayedRange.firstDay, copy.dateLocale)} – ${formatDay(displayedRange.lastDay, copy.dateLocale, true)}`
    : "";
  return (
    <section
      className="mx-auto w-full max-w-[800px] space-y-4"
      aria-label={copy.statisticsTitle}
      aria-busy={isLoading}
    >
      <PageHeader
        icon={ChartNoAxesCombined}
        title={copy.statisticsTitle}
        description={
          <span className="inline-flex items-center gap-2">
            <span>{rangeDescription}</span>
            {isLoading && snapshot && (
              <span>
                <LoaderCircle className="size-3.5 animate-spin" aria-hidden="true" />
                <span role="status" className="sr-only">
                  {copy.statisticsLoading}
                </span>
              </span>
            )}
          </span>
        }
        actions={
          <div
            className="flex flex-wrap gap-0.5 rounded-lg bg-muted p-0.5"
            role="group"
            aria-label={copy.statisticsPeriod}
          >
            {(["7", "30", "90", "custom"] as Period[]).map((item) => {
              const label =
                item === "7"
                  ? copy.statisticsDays7
                  : item === "30"
                    ? copy.statisticsDays30
                    : item === "90"
                      ? copy.statisticsDays90
                      : copy.statisticsCustom;
              return (
                <Button
                  key={item}
                  type="button"
                  size="sm"
                  variant="ghost"
                  className="aria-pressed:bg-background aria-pressed:text-foreground aria-pressed:shadow-sm"
                  aria-pressed={period === item}
                  onClick={() => setPeriod(item)}
                >
                  {label}
                </Button>
              );
            })}
          </div>
        }
      />

      {period === "custom" ? (
        <div className="flex flex-wrap items-end gap-3 rounded-xl border border-border bg-card p-4">
          <label className="grid min-w-40 gap-1.5 text-xs font-medium text-muted-foreground">
            {copy.dateFrom}
            <Input
              type="date"
              value={from}
              min={earliest}
              max={to}
              aria-invalid={!customRangeValid}
              aria-label={copy.dateFrom}
              onChange={(event) => {
                if (event.target.value) setFrom(event.target.value);
              }}
            />
          </label>
          <label className="grid min-w-40 gap-1.5 text-xs font-medium text-muted-foreground">
            {copy.dateTo}
            <Input
              type="date"
              value={to}
              min={from}
              max={today}
              aria-invalid={!customRangeValid}
              aria-label={copy.dateTo}
              onChange={(event) => {
                if (event.target.value) setTo(event.target.value);
              }}
            />
          </label>
          <p className="pb-1 text-xs text-muted-foreground">{copy.statisticsMaxRange}</p>
        </div>
      ) : null}

      {error && (
        <div
          className="flex items-center justify-between gap-3 rounded-lg border border-border p-3 text-sm"
          role="alert"
        >
          {error}
          <Button type="button" variant="outline" size="sm" onClick={() => setReload(reload + 1)}>
            {copy.retryLoad}
          </Button>
        </div>
      )}
      {!customRangeValid ? (
        <p role="status" className="text-sm text-muted-foreground">
          {copy.statisticsChooseValidRange}
        </p>
      ) : snapshot ? (
        snapshot.data.dictations > 0 || snapshot.data.apiRequests > 0 ? (
          <StatisticsDashboard
            data={snapshot.data}
            rangeDescription={rangeDescription}
            copy={copy}
          />
        ) : (
          <Card>
            <CardContent className="grid min-h-48 place-items-center text-sm text-muted-foreground">
              {copy.statisticsEmpty}
            </CardContent>
          </Card>
        )
      ) : (
        !error && (
          <p role="status" className="text-sm text-muted-foreground">
            {copy.statisticsLoading}
          </p>
        )
      )}
    </section>
  );
}
