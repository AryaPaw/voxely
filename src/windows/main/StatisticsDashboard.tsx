import { useState } from "react";
import { AudioLines, ChartColumn, Coins, Timer, type LucideIcon } from "lucide-react";
import { Bar, BarChart, CartesianGrid, XAxis, YAxis } from "recharts";
import { Button } from "../../components/ui/button";
import { Card, CardContent } from "../../components/ui/card";
import { ChartContainer, ChartTooltip, ChartTooltipContent } from "../../components/ui/chart";
import type { UsageStatistics } from "../../lib/api";
import type { Messages } from "../../lib/i18n";
import { formatCost, formatDay, formatDuration, formatNumber } from "./statistics-format";

type Metric = "apiRequests" | "reportedCostUsd" | "estimatedOpenaiCostUsd";

export function StatisticsDashboard({
  data,
  rangeDescription,
  copy,
}: {
  data: UsageStatistics;
  rangeDescription: string;
  copy: Messages;
}) {
  const [selected, setSelected] = useState<Metric>("apiRequests");
  const locale = copy.dateLocale;
  const hasConfirmed = data.models.some((model) => model.hasReportedCost);
  const estimatedCost = data.estimatedOpenaiCostUsd;
  const hasEstimate = estimatedCost !== null;
  const metrics: { key: Metric; label: string; detail: string; value: string; icon: LucideIcon }[] =
    [
      {
        key: "apiRequests",
        label: copy.statisticsMetricRequests,
        detail: copy.statisticsRequestsHint,
        value: formatNumber(data.apiRequests, locale),
        icon: ChartColumn,
      },
    ];
  if (hasConfirmed)
    metrics.push({
      key: "reportedCostUsd",
      label: copy.statisticsMetricCost,
      detail: copy.statisticsCostHint,
      value: formatCost(data.reportedCostUsd, locale),
      icon: Coins,
    });
  if (hasEstimate)
    metrics.push({
      key: "estimatedOpenaiCostUsd",
      label: copy.statisticsMetricOpenAiEstimate,
      detail: copy.statisticsOpenAiEstimateHint,
      value: formatCost(estimatedCost, locale),
      icon: Timer,
    });
  const activeMetric = metrics.find((item) => item.key === selected) ?? metrics[0];
  const metric = activeMetric.key;
  const currencyMetric = metric !== "apiRequests";
  const unit = currencyMetric ? copy.statisticsChartUnitCost : copy.statisticsChartUnitRequests;
  const points = data.daily.map((point) => ({
    ...point,
    reportedCostUsd: point.hasReportedCost ? point.reportedCostUsd : null,
  }));
  const chartHasValues = currencyMetric
    ? points.some((point) => point[metric] !== null)
    : data.apiRequests > 0;
  const formatValue = (value: number) =>
    currencyMetric ? formatCost(value, locale) : formatNumber(value, locale);
  const axisFormatter = new Intl.NumberFormat(locale, {
    maximumFractionDigits: currencyMetric ? 6 : 0,
  });
  const chartConfig = { value: { label: activeMetric.label, color: "var(--chart-1)" } };

  return (
    <>
      <Card className="@container min-w-0 gap-0 py-0" aria-labelledby="usage-chart-title">
        <div
          className="grid auto-cols-fr grid-flow-col divide-x divide-border border-b border-border"
          role="group"
          aria-label={copy.statisticsChartMetric}
        >
          {metrics.map(({ key, label, value, icon: Icon }) => {
            const content = (
              <>
                <span className="flex items-center gap-1.5 text-xs font-medium leading-tight text-muted-foreground">
                  <Icon className="size-3.5 shrink-0" aria-hidden="true" />
                  {label}
                </span>
                <span className="text-lg font-semibold leading-tight tracking-tight tabular-nums @min-[34rem]:text-2xl">
                  {value}
                </span>
              </>
            );
            return metrics.length === 1 ? (
              <div key={key} className="flex min-w-0 flex-col gap-1.5 px-4 py-3">
                {content}
              </div>
            ) : (
              <Button
                key={key}
                type="button"
                variant="ghost"
                aria-label={label}
                aria-description={value}
                aria-controls="usage-plot"
                aria-pressed={key === metric}
                className="relative h-auto min-w-0 flex-col items-start justify-between gap-1.5 rounded-none border-0 px-3 py-3 text-left whitespace-normal focus-visible:-outline-offset-2 focus-visible:outline-2 focus-visible:outline-ring aria-pressed:bg-muted/50 aria-pressed:after:absolute aria-pressed:after:inset-x-3 aria-pressed:after:bottom-0 aria-pressed:after:h-0.5 aria-pressed:after:bg-primary @min-[34rem]:px-4"
                onClick={() => setSelected(key)}
              >
                {content}
              </Button>
            );
          })}
        </div>
        <div id="usage-plot">
          <div className="px-4 pt-3">
            <h2 id="usage-chart-title" className="text-sm font-semibold">
              {unit}
            </h2>
            <p className="text-xs text-muted-foreground">{activeMetric.detail}</p>
          </div>
          {chartHasValues ? (
            <CardContent className="px-2 pb-2 pt-2">
              <ChartContainer
                config={chartConfig}
                className="h-44 w-full aspect-auto @min-[38rem]:h-48"
                role="img"
                aria-label={`${activeMetric.label}, ${unit}, ${rangeDescription}`}
              >
                <BarChart data={points} margin={{ top: 8, right: 12, left: 4, bottom: 0 }}>
                  <CartesianGrid vertical={false} stroke="var(--border)" strokeDasharray="3 3" />
                  <XAxis
                    dataKey="date"
                    tick={{ fill: "var(--muted-foreground)" }}
                    tickLine={false}
                    axisLine={false}
                    tickMargin={10}
                    minTickGap={26}
                    interval="preserveStartEnd"
                    tickFormatter={(value: string) => formatDay(value, copy.dateLocale)}
                  />
                  <YAxis
                    width={currencyMetric ? 65 : 36}
                    tick={{ fill: "var(--muted-foreground)" }}
                    tickLine={false}
                    axisLine={false}
                    tickMargin={8}
                    allowDecimals={currencyMetric}
                    domain={[0, "auto"]}
                    tickFormatter={axisFormatter.format}
                  />
                  <ChartTooltip
                    cursor={{ fill: "var(--muted)", opacity: 0.45 }}
                    content={
                      <ChartTooltipContent
                        labelFormatter={(value) => formatDay(String(value), copy.dateLocale, true)}
                        formatter={(value) => (
                          <span className="font-mono tabular-nums">
                            {formatValue(Number(value))}
                          </span>
                        )}
                      />
                    }
                  />
                  <Bar
                    dataKey={metric}
                    fill="var(--color-value)"
                    radius={[5, 5, 0, 0]}
                    maxBarSize={30}
                    isAnimationActive={false}
                  />
                </BarChart>
              </ChartContainer>
            </CardContent>
          ) : (
            <CardContent className="grid h-48 place-items-center px-6 text-center text-sm text-muted-foreground">
              {copy.statisticsMetricEmpty}
            </CardContent>
          )}
          <details className="border-t border-border px-4 py-2.5">
            <summary className="w-fit cursor-pointer text-xs font-medium text-muted-foreground outline-none focus-visible:ring-3 focus-visible:ring-ring/50">
              {copy.statisticsChartData}
            </summary>
            <div className="mt-3 max-h-72 overflow-auto">
              <table
                className="w-full border-collapse text-left text-sm"
                aria-label={`${activeMetric.label} – ${rangeDescription}`}
              >
                <thead className="sticky top-0 bg-card text-xs text-muted-foreground">
                  <tr>
                    <th scope="col" className="px-2 py-2 font-medium">
                      {copy.statisticsChartDate}
                    </th>
                    <th scope="col" className="px-2 py-2 text-right font-medium">
                      {activeMetric.label}
                    </th>
                  </tr>
                </thead>
                <tbody className="divide-y divide-border">
                  {points.map((point) => (
                    <tr key={point.date}>
                      <th scope="row" className="px-2 py-2 font-normal">
                        {formatDay(point.date, copy.dateLocale, true)}
                      </th>
                      <td className="px-2 py-2 text-right font-mono tabular-nums">
                        {point[metric] == null
                          ? copy.statisticsCostUnavailable
                          : formatValue(point[metric])}
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          </details>
        </div>
      </Card>

      <ModelUsage data={data} copy={copy} hasConfirmed={hasConfirmed} hasEstimate={hasEstimate} />
      <RecordingTime data={data} copy={copy} />
    </>
  );
}

function ModelUsage({
  data,
  copy,
  hasConfirmed,
  hasEstimate,
}: {
  data: UsageStatistics;
  copy: Messages;
  hasConfirmed: boolean;
  hasEstimate: boolean;
}) {
  const models = [...data.models].sort(
    (a, b) => b.apiRequests - a.apiRequests || a.model.localeCompare(b.model, copy.dateLocale),
  );
  return (
    <section aria-labelledby="usage-models-title" className="space-y-2">
      <h2 id="usage-models-title" className="text-base font-semibold">
        {copy.statisticsModels}
      </h2>
      <Card className="gap-0 py-0">
        <div className="overflow-x-auto">
          <table
            className="w-full text-left text-sm [&_td]:px-3 [&_td]:py-2.5 [&_th]:px-3 [&_th]:py-2.5"
            aria-labelledby="usage-models-title"
          >
            <thead className="border-b border-border bg-muted/35 text-xs leading-tight text-muted-foreground">
              <tr>
                <th scope="col" className="font-medium">
                  {copy.statisticsModel}
                </th>
                <th scope="col" className="text-right font-medium">
                  {copy.statisticsModelRequests}
                </th>
                {hasConfirmed && (
                  <th scope="col" className="text-right font-medium">
                    {copy.statisticsModelCost}
                  </th>
                )}
                {hasEstimate && (
                  <th scope="col" className="text-right font-medium">
                    {copy.statisticsModelEstimatedCost}
                  </th>
                )}
              </tr>
            </thead>
            <tbody className="divide-y divide-border">
              {models.map((model) => (
                <tr key={model.model}>
                  <th scope="row" className="font-medium [overflow-wrap:anywhere]">
                    {model.model}
                  </th>
                  <td className="text-right tabular-nums">
                    {formatNumber(model.apiRequests, copy.dateLocale)}
                  </td>
                  {hasConfirmed && (
                    <td className="text-right tabular-nums">
                      {model.hasReportedCost ? (
                        formatCost(model.reportedCostUsd, copy.dateLocale)
                      ) : (
                        <MissingValue copy={copy} />
                      )}
                      {model.unpricedAttempts > 0 && (
                        <small className="block text-xs text-muted-foreground">
                          {copy.statisticsModelPartialCost.replace(
                            "{count}",
                            formatNumber(model.unpricedAttempts, copy.dateLocale),
                          )}
                        </small>
                      )}
                    </td>
                  )}
                  {hasEstimate && (
                    <td className="text-right tabular-nums">
                      {model.estimatedOpenaiCostUsd === null ? (
                        <MissingValue copy={copy} />
                      ) : (
                        formatCost(model.estimatedOpenaiCostUsd, copy.dateLocale)
                      )}
                    </td>
                  )}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
        {data.unpricedAttempts > 0 && (
          <p className="border-t border-border px-3 py-2 text-xs text-muted-foreground">
            {copy.statisticsIncomplete.replace(
              "{count}",
              formatNumber(data.unpricedAttempts, copy.dateLocale),
            )}
          </p>
        )}
      </Card>
    </section>
  );
}

function MissingValue({ copy }: { copy: Messages }) {
  return (
    <span className="text-muted-foreground" title={copy.statisticsCostUnavailable}>
      <span aria-hidden="true">–</span>
      <span className="sr-only">{copy.statisticsCostUnavailable}</span>
    </span>
  );
}

function RecordingTime({ data, copy }: { data: UsageStatistics; copy: Messages }) {
  const locale = copy.dateLocale;
  const savings =
    data.measuredAudioDurationMs > 0 ? data.trimmedDurationMs / data.measuredAudioDurationMs : 0;
  return (
    <section className="space-y-2" aria-labelledby="usage-audio-title">
      <h2 id="usage-audio-title" className="flex items-center gap-2 text-base font-semibold">
        <AudioLines className="size-4 text-muted-foreground" aria-hidden="true" />
        {copy.statisticsRecordingTime}
      </h2>
      <Card className="gap-0 py-0">
        <dl className="grid grid-cols-2 divide-x divide-border">
          <div className="px-4 py-3">
            <dt className="text-xs text-muted-foreground">{copy.statisticsAudio}</dt>
            <dd className="mt-1 font-semibold tabular-nums">
              {formatDuration(data.audioDurationMs, copy, locale)}
            </dd>
          </div>
          <div className="px-4 py-3">
            <dt className="text-xs text-muted-foreground">{copy.statisticsTrimmed}</dt>
            <dd className="mt-1 font-semibold tabular-nums">
              {data.measuredDictations > 0
                ? `${formatDuration(data.trimmedDurationMs, copy, locale)} (${new Intl.NumberFormat(locale, { style: "percent", minimumFractionDigits: 1, maximumFractionDigits: 1 }).format(savings)})`
                : copy.statisticsTrimmedUnknown}
            </dd>
          </div>
        </dl>
        {data.measuredDictations > 0 && (
          <p className="border-t border-border px-4 py-2 text-xs text-muted-foreground">
            {copy.statisticsTrimmedCoverage
              .replace("{known}", formatNumber(data.measuredDictations, locale))
              .replace("{total}", formatNumber(data.dictations, locale))}
          </p>
        )}
      </Card>
    </section>
  );
}
