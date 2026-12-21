export function isWebMode(): boolean {
	return import.meta.env.VITE_ABUNDIO_WEB === "true";
}
