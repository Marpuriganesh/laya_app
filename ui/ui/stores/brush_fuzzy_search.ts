/**
 * Fuzzy brush search. Pure functions plus one small index, so the ranking can be tested without the UI.
 * Text is lower-cased and split into words at any character that is not a letter or digit, so
 * punctuation and underscores are ignored. Every query word must match the brush name or its folder
 * as a subsequence (its letters in order, with gaps). Matches score higher when they start a word or
 * run on consecutively, so word starts and runs rank above scattered letters. Matching is greedy
 * (leftmost letters), which is fast and good enough for a brush list.
 */

import type { BrushPreset } from "@/types/brush";

/** Splits on anything that is not a letter or digit (any script), so punctuation and `_` separate words. */
const WORD_SEPARATOR = /[^\p{L}\p{N}]+/u;

/** A name or folder name ready for matching. Words are joined by one space; `wordStart[i]` marks where a word begins. */
export interface SearchText {
  readonly text: string;
  readonly wordStart: readonly boolean[];
}

export interface SearchableBrush {
  readonly preset: BrushPreset;
  readonly folderName: string;
}

/** Score for each matched letter. */
const LETTER_POINTS = 1;
/** Extra for a letter that begins a word, so initials win. */
const WORD_START_BONUS = 8;
/** Extra for a letter directly after the previous match, so runs of letters win. */
const CONSECUTIVE_BONUS = 5;
/** Penalty per skipped character between two matched letters, so tight matches win. */
const GAP_PENALTY = 0.1;
/** Returned when a word does not match. A brush matches a query only when every query word matches. */
const NO_MATCH = null;

/** The lower-cased words of a query or name, with punctuation removed. Empty when there are no letters or digits. */
export function queryWords(query: string): string[] {
  return query.toLowerCase().split(WORD_SEPARATOR).filter((word) => word !== "");
}

/** Builds the matchable text for a name or folder. */
export function toSearchText(raw: string): SearchText {
  const words = queryWords(raw);
  let text = "";
  const wordStart: boolean[] = [];
  words.forEach((word, wordIndex) => {
    if (wordIndex > 0) {
      text += " ";
      wordStart.push(false);
    }
    for (let i = 0; i < word.length; i++) wordStart.push(i === 0);
    text += word;
  });
  return { text, wordStart };
}

/**
 * Score of one query word against one text, or null when its letters do not appear in order.
 * Greedy: each letter is matched at its first occurrence after the previous one.
 */
export function scoreWord(word: string, target: SearchText): number | null {
  let score = 0;
  let position = 0;
  let previousMatch = -2;
  for (const letter of word) {
    const found = target.text.indexOf(letter, position);
    if (found === -1) return NO_MATCH;
    score += LETTER_POINTS;
    if (target.wordStart[found]) score += WORD_START_BONUS;
    if (found === previousMatch + 1) score += CONSECUTIVE_BONUS;
    score -= GAP_PENALTY * (found - position);
    previousMatch = found;
    position = found + 1;
  }
  return score;
}

/** The better of a word's score against the name and against the folder, or null when neither matches. */
function scoreWordOnBrush(word: string, name: SearchText, folder: SearchText): number | null {
  const nameScore = scoreWord(word, name);
  const folderScore = scoreWord(word, folder);
  if (nameScore === NO_MATCH) return folderScore;
  if (folderScore === NO_MATCH) return nameScore;
  return Math.max(nameScore, folderScore);
}

interface IndexedBrush {
  readonly preset: BrushPreset;
  readonly name: SearchText;
  readonly folder: SearchText;
}

export interface BrushSearchIndex {
  /** Ranked matches for the query, best first. An empty query gives every brush in its original order. */
  search(query: string): readonly BrushPreset[];
}

/**
 * Precomputes the normalised names and folders once. The last query's result is kept, so repeating a
 * query (or a re-render with the same text) does not rescan the list.
 */
export function createBrushSearchIndex(brushes: readonly SearchableBrush[]): BrushSearchIndex {
  const indexed: IndexedBrush[] = brushes.map((brush) => ({
    preset: brush.preset,
    name: toSearchText(brush.preset.displayName),
    folder: toSearchText(brush.folderName),
  }));
  let lastKey: string | null = null;
  let lastResult: readonly BrushPreset[] = [];

  const rank = (words: readonly string[]): BrushPreset[] => {
    if (words.length === 0) return brushes.map((brush) => brush.preset);
    const ranked: { index: number; total: number }[] = [];
    indexed.forEach((brush, index) => {
      let total = 0;
      for (const word of words) {
        const wordScore = scoreWordOnBrush(word, brush.name, brush.folder);
        if (wordScore === NO_MATCH) return;
        total += wordScore;
      }
      ranked.push({ index, total });
    });
    ranked.sort((a, b) => b.total - a.total || indexed[a.index].name.text.length - indexed[b.index].name.text.length || a.index - b.index);
    return ranked.map((entry) => indexed[entry.index].preset);
  };

  return {
    search(query: string): readonly BrushPreset[] {
      const words = queryWords(query);
      const key = words.join(" ");
      if (key !== lastKey) {
        lastResult = rank(words);
        lastKey = key;
      }
      return lastResult;
    },
  };
}
