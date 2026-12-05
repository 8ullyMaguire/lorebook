/** Small EPUB CFI subset for a text position inside one spine document.
 *
 * `/6/{2*(chapter+1)}` selects the spine itemref; `!/4` enters the body; the
 * following odd/even steps are text/element child indexes and `:{offset}` is a
 * character offset in the final text node. Only this shape is generated and
 * accepted by the reader; anything else falls back to the chapter start.
 */
export interface TextCfi {
  chapter: number;
  steps: number[];
  offset: number;
}

export function chapterCfi(chapter: number): string {
  return `epubcfi(/6/${2 * (chapter + 1)}!/4)`;
}

export function encodeTextCfi(chapter: number, steps: number[], offset: number): string {
  if (!Number.isInteger(chapter) || chapter < 0) throw new Error('chapter must be a non-negative integer');
  if (steps.length === 0 || !steps.every((step) => Number.isInteger(step) && step > 0)) {
    throw new Error('steps must be positive integers');
  }
  if (!Number.isInteger(offset) || offset < 0) throw new Error('offset must be a non-negative integer');
  const path = steps.map((step) => `/${step}`).join('');
  return `epubcfi(/6/${2 * (chapter + 1)}!/4${path}:${offset})`;
}

export function decodeTextCfi(cfi: string): TextCfi | null {
  const match = /^epubcfi\(\/6\/(\d+)!\/4((?:\/\d+)*):(\d+)\)$/.exec(cfi.trim());
  if (!match) return null;
  const itemref = Number(match[1]);
  const steps = match[2]
    .split('/')
    .filter(Boolean)
    .map(Number);
  if (!Number.isInteger(itemref) || itemref < 2 || itemref % 2 !== 0) return null;
  if (steps.length === 0 || steps.some((step) => !Number.isInteger(step) || step < 1)) return null;
  // A character offset belongs to a text node, so the final step is odd.
  if (steps[steps.length - 1] % 2 === 0) return null;
  return { chapter: Math.ceil(itemref / 2) - 1, steps, offset: Number(match[3]) };
}

/** Chapter index from either a chapter-start CFI or a text CFI. */
export function chapterFromCfi(cfi: string): number | null {
  const match = /^epubcfi\(\/6\/(\d+)(?:!|\)|$)/.exec(cfi.trim());
  if (!match) return null;
  return Math.ceil(Number(match[1]) / 2) - 1;
}
