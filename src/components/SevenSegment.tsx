/** Segments of one digit, as lines in a 6 × 11 box: top, the upper two sides,
 *  middle, the lower two sides, bottom. */
const SEGMENTS = {
	a: "M1 1H5",
	b: "M5 1V5.5",
	c: "M5 5.5V10",
	d: "M1 10H5",
	e: "M1 5.5V10",
	f: "M1 1V5.5",
	g: "M1 5.5H5",
} as const;

const GLYPHS: Record<string, string> = {
	"0": "abcdef",
	"2": "abged",
	"3": "abgcd",
	"4": "fgbc",
	"5": "afgcd",
	"6": "afgedc",
	"7": "abc",
	"8": "abcdefg",
	"9": "abcdfg",
};

const ADVANCE = 7;
const PLUS_WIDTH = 5;

function glyphPath(ch: string): string {
	// Its two segments alone read as a divider line, and sit at the far side of
	// the box: nearer, and with a flag, it is a 1.
	if (ch === "1") return "M1 3L3 1V10";
	if (ch === "+") return "M0.8 5.5H4.2M2.5 3.8V7.2";
	return [...(GLYPHS[ch] ?? "")]
		.map((s) => SEGMENTS[s as keyof typeof SEGMENTS])
		.join("");
}

/** Digits (and "+") drawn as an LED display would, in the current colour.
 *  Lines, not text: a font at this size renders differently per platform. */
export function SevenSegment({
	text,
	height,
}: {
	text: string;
	height: number;
}) {
	const width =
		text.length * ADVANCE - (text.endsWith("+") ? ADVANCE - PLUS_WIDTH : 1);
	return (
		<svg
			width={(width / 11) * height}
			height={height}
			viewBox={`0 0 ${width} 11`}
			fill="none"
			stroke="currentColor"
			strokeWidth="1.6"
			strokeLinecap="round"
			strokeLinejoin="round"
			aria-hidden="true"
		>
			{[...text].map((ch, i) => (
				<path
					// biome-ignore lint/suspicious/noArrayIndexKey: a digit's place is its identity
					key={i}
					d={glyphPath(ch)}
					transform={`translate(${i * ADVANCE} 0)`}
				/>
			))}
		</svg>
	);
}
