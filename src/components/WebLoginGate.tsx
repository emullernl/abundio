import {
	type FormEvent,
	type ReactNode,
	useCallback,
	useEffect,
	useState,
} from "react";

type Phase = "checking" | "login" | "starting" | "ready";

interface Props {
	children: ReactNode;
}

export function WebLoginGate({ children }: Props) {
	const [phase, setPhase] = useState<Phase>("checking");
	const [password, setPassword] = useState("");
	const [message, setMessage] = useState("");
	const [busy, setBusy] = useState(false);

	const checkServer = useCallback(async (): Promise<void> => {
		try {
			const response = await fetch("/api/health", {
				credentials: "same-origin",
				cache: "no-store",
			});
			if (response.status === 401) {
				setPhase("login");
				return;
			}
			const body = (await response.json().catch(() => null)) as {
				message?: string;
			} | null;
			if (!response.ok) {
				setPhase("starting");
				setMessage(
					body?.message ??
						"Abundio Server is not running. Start it from the Abundio desktop app, then retry.",
				);
				return;
			}
			setMessage("");
			setPhase("ready");
		} catch {
			setPhase("starting");
			setMessage("Could not reach the Web UI server.");
		}
	}, []);

	useEffect(() => {
		let cancelled = false;
		void fetch("/api/session", {
			credentials: "same-origin",
			cache: "no-store",
		})
			.then(async (response) => {
				if (cancelled) return;
				if (response.ok) {
					await checkServer();
				} else if (response.status === 401) {
					setPhase("login");
				} else {
					setPhase("starting");
					setMessage("Could not check the Web UI session.");
				}
			})
			.catch(() => {
				if (cancelled) return;
				setPhase("starting");
				setMessage("Could not reach the Web UI server.");
			});
		return () => {
			cancelled = true;
		};
	}, [checkServer]);

	async function submit(event: FormEvent<HTMLFormElement>): Promise<void> {
		event.preventDefault();
		setBusy(true);
		setMessage("");
		try {
			const response = await fetch("/api/login", {
				method: "POST",
				credentials: "same-origin",
				headers: { "Content-Type": "application/json" },
				body: JSON.stringify({ password }),
			});
			if (!response.ok) {
				setMessage(
					response.status === 401
						? "The password was not accepted."
						: "Could not sign in to the Web UI.",
				);
				return;
			}
			setPassword("");
			setPhase("starting");
			await checkServer();
		} catch {
			setMessage("Could not reach the Web UI server.");
		} finally {
			setBusy(false);
		}
	}

	if (phase === "ready") return children;

	return (
		<main
			style={{
				alignItems: "center",
				background: "var(--bg-primary, #111318)",
				color: "var(--text-primary, #f3f4f6)",
				display: "flex",
				fontFamily: "system-ui, sans-serif",
				height: "100vh",
				justifyContent: "center",
				padding: "24px",
			}}
		>
			<section
				style={{
					background: "var(--bg-secondary, #1d2028)",
					border: "1px solid var(--border, #343943)",
					borderRadius: "12px",
					maxWidth: "400px",
					padding: "28px",
					width: "100%",
				}}
			>
				<h1 style={{ fontSize: "20px", margin: "0 0 8px" }}>Abundio Web</h1>
				{phase === "checking" ? (
					<p>Checking your session…</p>
				) : phase === "login" ? (
					<form onSubmit={submit}>
						<label
							htmlFor="web-password"
							style={{ display: "block", margin: "18px 0 8px" }}
						>
							Web UI password
						</label>
						<input
							autoComplete="current-password"
							id="web-password"
							onChange={(event) => setPassword(event.currentTarget.value)}
							required
							style={{
								background: "var(--bg-primary, #111318)",
								border: "1px solid var(--border, #454b56)",
								borderRadius: "6px",
								color: "inherit",
								padding: "10px 12px",
								width: "100%",
							}}
							type="password"
							value={password}
						/>
						<button
							disabled={busy}
							style={{
								background: "var(--accent, #6ea8fe)",
								border: 0,
								borderRadius: "6px",
								color: "#111318",
								cursor: busy ? "wait" : "pointer",
								marginTop: "14px",
								padding: "10px 14px",
								width: "100%",
							}}
							type="submit"
						>
							{busy ? "Signing in…" : "Sign in"}
						</button>
					</form>
				) : (
					<div>
						<p>{message || "Waiting for Abundio Server…"}</p>
						<button
							onClick={() => void checkServer()}
							style={{
								background: "transparent",
								border: "1px solid var(--border, #454b56)",
								borderRadius: "6px",
								color: "inherit",
								cursor: "pointer",
								padding: "9px 12px",
							}}
							type="button"
						>
							Retry
						</button>
					</div>
				)}
				{message && phase === "login" && (
					<p role="alert" style={{ color: "var(--error, #ff7777)" }}>
						{message}
					</p>
				)}
			</section>
		</main>
	);
}
