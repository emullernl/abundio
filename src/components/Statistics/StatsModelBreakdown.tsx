import type { ModelUsage } from "../../lib/ipc";
import { SectionTitle } from "./StatsActivityChart";
import { formatCompactCount, formatCount } from "./statsCompute";

/** Tokens per model, largest first, of the Turns the filter leaves. Not a
 *  filter itself: one Turn can use several models. */
export function StatsModelBreakdown({ models }: { models: ModelUsage[] }) {
	const size = (m: ModelUsage) => m.tokensIn + m.tokensOut;
	const total = models.reduce((sum, m) => sum + size(m), 0);

	return (
		<section style={{ display: "flex", flexDirection: "column", gap: 12 }}>
			<SectionTitle>By model</SectionTitle>
			<div
				style={{
					border: "1px solid var(--border)",
					borderRadius: 8,
					backgroundColor: "var(--bg-secondary)",
					padding: 14,
					display: "flex",
					flexDirection: "column",
					gap: 11,
				}}
			>
				{models.length === 0 ? (
					<div
						style={{
							color: "var(--fg-secondary)",
							fontSize: 12,
							padding: "8px 0",
						}}
					>
						No measured tokens in this range
					</div>
				) : (
					models.map((m) => {
						const share = total ? (size(m) / total) * 100 : 0;
						return (
							<div
								key={m.model}
								title={`${m.model}\n${formatCount(m.tokensIn)} in, ${formatCount(m.tokensOut)} out, ${formatCount(m.tokensCached)} cached · ${formatCount(m.turnCount)} turn${m.turnCount === 1 ? "" : "s"}`}
								style={{ display: "flex", flexDirection: "column", gap: 4 }}
							>
								<span
									style={{
										display: "flex",
										justifyContent: "space-between",
										fontSize: 12,
										gap: 8,
									}}
								>
									<span
										className="truncate"
										style={{ color: "var(--fg-primary)" }}
									>
										{m.model}
									</span>
									<span
										style={{
											color: "var(--fg-primary)",
											fontFamily: "var(--font-mono)",
											fontSize: 11,
										}}
									>
										{share > 0 && share < 1 ? "<1" : Math.round(share)}%
									</span>
								</span>
								<span
									style={{
										color: "var(--fg-secondary)",
										fontFamily: "var(--font-mono)",
										fontSize: 11,
										fontVariantNumeric: "tabular-nums",
									}}
								>
									{formatCompactCount(m.tokensIn)} in ·{" "}
									{formatCompactCount(m.tokensOut)} out ·{" "}
									{formatCompactCount(m.tokensCached)} cached
								</span>
								<span
									style={{
										display: "block",
										height: 6,
										borderRadius: 3,
										backgroundColor: "var(--bg-tertiary)",
										overflow: "hidden",
									}}
								>
									<span
										className="stats-bar-grow-x"
										style={{
											display: "block",
											height: "100%",
											width: `${share}%`,
											minWidth: share > 0 ? 3 : 0,
											borderRadius: 3,
											backgroundColor: "var(--accent)",
										}}
									/>
								</span>
							</div>
						);
					})
				)}
			</div>
		</section>
	);
}
