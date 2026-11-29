import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import process from "node:process";
import { api, type UsageStatistics } from "../../lib/api";
import { messagesFor } from "../../lib/i18n";
import { StatisticsPane } from "./StatisticsPane";

const historyEvents = vi.hoisted(() => ({ listen: vi.fn(), stop: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: historyEvents.listen }));
vi.mock("../../lib/api", () => ({ api: { usageStatistics: vi.fn() } }));
vi.mock("recharts", async () => {
  const { createElement, Fragment } = await import("react");
  const wrapper = (name: string) =>
    function MockChartPrimitive({
      children,
      data,
      dataKey,
      tickFormatter,
      width,
    }: {
      children?: ReactNode;
      data?: unknown[];
      dataKey?: string;
      tickFormatter?: (value: number) => string;
      width?: number;
    }) {
      return createElement(
        "div",
        {
          "data-chart-component": name,
          "data-chart-data-key": dataKey,
          "data-chart-point-count": data?.length,
          "data-chart-width": width,
          "data-chart-tick-labels":
            name === "YAxis" && tickFormatter
              ? [0, 0.00004, 0.00008].map(tickFormatter).join("|")
              : undefined,
        },
        createElement(Fragment, null, children),
      );
    };
  return {
    Bar: wrapper("Bar"),
    BarChart: wrapper("BarChart"),
    CartesianGrid: () => null,
    Legend: () => null,
    ResponsiveContainer: wrapper("ResponsiveContainer"),
    Tooltip: () => null,
    XAxis: wrapper("XAxis"),
    YAxis: wrapper("YAxis"),
  };
});

const sample: UsageStatistics = {
  dictations: 1_234,
  completed: 1,
  failed: 1,
  interrupted: 99,
  apiRequests: 3,
  reportedCostUsd: 0.125,
  estimatedOpenaiCostUsd: null,
  unpricedAttempts: 3,
  audioDurationMs: 125_000,
  trimmedDurationMs: 25_000,
  measuredAudioDurationMs: 100_000,
  measuredDictations: 2,
  daily: [
    {
      date: "2026-10-02",
      dictations: 1_234,
      apiRequests: 3,
      reportedCostUsd: 0.125,
      hasReportedCost: true,
      estimatedOpenaiCostUsd: null,
    },
  ],
  models: [
    {
      model: "vendor/model-a",
      dictations: 2,
      apiRequests: 3,
      reportedCostUsd: 0.125,
      hasReportedCost: true,
      estimatedOpenaiCostUsd: null,
      unpricedAttempts: 1,
    },
    {
      model: "vendor/model-b",
      dictations: 1,
      apiRequests: 2,
      reportedCostUsd: 0,
      hasReportedCost: false,
      estimatedOpenaiCostUsd: null,
      unpricedAttempts: 2,
    },
  ],
};

function localDateOffset(days: number) {
  const date = new Date();
  date.setHours(0, 0, 0, 0);
  date.setDate(date.getDate() + days);
  return date;
}

function inputDate(date: Date) {
  return `${date.getFullYear()}-${String(date.getMonth() + 1).padStart(2, "0")}-${String(date.getDate()).padStart(2, "0")}`;
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((resolvePromise, rejectPromise) => {
    resolve = resolvePromise;
    reject = rejectPromise;
  });
  return { promise, resolve, reject };
}

afterEach(cleanup);
beforeEach(() => {
  vi.mocked(api.usageStatistics).mockReset();
  historyEvents.listen.mockReset().mockResolvedValue(historyEvents.stop);
  historyEvents.stop.mockReset();
});

describe("StatisticsPane", () => {
  it("shows locale-formatted aggregates, partial model costs and accessible daily values", async () => {
    const requests = 1_234;
    vi.mocked(api.usageStatistics).mockResolvedValue({
      ...sample,
      apiRequests: requests,
      daily: sample.daily.map((point) => ({ ...point, apiRequests: requests })),
    });
    const copy = messagesFor("ru");
    render(<StatisticsPane copy={copy} />);

    expect(await screen.findByText("vendor/model-a")).toBeInTheDocument();
    const formattedRequests = new Intl.NumberFormat(copy.dateLocale).format(requests);
    const normalizeLocaleNumber = (value: string) => value.replace(/\s/gu, "");
    expect(
      screen.getAllByText(
        (text) => normalizeLocaleNumber(text) === normalizeLocaleNumber(formattedRequests),
      ),
    ).toHaveLength(2);
    const formattedCost = new Intl.NumberFormat(copy.dateLocale, {
      style: "currency",
      currency: "USD",
      currencyDisplay: "narrowSymbol",
      minimumFractionDigits: 2,
      maximumFractionDigits: 6,
    }).format(0.125);
    expect(
      screen.getByText(
        (text) => normalizeLocaleNumber(text) === normalizeLocaleNumber(formattedCost),
      ),
    ).toBeInTheDocument();
    const costSummary = screen.getByRole("button", { name: copy.statisticsMetricCost });
    expect(within(costSummary).getByText(/0,13\s*\$/)).toBeInTheDocument();
    const requestsSummary = screen.getByRole("button", { name: copy.statisticsMetricRequests });
    expect(
      within(requestsSummary).getByText(
        (text) => normalizeLocaleNumber(text) === normalizeLocaleNumber(formattedRequests),
      ),
    ).toBeInTheDocument();
    const audioSummary = screen
      .getByText(copy.statisticsAudio)
      .closest('[data-slot="card"]') as HTMLElement;
    expect(within(audioSummary).getByText(`2 ${copy.durationMinutes}`)).toBeInTheDocument();
    expect(screen.queryByText("Успешность")).not.toBeInTheDocument();
    expect(screen.queryByText("Success rate")).not.toBeInTheDocument();
    expect(screen.getByText(copy.statisticsIncomplete.replace("{count}", "3"))).toBeInTheDocument();
    expect(screen.getByText("Без цены: 1")).toBeInTheDocument();
    expect(screen.getByText("Без цены: 2")).toBeInTheDocument();
    expect(screen.getByText("API-запросов в день")).toBeInTheDocument();
    expect(screen.getByRole("img").querySelector('[data-chart-component="Bar"]')).toHaveAttribute(
      "data-chart-data-key",
      "apiRequests",
    );

    fireEvent.click(screen.getByText(copy.statisticsChartData));
    const dailyTable = screen.getByRole("table", { name: /API-запросы/ });
    expect(
      within(dailyTable).getByRole("columnheader", { name: copy.statisticsChartDate }),
    ).toBeInTheDocument();
    expect(
      within(dailyTable).getByText(
        (text) => normalizeLocaleNumber(text) === normalizeLocaleNumber(formattedRequests),
      ),
    ).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: copy.statisticsMetricRequests }));
    expect(screen.getByRole("img", { name: /API-запросы/ })).toBeInTheDocument();
    expect(screen.getByText("API-запросов в день")).toBeInTheDocument();
    expect(screen.getByRole("img").querySelector('[data-chart-component="Bar"]')).toHaveAttribute(
      "data-chart-data-key",
      "apiRequests",
    );
    expect(screen.getByRole("table", { name: /API-запросы/ })).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: copy.statisticsMetricCost }));
    expect(screen.getByRole("img", { name: /USD в день/ })).toBeInTheDocument();
    expect(screen.getByText("USD в день")).toBeInTheDocument();
    expect(screen.getByRole("img").querySelector('[data-chart-component="Bar"]')).toHaveAttribute(
      "data-chart-data-key",
      "reportedCostUsd",
    );
    expect(screen.getByRole("table", { name: /Подтверждённый расход/ })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: copy.statisticsMetricRequests }));
    expect(screen.getByRole("img").querySelector('[data-chart-component="Bar"]')).toHaveAttribute(
      "data-chart-data-key",
      "apiRequests",
    );
  });

  it.each(["ru", "en"] as const)(
    "shows only request counts across the %s dashboard",
    async (locale) => {
      vi.mocked(api.usageStatistics).mockResolvedValue(sample);
      const copy = messagesFor(locale);
      render(<StatisticsPane copy={copy} />);
      expect(await screen.findByText("vendor/model-a")).toBeInTheDocument();
      expect(screen.queryByText("Dictations")).not.toBeInTheDocument();
      expect(screen.queryByText("Диктовки")).not.toBeInTheDocument();
      const metrics = screen.getByRole("group", { name: copy.statisticsChartMetric });
      expect(
        within(metrics)
          .getAllByRole("button")
          .map((button) => button.getAttribute("aria-label")),
      ).toEqual([copy.statisticsMetricRequests, copy.statisticsMetricCost]);
      expect(
        within(metrics).getByRole("button", { name: copy.statisticsMetricRequests }),
      ).toHaveAttribute("aria-pressed", "true");
      const models = screen.getByText("vendor/model-a").closest("table")!;
      expect(
        within(models)
          .getAllByRole("columnheader")
          .map((header) => header.textContent),
      ).toEqual([copy.statisticsModel, copy.statisticsModelRequests, copy.statisticsModelCost]);
      expect(screen.getByRole("region", { name: copy.statisticsRecordingTime })).toContainElement(
        screen.getByText(copy.statisticsTrimmed),
      );
      expect(
        screen.queryByRole("button", { name: copy.statisticsMetricOpenAiEstimate }),
      ).not.toBeInTheDocument();
    },
  );

  it("sends exact local-day bounds for presets and custom date ranges", async () => {
    vi.mocked(api.usageStatistics).mockResolvedValue(sample);
    const copy = messagesFor("en");
    render(<StatisticsPane copy={copy} />);

    const start30 = localDateOffset(-29).toISOString();
    const tomorrow = localDateOffset(1).toISOString();
    await waitFor(() => expect(api.usageStatistics).toHaveBeenLastCalledWith(start30, tomorrow));

    fireEvent.click(screen.getByRole("button", { name: "7 days" }));
    await waitFor(() =>
      expect(api.usageStatistics).toHaveBeenLastCalledWith(
        localDateOffset(-6).toISOString(),
        tomorrow,
      ),
    );

    fireEvent.click(screen.getByRole("button", { name: "Custom range" }));
    const fromDate = localDateOffset(-8);
    const toDate = localDateOffset(-5);
    fireEvent.change(screen.getByLabelText("From"), { target: { value: inputDate(fromDate) } });
    fireEvent.change(screen.getByLabelText("To"), { target: { value: inputDate(toDate) } });
    await waitFor(() =>
      expect(api.usageStatistics).toHaveBeenLastCalledWith(
        fromDate.toISOString(),
        localDateOffset(-4).toISOString(),
      ),
    );

    const ninetyDaysAgo = localDateOffset(-89);
    const today = localDateOffset(0);
    fireEvent.change(screen.getByLabelText("From"), {
      target: { value: inputDate(ninetyDaysAgo) },
    });
    fireEvent.change(screen.getByLabelText("To"), { target: { value: inputDate(today) } });
    await waitFor(() =>
      expect(api.usageStatistics).toHaveBeenLastCalledWith(
        ninetyDaysAgo.toISOString(),
        localDateOffset(1).toISOString(),
      ),
    );

    const callsAfterMaximumRange = vi.mocked(api.usageStatistics).mock.calls.length;
    fireEvent.change(screen.getByLabelText("From"), {
      target: { value: inputDate(localDateOffset(-90)) },
    });
    await waitFor(() =>
      expect(screen.getAllByText(messagesFor("en").statisticsChooseValidRange)).not.toHaveLength(0),
    );
    expect(api.usageStatistics).toHaveBeenCalledTimes(callsAfterMaximumRange);
    expect(screen.getByText(/Choose a range up to 90 days/)).toBeInTheDocument();
  });

  it.each(["From", "To"])(
    "handles clearing the %s date without requesting an invalid range",
    async (label) => {
      vi.mocked(api.usageStatistics).mockResolvedValue(sample);
      const copy = messagesFor("en");
      render(<StatisticsPane copy={copy} />);
      await waitFor(() => expect(api.usageStatistics).toHaveBeenCalledTimes(1));
      fireEvent.click(screen.getByRole("button", { name: "Custom range" }));
      await waitFor(() =>
        expect(screen.getByRole("region", { name: copy.statisticsTitle })).toHaveAttribute(
          "aria-busy",
          "false",
        ),
      );
      const previousCalls = vi.mocked(api.usageStatistics).mock.calls.length;
      const input = screen.getByLabelText(label) as HTMLInputElement;
      const previousValue = input.value;
      fireEvent.change(input, { target: { value: "" } });
      expect(input).toHaveValue(previousValue);
      expect(screen.queryAllByText(copy.statisticsChooseValidRange)).toHaveLength(0);
      expect(api.usageStatistics).toHaveBeenCalledTimes(previousCalls);
    },
  );

  it.each(["From", "To"])("recovers from an out-of-bounds year in %s", async (field) => {
    vi.mocked(api.usageStatistics).mockResolvedValue(sample);
    const copy = messagesFor("en");
    render(<StatisticsPane copy={copy} />);
    fireEvent.click(screen.getByRole("button", { name: copy.statisticsCustom }));
    await screen.findByText("vendor/model-a");
    const calls = vi.mocked(api.usageStatistics).mock.calls.length;
    fireEvent.change(screen.getByLabelText(field), { target: { value: "999999-01-01" } });
    expect(screen.getByText(copy.statisticsChooseValidRange)).toBeInTheDocument();
    expect(api.usageStatistics).toHaveBeenCalledTimes(calls);
    fireEvent.click(screen.getByRole("button", { name: copy.statisticsDays7 }));
    expect(await screen.findByText("vendor/model-a")).toBeInTheDocument();
  });

  it.each([7, 30, 90])("loads the %i-day preset after an invalid custom range", async (days) => {
    vi.mocked(api.usageStatistics).mockResolvedValue(sample);
    render(<StatisticsPane copy={messagesFor("en")} />);
    await waitFor(() => expect(api.usageStatistics).toHaveBeenCalledTimes(1));
    fireEvent.click(screen.getByRole("button", { name: "Custom range" }));
    fireEvent.change(screen.getByLabelText("To"), {
      target: { value: inputDate(localDateOffset(-40)) },
    });
    expect(
      screen.getAllByText(messagesFor("en").statisticsChooseValidRange).length,
    ).toBeGreaterThan(0);
    const previousCalls = vi.mocked(api.usageStatistics).mock.calls.length;
    fireEvent.click(screen.getByRole("button", { name: `${days} days` }));
    await waitFor(() => expect(api.usageStatistics).toHaveBeenCalledTimes(previousCalls + 1));
    expect(api.usageStatistics).toHaveBeenLastCalledWith(
      localDateOffset(-(days - 1)).toISOString(),
      localDateOffset(1).toISOString(),
    );
    await waitFor(() =>
      expect(screen.queryAllByText(messagesFor("en").statisticsChooseValidRange)).toHaveLength(0),
    );
  });

  it("keeps the current dashboard in place while a newly selected timeframe loads", async () => {
    const nextPeriod = deferred<typeof sample>();
    vi.mocked(api.usageStatistics)
      .mockResolvedValueOnce(sample)
      .mockReturnValueOnce(nextPeriod.promise);
    const copy = messagesFor("en");
    render(<StatisticsPane copy={copy} />);

    const formattedDay = (date: Date, withYear = false) =>
      new Intl.DateTimeFormat(copy.dateLocale, {
        day: "numeric",
        month: "short",
        ...(withYear ? { year: "numeric" } : {}),
      }).format(date);
    const initialRange = [
      formattedDay(localDateOffset(-29)),
      " – ",
      formattedDay(localDateOffset(0), true),
    ].join("");
    const nextRange = [
      formattedDay(localDateOffset(-6)),
      " – ",
      formattedDay(localDateOffset(0), true),
    ].join("");
    const existingModel = await screen.findByText("vendor/model-a");
    const dashboard = screen.getByRole("region", { name: copy.statisticsTitle });
    const chart = dashboard.querySelector('[data-slot="chart"]');
    expect(chart).not.toBeNull();
    expect(dashboard).toHaveAttribute("aria-busy", "false");
    expect(screen.getByText(initialRange)).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "7 days" }));
    await waitFor(() => expect(api.usageStatistics).toHaveBeenCalledTimes(2));

    expect(dashboard).toHaveAttribute("aria-busy", "true");
    expect(dashboard.querySelector('[data-slot="chart"]')).toBe(chart);
    expect(screen.getByText("vendor/model-a")).toBe(existingModel);
    expect(screen.getByRole("status")).toHaveTextContent(copy.statisticsLoading);
    expect(screen.getByText(initialRange)).toBeInTheDocument();

    await act(async () => {
      nextPeriod.resolve({ ...sample, apiRequests: 222 });
      await nextPeriod.promise;
    });

    expect(screen.getByText("222")).toBeInTheDocument();
    expect(dashboard).toHaveAttribute("aria-busy", "false");
    expect(dashboard.querySelector('[data-slot="chart"]')).toBe(chart);
    expect(screen.queryByText(copy.statisticsLoading)).not.toBeInTheDocument();
    expect(screen.getByText(nextRange)).toBeInTheDocument();
    expect(screen.queryByText(initialRange)).not.toBeInTheDocument();
  });

  it("uses the actual local-day duration across a daylight-saving transition", async () => {
    const previousTimezone = process.env.TZ;
    process.env.TZ = "America/New_York";
    vi.useFakeTimers();
    vi.setSystemTime(new Date("2026-03-08T12:00:00-04:00"));
    try {
      vi.mocked(api.usageStatistics).mockResolvedValue(sample);
      render(<StatisticsPane copy={messagesFor("en")} />);
      fireEvent.click(screen.getByRole("button", { name: "Custom range" }));
      fireEvent.change(screen.getByLabelText("From"), { target: { value: "2026-03-08" } });
      fireEvent.change(screen.getByLabelText("To"), { target: { value: "2026-03-08" } });
      await vi.waitFor(() =>
        expect(api.usageStatistics).toHaveBeenLastCalledWith(
          "2026-03-08T05:00:00.000Z",
          "2026-03-09T04:00:00.000Z",
        ),
      );
    } finally {
      cleanup();
      vi.useRealTimers();
      if (previousTimezone === undefined) delete process.env.TZ;
      else process.env.TZ = previousTimezone;
    }
  });

  it("stops the history-change subscription when unmounted", async () => {
    vi.mocked(api.usageStatistics).mockResolvedValue(sample);
    const { unmount } = render(<StatisticsPane copy={messagesFor("en")} />);
    await waitFor(() => expect(historyEvents.listen).toHaveBeenCalledOnce());
    unmount();
    expect(historyEvents.stop).toHaveBeenCalledOnce();
  });

  it("stops a history subscription that resolves after unmount", async () => {
    const subscription = deferred<() => void>();
    historyEvents.listen.mockReturnValueOnce(subscription.promise);
    vi.mocked(api.usageStatistics).mockResolvedValue(sample);
    const { unmount } = render(<StatisticsPane copy={messagesFor("en")} />);
    expect(historyEvents.listen).toHaveBeenCalledOnce();
    unmount();
    subscription.resolve(historyEvents.stop);
    await waitFor(() => expect(historyEvents.stop).toHaveBeenCalledOnce());
  });

  it("refreshes the aggregates after history changes", async () => {
    vi.mocked(api.usageStatistics).mockResolvedValue(sample);
    render(<StatisticsPane copy={messagesFor("en")} />);
    await waitFor(() => expect(historyEvents.listen).toHaveBeenCalledOnce());
    const [, refresh] = historyEvents.listen.mock.calls[0] as [string, () => void];
    vi.mocked(api.usageStatistics).mockClear();

    refresh();

    await waitFor(() => expect(api.usageStatistics).toHaveBeenCalledOnce());
  });

  it("keeps the newest data when overlapping history refreshes resolve out of order", async () => {
    const initial = deferred<typeof sample>();
    const refreshed = deferred<typeof sample>();
    vi.mocked(api.usageStatistics)
      .mockReturnValueOnce(initial.promise)
      .mockReturnValueOnce(refreshed.promise);
    render(<StatisticsPane copy={messagesFor("en")} />);
    await waitFor(() => expect(historyEvents.listen).toHaveBeenCalledOnce());
    const [, refresh] = historyEvents.listen.mock.calls[0] as [string, () => void];
    refresh();
    await waitFor(() => expect(api.usageStatistics).toHaveBeenCalledTimes(2));

    refreshed.resolve({ ...sample, apiRequests: 222 });
    expect(await screen.findByText("222")).toBeInTheDocument();
    await act(async () => {
      initial.resolve(sample);
      await initial.promise;
    });
    expect(screen.getByText("222")).toBeInTheDocument();
  });

  it("does not show an error from an older refresh after the latest one succeeded", async () => {
    const initial = deferred<typeof sample>();
    const refreshed = deferred<typeof sample>();
    vi.mocked(api.usageStatistics)
      .mockReturnValueOnce(initial.promise)
      .mockReturnValueOnce(refreshed.promise);
    render(<StatisticsPane copy={messagesFor("en")} />);
    await waitFor(() => expect(historyEvents.listen).toHaveBeenCalledOnce());
    const [, refresh] = historyEvents.listen.mock.calls[0] as [string, () => void];
    refresh();
    await waitFor(() => expect(api.usageStatistics).toHaveBeenCalledTimes(2));

    refreshed.resolve(sample);
    expect(await screen.findByText("vendor/model-a")).toBeInTheDocument();
    await act(async () => {
      initial.reject(new Error("stale statistics failure"));
      await initial.promise.catch(() => undefined);
    });
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    expect(screen.queryByText("Success rate")).not.toBeInTheDocument();
  });

  it.each(["en", "ru"] as const)(
    "shows the OpenAI estimate across statistics in %s",
    async (locale) => {
      const estimatedOpenaiCostUsd = 0.001125;
      vi.mocked(api.usageStatistics).mockResolvedValue({
        ...sample,
        estimatedOpenaiCostUsd,
        daily: [
          { ...sample.daily[0], estimatedOpenaiCostUsd },
          { ...sample.daily[0], date: "2026-10-03" },
        ],
        models: [
          sample.models[0],
          { ...sample.models[1], model: "gpt-transcribe", estimatedOpenaiCostUsd },
        ],
      });
      const copy = messagesFor(locale);
      render(<StatisticsPane copy={copy} />);
      const estimate = await screen.findByRole("button", {
        name: copy.statisticsMetricOpenAiEstimate,
      });
      const yAxis = () => screen.getByRole("img").querySelector('[data-chart-component="YAxis"]');
      const axisWidth = yAxis()?.getAttribute("data-chart-width");
      expect(axisWidth).toMatch(/^\d+$/);
      const roundedEstimate = locale === "en" ? "$0.00" : "0,00 $";
      expect(within(estimate).getByText(roundedEstimate)).toBeInTheDocument();
      fireEvent.click(screen.getByRole("button", { name: copy.statisticsMetricCost }));
      expect(yAxis()).toHaveAttribute("data-chart-width", axisWidth);
      expect(screen.getByText(copy.statisticsCostHint)).toBeInTheDocument();
      expect(
        screen.getByText(copy.statisticsIncomplete.replace("{count}", "3")),
      ).toBeInTheDocument();
      const model = within(
        screen.getByRole("rowheader", { name: "gpt-transcribe" }).closest("tr")!,
      );
      expect(
        screen.getByRole("columnheader", { name: copy.statisticsModelEstimatedCost }),
      ).toBeInTheDocument();
      expect(model.getByText(/0[.,]001125/)).toBeInTheDocument();
      expect(model.getByText(copy.statisticsCostUnavailable)).toBeInTheDocument();
      expect(model.queryByText(/0[.,]000000/)).not.toBeInTheDocument();

      fireEvent.click(screen.getByRole("button", { name: copy.statisticsMetricOpenAiEstimate }));
      expect(yAxis()).toHaveAttribute("data-chart-width", axisWidth);
      expect(screen.getByText(copy.statisticsOpenAiEstimateHint)).toBeInTheDocument();
      const chart = screen.getByRole("img", {
        name: new RegExp(copy.statisticsMetricOpenAiEstimate),
      });
      expect(chart.querySelector('[data-chart-component="Bar"]')).toHaveAttribute(
        "data-chart-data-key",
        "estimatedOpenaiCostUsd",
      );
      const numberFormat = new Intl.NumberFormat(copy.dateLocale, { maximumFractionDigits: 6 });
      expect(chart.querySelector('[data-chart-component="YAxis"]')).toHaveAttribute(
        "data-chart-tick-labels",
        [0, 0.00004, 0.00008].map(numberFormat.format).join("|"),
      );
      fireEvent.click(screen.getByText(copy.statisticsChartData));
      const daily = within(
        screen.getByRole("table", { name: new RegExp(copy.statisticsMetricOpenAiEstimate) }),
      );
      expect(daily.getByText(/0[.,]001125/)).toBeInTheDocument();
      expect(daily.getByText(copy.statisticsCostUnavailable)).toBeInTheDocument();
    },
  );

  it("shows the metric-specific empty state and handles an API error", async () => {
    vi.mocked(api.usageStatistics).mockResolvedValue({
      ...sample,
      dictations: 0,
      completed: 0,
      failed: 0,
      apiRequests: 0,
      reportedCostUsd: 0,
      unpricedAttempts: 0,
      daily: [{ ...sample.daily[0], dictations: 0, apiRequests: 0, reportedCostUsd: 0 }],
      models: [],
    });
    const copy = messagesFor("en");
    render(<StatisticsPane copy={copy} />);
    expect(await screen.findByText(copy.statisticsEmpty)).toBeInTheDocument();
    expect(screen.queryByRole("img")).not.toBeInTheDocument();
    expect(screen.queryByRole("table")).not.toBeInTheDocument();

    vi.mocked(api.usageStatistics).mockRejectedValueOnce(new Error("statistics unavailable"));
    fireEvent.click(screen.getByRole("button", { name: "7 days" }));
    expect(await screen.findByRole("alert")).toBeInTheDocument();
    expect(screen.getByText(copy.statisticsEmpty)).toBeInTheDocument();
    vi.mocked(api.usageStatistics).mockResolvedValueOnce(sample);
    fireEvent.click(screen.getByRole("button", { name: copy.retryLoad }));
    expect(await screen.findByText("vendor/model-a")).toBeInTheDocument();
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
  });

  it("adapts to estimated-only, unknown-price and confirmed-free periods", async () => {
    const copy = messagesFor("en");
    const estimated = {
      ...sample,
      reportedCostUsd: 0,
      estimatedOpenaiCostUsd: 0.0126,
      daily: [
        {
          ...sample.daily[0],
          hasReportedCost: false,
          reportedCostUsd: 0,
          estimatedOpenaiCostUsd: 0.0126,
        },
      ],
      models: [{ ...sample.models[1], model: "gpt-transcribe", estimatedOpenaiCostUsd: 0.0126 }],
    };
    const query = vi.mocked(api.usageStatistics).mockResolvedValueOnce(estimated);
    render(<StatisticsPane copy={copy} />);
    fireEvent.click(
      await screen.findByRole("button", { name: copy.statisticsMetricOpenAiEstimate }),
    );
    expect(
      screen.queryByRole("columnheader", { name: copy.statisticsModelCost }),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: copy.statisticsMetricCost }),
    ).not.toBeInTheDocument();
    expect(screen.getByRole("img")).toHaveAccessibleName(/OpenAI estimate/);
    query.mockResolvedValueOnce({
      ...sample,
      reportedCostUsd: 0,
      models: [sample.models[1]],
      daily: [{ ...sample.daily[0], hasReportedCost: false, reportedCostUsd: 0 }],
    });
    fireEvent.click(screen.getByRole("button", { name: copy.statisticsDays7 }));
    await waitFor(() =>
      expect(
        screen.queryByRole("button", { name: copy.statisticsMetricOpenAiEstimate }),
      ).not.toBeInTheDocument(),
    );
    expect(screen.getByRole("img")).toHaveAccessibleName(/API requests/);
    expect(screen.getByRole("table", { name: copy.statisticsModels })).toHaveTextContent(
      copy.statisticsModelRequests,
    );
    expect(
      screen.queryByRole("columnheader", { name: copy.statisticsModelEstimatedCost }),
    ).not.toBeInTheDocument();
    query.mockResolvedValueOnce({
      ...sample,
      reportedCostUsd: 0,
      unpricedAttempts: 0,
      models: [{ ...sample.models[0], reportedCostUsd: 0, unpricedAttempts: 0 }],
      daily: [
        { ...sample.daily[0], reportedCostUsd: 0, hasReportedCost: true },
        { ...sample.daily[0], date: "2026-10-03", reportedCostUsd: 0, hasReportedCost: false },
      ],
    });
    fireEvent.click(screen.getByRole("button", { name: copy.statisticsDays90 }));
    fireEvent.click(await screen.findByRole("button", { name: copy.statisticsMetricCost }));
    expect(screen.getByRole("img")).toHaveAccessibleName(/Confirmed spend/);
    fireEvent.click(screen.getByText(copy.statisticsChartData));
    const daily = within(screen.getByRole("table", { name: /Confirmed spend/ }));
    expect(daily.getByText("$0.00")).toBeInTheDocument();
    expect(daily.getByText(copy.statisticsCostUnavailable)).toBeInTheDocument();
  });

  it("shows a recorded zero estimate as data", async () => {
    vi.mocked(api.usageStatistics).mockResolvedValue({
      ...sample,
      estimatedOpenaiCostUsd: 0,
      daily: [{ ...sample.daily[0], estimatedOpenaiCostUsd: 0 }],
    });
    const copy = messagesFor("en");
    render(<StatisticsPane copy={copy} />);
    fireEvent.click(
      await screen.findByRole("button", { name: copy.statisticsMetricOpenAiEstimate }),
    );
    expect(screen.getByRole("img", { name: /OpenAI estimate/ })).toBeInTheDocument();
    expect(screen.queryByText(copy.statisticsMetricEmpty)).not.toBeInTheDocument();
  });

  it("keeps the previous populated snapshot and range when a timeframe request fails", async () => {
    const failedPeriod = deferred<typeof sample>();
    vi.mocked(api.usageStatistics)
      .mockResolvedValueOnce(sample)
      .mockReturnValueOnce(failedPeriod.promise);
    const copy = messagesFor("en");
    render(<StatisticsPane copy={copy} />);

    const formatDay = (date: Date, withYear = false) =>
      new Intl.DateTimeFormat(copy.dateLocale, {
        day: "numeric",
        month: "short",
        ...(withYear ? { year: "numeric" } : {}),
      }).format(date);
    const initialRange = [
      formatDay(localDateOffset(-29)),
      " – ",
      formatDay(localDateOffset(0), true),
    ].join("");

    expect(await screen.findByText("vendor/model-a")).toBeInTheDocument();
    expect(screen.getByText(initialRange)).toBeInTheDocument();
    const requestsSummary = screen.getByRole("button", { name: copy.statisticsMetricRequests });
    expect(
      within(requestsSummary).getByText(
        new Intl.NumberFormat(copy.dateLocale).format(sample.apiRequests),
      ),
    ).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "7 days" }));
    await waitFor(() => expect(api.usageStatistics).toHaveBeenCalledTimes(2));
    await act(async () => {
      failedPeriod.reject(new Error("statistics unavailable"));
      await failedPeriod.promise.catch(() => undefined);
    });

    expect(await screen.findByRole("alert")).toBeInTheDocument();
    expect(screen.getByText("vendor/model-a")).toBeInTheDocument();
    expect(screen.getByText(initialRange)).toBeInTheDocument();
    expect(
      within(requestsSummary).getByText(
        new Intl.NumberFormat(copy.dateLocale).format(sample.apiRequests),
      ),
    ).toBeInTheDocument();
    expect(screen.getByRole("region", { name: copy.statisticsTitle })).toHaveAttribute(
      "aria-busy",
      "false",
    );
  });
  it("shows measured pause savings without treating older records as zero savings", async () => {
    vi.spyOn(api, "usageStatistics").mockResolvedValue(sample);
    const copy = messagesFor("en");
    render(<StatisticsPane copy={copy} />);
    expect(await screen.findByText("25 sec. (25.0%)")).toBeInTheDocument();
    expect(
      screen.getByText(
        copy.statisticsTrimmedCoverage.replace("{known}", "2").replace("{total}", "1,234"),
      ),
    ).toBeInTheDocument();
  });
  it("shows captured audio without inventing requests or costs", async () => {
    const copy = messagesFor("en");
    vi.mocked(api.usageStatistics).mockResolvedValue({
      ...sample,
      apiRequests: 0,
      reportedCostUsd: 0,
      unpricedAttempts: 0,
      audioDurationMs: 4_200_000,
      models: [{ ...sample.models[1], apiRequests: 0, unpricedAttempts: 0 }],
      daily: [{ ...sample.daily[0], apiRequests: 0, reportedCostUsd: 0, hasReportedCost: false }],
    });
    render(<StatisticsPane copy={copy} />);
    expect(await screen.findByText("1 hr 10 min.")).toBeInTheDocument();
    expect(screen.getByText(copy.statisticsMetricEmpty)).toBeInTheDocument();
    expect(screen.queryByText(copy.statisticsEmpty)).not.toBeInTheDocument();
  });
  it("distinguishes unknown measurements from known zero savings", async () => {
    const query = vi.spyOn(api, "usageStatistics").mockResolvedValue({
      ...sample,
      measuredDictations: 0,
      measuredAudioDurationMs: 0,
      trimmedDurationMs: 0,
    });
    const copy = messagesFor("en");
    render(<StatisticsPane copy={copy} />);
    expect(await screen.findByText(copy.statisticsTrimmedUnknown)).toBeInTheDocument();
    query.mockResolvedValue({
      ...sample,
      measuredDictations: 1,
      measuredAudioDurationMs: 0,
      trimmedDurationMs: 0,
    });
    fireEvent.click(screen.getByRole("button", { name: "7 days" }));
    expect(await screen.findByText("0 sec. (0.0%)")).toBeInTheDocument();
  });
});
