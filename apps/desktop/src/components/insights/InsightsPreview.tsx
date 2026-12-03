const BARS = [38, 52, 44, 66, 58, 74, 62, 82] as const;
const RAMP = [
  "var(--chart-1)",
  "var(--chart-2)",
  "var(--chart-3)",
  "var(--chart-4)",
  "var(--chart-5)",
] as const;

/**
 * Illustrative artwork only, and deliberately inert: it carries no user value and no query, so a
 * locked page can never leak the data it stands in front of (Insights IG-7).
 */
export function InsightsPreview() {
  return (
    <div
      aria-hidden="true"
      data-testid="insights-locked-preview"
      className="rounded-2xl bg-card/60 p-card-pad opacity-70"
    >
      <svg viewBox="0 0 320 100" className="h-28 w-full" role="presentation" focusable="false">
        {BARS.map((height, index) => (
          <rect
            key={index}
            x={8 + index * 38}
            y={96 - height}
            width={26}
            height={height}
            rx={4}
            fill={RAMP[index % RAMP.length]}
            opacity={0.55}
          />
        ))}
        <polyline
          points={BARS.map((height, index) => `${21 + index * 38},${92 - height}`).join(" ")}
          fill="none"
          stroke="var(--chart-1)"
          strokeWidth={2}
        />
      </svg>
    </div>
  );
}
