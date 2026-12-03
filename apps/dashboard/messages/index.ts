import type { ICUArgs, ICUTags } from "use-intl";
import en from "./en";
import zh from "./zh";

type Shape<T> = { readonly [K in keyof T]: T[K] extends string ? string : Shape<T[K]> };

/**
 * What every language's words hold: the keys of the English ones. A
 * language that lacks one, or has one more, does not compile.
 */
export type Dictionary = Shape<typeof en>;

type Holes<M extends string> = keyof ICUArgs<
  M,
  { ICUArgument: string; ICUNumberArgument: number; ICUDateArgument: Date }
>;
type Tags<M extends string> = keyof ICUTags<M, string>;
type Same<A, B> = [A] extends [B] ? ([B] extends [A] ? true : false) : false;

/** The keys whose words take other arguments or tags than the English. */
type Unlike<A, B> = {
  [K in keyof A & keyof B]: A[K] extends string
    ? B[K] extends string
      ? Same<[Holes<A[K]>, Tags<A[K]>], [Holes<B[K]>, Tags<B[K]>]> extends true
        ? never
        : K
      : K
    : Unlike<A[K], B[K]>;
}[keyof A & keyof B];

/**
 * A key named here is one whose Chinese takes other `{arguments}` or
 * `<tags>` than its English: it does not compile until they match.
 */
const zhTakesWhatEnTakes: [Unlike<typeof en, typeof zh>] extends [never]
  ? true
  : Unlike<typeof en, typeof zh> = true;
void zhTakesWhatEnTakes;

export const messages = { en, zh } as const;
export type Language = keyof typeof messages;
export const LANGUAGES: readonly Language[] = ["en", "zh"];
