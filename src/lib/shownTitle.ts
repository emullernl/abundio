/** The star Lumo Code draws before its title while it works, a new one twice
 *  a second. */
const LUMO_STAR = /^[^\p{L}\p{N}\s] (?=Lumo · )/u;

/** A terminal title as Abundio shows it: without Lumo Code's star, which
 *  would make every list of panes flicker. The status icon says it instead. */
export function shownTitle(title: string): string {
	return title.replace(LUMO_STAR, "");
}
