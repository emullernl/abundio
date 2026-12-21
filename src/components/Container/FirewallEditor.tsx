import { X } from "lucide-react";
import { useState } from "react";
import {
	addRule,
	agentSites,
	MODES,
	normalizeRule,
	PRESETS,
	parseException,
} from "../../lib/containerFirewall";
import type { Firewall, FirewallMode, HostException } from "../../lib/types";
import {
	paramTextInputStyle,
	secondaryButtonClass,
} from "../PromptActions/fieldStyles";

/**
 * Edit a **Container firewall** (ADR-0077): its mode, the sites of the list
 * that mode uses, the preset groups, and the **Host exceptions**. Every
 * change is handed to `onChange` at once; the Host checks it again and a
 * running container gets it straight away. Shared by Workspace settings ▸
 * Container and Settings ▸ Containers (the Host's default).
 */
export function FirewallEditor({
	firewall,
	agents,
	onChange,
	disabled,
}: {
	firewall: Firewall;
	/** The Agents switched on, whose own sites Allow list mode lets in. */
	agents: string[];
	onChange: (next: Firewall) => void;
	disabled?: boolean;
}) {
	const mode = MODES.find((m) => m.value === firewall.mode) ?? MODES[0];
	return (
		<div data-firewall-editor className="flex flex-col" style={{ gap: 14 }}>
			<div className="flex flex-col" style={{ gap: 6 }}>
				<ModeSwitch
					value={firewall.mode}
					disabled={disabled}
					onChange={(m) => onChange({ ...firewall, mode: m })}
				/>
				<span
					style={{
						fontSize: 11.5,
						lineHeight: 1.45,
						color: "var(--fg-secondary)",
					}}
				>
					{mode.hint}
				</span>
			</div>

			{firewall.mode === "block" && (
				<RuleList
					title="Blocked sites"
					empty="No sites blocked yet."
					rules={firewall.block}
					disabled={disabled}
					onChange={(block) => onChange({ ...firewall, block })}
				/>
			)}

			{firewall.mode === "allow" && (
				<>
					<RuleList
						title="Allowed sites"
						empty="Only the agents' own sites and the groups below."
						rules={firewall.allow}
						disabled={disabled}
						onChange={(allow) => onChange({ ...firewall, allow })}
					/>
					<div className="flex flex-col" style={{ gap: 6 }}>
						<span style={{ fontSize: 12, color: "var(--fg-primary)" }}>
							Also allow
						</span>
						<div
							className="flex flex-wrap"
							style={{ columnGap: 16, rowGap: 6 }}
						>
							{PRESETS.map((p) => {
								const on = firewall.presets.includes(p.id);
								return (
									<label
										key={p.id}
										title={p.domains.join(", ")}
										className="flex items-center"
										style={{ gap: 6, fontSize: 12, color: "var(--fg-primary)" }}
									>
										<input
											type="checkbox"
											data-preset={p.id}
											checked={on}
											disabled={disabled}
											onChange={() =>
												onChange({
													...firewall,
													presets: on
														? firewall.presets.filter((x) => x !== p.id)
														: [...firewall.presets, p.id],
												})
											}
										/>
										{p.label}
									</label>
								);
							})}
						</div>
						<span
							style={{
								fontSize: 11.5,
								lineHeight: 1.45,
								color: "var(--fg-secondary)",
							}}
						>
							Always allowed for the agents you use:{" "}
							{agentSites(agents).join(", ")}.
						</span>
					</div>
				</>
			)}

			<ExceptionList
				exceptions={firewall.exceptions}
				disabled={disabled}
				onChange={(exceptions) => onChange({ ...firewall, exceptions })}
			/>
		</div>
	);
}

function ModeSwitch({
	value,
	onChange,
	disabled,
}: {
	value: FirewallMode;
	onChange: (m: FirewallMode) => void;
	disabled?: boolean;
}) {
	return (
		<fieldset
			aria-label="Firewall"
			className="inline-flex self-start rounded-md"
			style={{
				padding: 2,
				gap: 2,
				border: "1px solid var(--border)",
				backgroundColor: "var(--bg-primary)",
			}}
		>
			{MODES.map((m) => {
				const on = m.value === value;
				return (
					<button
						key={m.value}
						type="button"
						aria-pressed={on}
						data-mode={m.value}
						disabled={disabled}
						onClick={() => !on && onChange(m.value)}
						className={`rounded transition-colors ${
							on
								? "bg-[var(--bg-tertiary)] text-[var(--fg-primary)]"
								: "text-[var(--fg-secondary)] enabled:hover:text-[var(--fg-primary)]"
						}`}
						style={{ padding: "4px 12px", fontSize: 12 }}
					>
						{m.label}
					</button>
				);
			})}
		</fieldset>
	);
}

/** Sites and ranges as removable entries, with a field to add one. */
function RuleList({
	title,
	empty,
	rules,
	onChange,
	disabled,
}: {
	title: string;
	empty: string;
	rules: string[];
	onChange: (rules: string[]) => void;
	disabled?: boolean;
}) {
	const [text, setText] = useState("");
	const [error, setError] = useState<string | null>(null);
	const add = () => {
		const r = normalizeRule(text);
		if ("error" in r) {
			setError(r.error);
			return;
		}
		onChange(addRule(rules, r.rule));
		setText("");
		setError(null);
	};
	return (
		<div className="flex flex-col" style={{ gap: 6 }}>
			<span style={{ fontSize: 12, color: "var(--fg-primary)" }}>{title}</span>
			{rules.length === 0 ? (
				<span style={{ fontSize: 11.5, color: "var(--fg-secondary)" }}>
					{empty}
				</span>
			) : (
				<ul className="flex flex-wrap" style={{ gap: 6 }}>
					{rules.map((r) => (
						<li
							key={r}
							data-rule={r}
							className="inline-flex items-center rounded"
							style={{
								gap: 4,
								padding: "2px 4px 2px 8px",
								fontSize: 12,
								fontFamily: "var(--font-mono)",
								color: "var(--fg-primary)",
								border: "1px solid var(--border)",
								backgroundColor: "var(--bg-primary)",
							}}
						>
							{r}
							<button
								type="button"
								aria-label={`Remove ${r}`}
								disabled={disabled}
								onClick={() => onChange(rules.filter((x) => x !== r))}
								className="rounded text-[var(--fg-secondary)] enabled:hover:text-[var(--fg-primary)]"
								style={{ padding: 2 }}
							>
								<X size={11} />
							</button>
						</li>
					))}
				</ul>
			)}
			<div className="flex items-center" style={{ gap: 8, maxWidth: 420 }}>
				<input
					aria-label={`Add to ${title.toLowerCase()}`}
					value={text}
					disabled={disabled}
					placeholder="github.com, =api.example.com or 140.82.112.0/20"
					onChange={(e) => {
						setText(e.target.value);
						setError(null);
					}}
					onKeyDown={(e) => {
						if (e.key === "Enter") {
							e.preventDefault();
							add();
						}
					}}
					className="rounded-md"
					style={{ ...paramTextInputStyle, height: 30, fontSize: 12 }}
				/>
				<button
					type="button"
					disabled={disabled || !text.trim()}
					onClick={add}
					className={`${secondaryButtonClass} rounded-md flex-shrink-0`}
					style={{ padding: "5px 12px", fontSize: 12 }}
				>
					Add
				</button>
			</div>
			{error && (
				<span role="alert" style={{ fontSize: 11.5, color: "var(--error)" }}>
					{error}
				</span>
			)}
		</div>
	);
}

/** The **Host exceptions**: ports on this computer or the local network
 *  the container may reach. */
function ExceptionList({
	exceptions,
	onChange,
	disabled,
}: {
	exceptions: HostException[];
	onChange: (e: HostException[]) => void;
	disabled?: boolean;
}) {
	const [text, setText] = useState("");
	const [error, setError] = useState<string | null>(null);
	const label = (e: HostException) =>
		e.address === "host"
			? `This computer, port ${e.port}`
			: `${e.address}:${e.port}`;
	const add = () => {
		const r = parseException(text);
		if ("error" in r) {
			setError(r.error);
			return;
		}
		if (!exceptions.some((e) => e.address === r.address && e.port === r.port)) {
			onChange([...exceptions, r]);
		}
		setText("");
		setError(null);
	};
	return (
		<div className="flex flex-col" style={{ gap: 6 }}>
			<span style={{ fontSize: 12, color: "var(--fg-primary)" }}>
				This computer and local network
			</span>
			<span
				style={{
					fontSize: 11.5,
					lineHeight: 1.45,
					color: "var(--fg-secondary)",
				}}
			>
				Closed to the container, except the ports you open here, such as a
				database on this computer (host:5432).
			</span>
			{exceptions.length > 0 && (
				<ul className="flex flex-col" style={{ gap: 4 }}>
					{exceptions.map((e) => (
						<li
							key={`${e.address}:${e.port}`}
							data-exception={`${e.address}:${e.port}`}
							className="flex items-center"
							style={{ gap: 8, fontSize: 12, color: "var(--fg-primary)" }}
						>
							{label(e)}
							<button
								type="button"
								aria-label={`Close ${label(e)}`}
								disabled={disabled}
								onClick={() => onChange(exceptions.filter((x) => x !== e))}
								className="rounded text-[var(--fg-secondary)] enabled:hover:text-[var(--fg-primary)]"
								style={{ padding: 2 }}
							>
								<X size={11} />
							</button>
						</li>
					))}
				</ul>
			)}
			<div className="flex items-center" style={{ gap: 8, maxWidth: 420 }}>
				<input
					aria-label="Open a port"
					value={text}
					disabled={disabled}
					placeholder="host:5432 or 192.168.1.20:6379"
					onChange={(e) => {
						setText(e.target.value);
						setError(null);
					}}
					onKeyDown={(e) => {
						if (e.key === "Enter") {
							e.preventDefault();
							add();
						}
					}}
					className="rounded-md"
					style={{ ...paramTextInputStyle, height: 30, fontSize: 12 }}
				/>
				<button
					type="button"
					disabled={disabled || !text.trim()}
					onClick={add}
					className={`${secondaryButtonClass} rounded-md flex-shrink-0`}
					style={{ padding: "5px 12px", fontSize: 12 }}
				>
					Open
				</button>
			</div>
			{error && (
				<span role="alert" style={{ fontSize: 11.5, color: "var(--error)" }}>
					{error}
				</span>
			)}
		</div>
	);
}
