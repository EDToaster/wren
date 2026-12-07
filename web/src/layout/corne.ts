/**
 * Physical geometry of the 6-column Corne (42 keys) in key units (1u = 19.05 mm).
 * Index order matches ZMK / Wren key positions.
 */
export interface KeyGeom {
  index: number;
  x: number;
  y: number;
  w: number;
  h: number;
  /** Rotation in degrees around the key center. */
  rot: number;
  hand: "left" | "right";
  row: number;
  col: number;
  thumb: boolean;
}

/** Column stagger (u) for left-half columns 0..5 (pinky-outer → index-inner). */
const STAGGER = [0.375, 0.375, 0.125, 0, 0.125, 0.25];
const HALF_GAP = 2.6;
const RIGHT_X0 = 6 + HALF_GAP;

function build(): KeyGeom[] {
  const keys: KeyGeom[] = [];
  for (let row = 0; row < 3; row++) {
    for (let c = 0; c < 12; c++) {
      const left = c < 6;
      const local = left ? c : 11 - c; // mirrored column within the half
      const x = left ? c : RIGHT_X0 + (c - 6);
      keys.push({
        index: row * 12 + c,
        x,
        y: row + STAGGER[local]!,
        w: 1,
        h: 1,
        rot: 0,
        hand: left ? "left" : "right",
        row,
        col: c,
        thumb: false,
      });
    }
  }
  // Thumb cluster: outer, middle, inner (1.5u, angled toward the center).
  const thumbsLeft = [
    { x: 3.55, y: 3.3, h: 1, rot: 0 },
    { x: 4.62, y: 3.38, h: 1, rot: 10 },
    { x: 5.72, y: 3.32, h: 1.5, rot: 24 },
  ];
  thumbsLeft.forEach((t, i) =>
    keys.push({ index: 36 + i, x: t.x, y: t.y, w: 1, h: t.h, rot: t.rot, hand: "left", row: 3, col: 3 + i, thumb: true }),
  );
  // Right thumbs: 39 = inner, 40 = middle, 41 = outer (mirror of the left side).
  const totalW = RIGHT_X0 + 6;
  [2, 1, 0].forEach((src, i) => {
    const t = thumbsLeft[src]!;
    keys.push({
      index: 39 + i,
      x: totalW - t.x - 1,
      y: t.y,
      w: 1,
      h: t.h,
      rot: -t.rot,
      hand: "right",
      row: 3,
      col: 6 + i,
      thumb: true,
    });
  });
  return keys;
}

export const CORNE_KEYS: readonly KeyGeom[] = build();
export const CORNE_WIDTH_U = RIGHT_X0 + 6;
export const CORNE_HEIGHT_U = 4.95;

export function describePosition(index: number): string {
  const k = CORNE_KEYS[index];
  if (!k) return `Key ${index}`;
  const hand = k.hand === "left" ? "Left" : "Right";
  if (k.thumb) {
    const names = k.hand === "left" ? ["outer", "middle", "inner"] : ["inner", "middle", "outer"];
    return `${hand} thumb ${names[k.col - (k.hand === "left" ? 3 : 6)]}`;
  }
  const local = k.hand === "left" ? k.col : 11 - k.col;
  return `${hand} · row ${k.row + 1} · col ${local + 1}`;
}
