"use client";

/**
 * Markdown renderer for chat bubbles + composer preview.
 *
 * Plugins:
 * - remark-gfm: tables, task lists, strikethrough, autolinks
 * - remark-math + rehype-katex: $inline$ and $$display$$ LaTeX math
 *
 * No rehype-sanitize: react-markdown 9+ refuses to render raw HTML
 * in source by default (you'd need rehype-raw to opt in), so the
 * `<script>` injection vector is closed at the source. The KaTeX
 * output is HTML emitted by code we control, not from the markdown
 * source. Adding sanitize back would mean carving a permissive
 * schema for KaTeX's hundreds of class names — net negative.
 *
 * One Markdown component used in two places (Bubble + composer
 * preview) keeps style + features consistent.
 */

import { memo, useId, useMemo, type ComponentProps, type ReactNode } from "react";
import { Check, Copy } from "lucide-react";
import { common, createLowlight } from "lowlight";
import ReactMarkdown, { type ExtraProps } from "react-markdown";
import remarkGfm from "remark-gfm";
import remarkMath from "remark-math";
import rehypeKatex from "rehype-katex";
import { useTranslations } from "use-intl";
import { useCopy } from "@/components/Widgets";
import "katex/dist/katex.min.css";

/** Where a `[[slug]]` of a topic page links (issue #337). */
const PAGE_LINK = "#page=";
/** `[[slug]]`, by the store's slug rule (`check_slug` in havn-db). */
const SLUG_LINK = /\[\[([a-z0-9](?:[a-z0-9-]{0,62}[a-z0-9])?)\]\]/g;

type MdNode = { type: string; value?: string; url?: string; children?: MdNode[] };

/** `[[slug]]` in text as a link to the page; code is left as it is. */
function pageLinks() {
  const walk = (node: MdNode) => {
    if (!node.children) return;
    node.children = node.children.flatMap((child): MdNode[] => {
      if (child.type === "link" || child.type === "linkReference") return [child];
      if (child.type !== "text" || !child.value) {
        walk(child);
        return [child];
      }
      const parts: MdNode[] = [];
      let last = 0;
      for (const m of child.value.matchAll(SLUG_LINK)) {
        const at = m.index ?? 0;
        if (at > last) parts.push({ type: "text", value: child.value.slice(last, at) });
        parts.push({ type: "link", url: `${PAGE_LINK}${m[1]}`, children: [{ type: "text", value: m[1] }] });
        last = at + m[0].length;
      }
      if (parts.length === 0) return [child];
      if (last < child.value.length) parts.push({ type: "text", value: child.value.slice(last) });
      return parts;
    });
  };
  return (tree: MdNode) => walk(tree);
}

type HastNode = {
  type: string;
  value?: string;
  properties?: Record<string, unknown>;
  children?: HastNode[];
};

const lowlight = createLowlight(common);
/** Characters of code coloured; a longer block is shown plain. */
const MAX_COLOURED = 50_000;

const textOf = (node: HastNode): string => node.value ?? node.children?.map(textOf).join("") ?? "";

/** What lowlight made of the code: text, and spans with classes. */
function coloured(nodes: HastNode[]): ReactNode[] {
  return nodes.map((node, i) =>
    node.type === "text" ? (
      node.value
    ) : (
      <span key={i} className={(node.properties?.className as string[] | undefined)?.join(" ")}>
        {coloured(node.children ?? [])}
      </span>
    ),
  );
}

/** A code block: its language, when it names one, a button that copies
 *  it, and its code in colours when the language is one known here. */
function CodeBlock({ node }: ComponentProps<"pre"> & ExtraProps) {
  const t = useTranslations("widgets.markdown");
  const [copied, copy] = useCopy();
  const code = node?.children[0] as HastNode | undefined;
  const text = code ? textOf(code) : "";
  const names = code?.properties?.className;
  const language = (Array.isArray(names) ? names : [])
    .map(String)
    .find((c) => c.startsWith("language-"))
    ?.slice("language-".length);
  // Only the block that changed is coloured again while a reply is written.
  const shown = useMemo(
    () =>
      language && text.length <= MAX_COLOURED && lowlight.registered(language)
        ? coloured(lowlight.highlight(language, text).children as HastNode[])
        : text,
    [language, text],
  );
  return (
    <div className="md-code">
      <div className="md-code-bar">
        <span className="truncate">{language}</span>
        <button
          type="button"
          onClick={() => void copy(text.replace(/\n$/, ""))}
          aria-label={copied ? t("copied") : t("copyCode")}
          style={{ color: copied ? "var(--color-success-text)" : undefined }}
        >
          {copied ? (
            <Check size={13} className="shrink-0" aria-hidden="true" />
          ) : (
            <Copy size={13} className="shrink-0" aria-hidden="true" />
          )}
          {copied ? t("copied") : t("copy")}
        </button>
      </div>
      <pre>
        <code>{shown}</code>
      </pre>
    </div>
  );
}

/** The footnotes' hidden heading, and what refers to it, under the
 *  message's own id: the heading is `footnote-label` in every message. */
function ownLabel(prefix: string) {
  const own = `${prefix}footnote-label`;
  const walk = (node: HastNode) => {
    const props = node.properties;
    if (props) {
      if (props.id === "footnote-label") props.id = own;
      const described = props.ariaDescribedBy;
      if (Array.isArray(described)) {
        props.ariaDescribedBy = described.map((d) => (d === "footnote-label" ? own : d));
      }
    }
    node.children?.forEach(walk);
  };
  return (tree: HastNode) => walk(tree);
}

// Memoized: the chat renders on every piece of a reply being written,
// and its earlier messages do not change.
export const Markdown = memo(function Markdown({
  children,
  onPage,
  missing,
}: {
  children: string;
  /** Opens topic page `slug`: given, `[[slug]]` is a link to it. */
  onPage?: (slug: string) => void;
  /** Pages linked to that there are none of. */
  missing?: string[];
}) {
  // Footnotes' ids are each message's own: every reply numbers its notes
  // from 1, and a reference goes to the note of its own message.
  const prefix = `md${useId().replace(/[^a-zA-Z0-9]/g, "")}-`;
  const t = useTranslations("widgets.markdown");
  return (
    <div className="markdown">
      <ReactMarkdown
        remarkPlugins={onPage ? [remarkGfm, remarkMath, pageLinks] : [remarkGfm, remarkMath]}
        rehypePlugins={[rehypeKatex, [ownLabel, prefix]]}
        remarkRehypeOptions={{
          clobberPrefix: prefix,
          footnoteLabel: t("footnotes"),
          footnoteBackLabel: (reference, again) =>
            again > 1
              ? t("backToReferenceAgain", { reference: String(reference + 1), again: String(again) })
              : t("backToReference", { reference: String(reference + 1) }),
        }}
        components={{
          pre: CodeBlock,
          // A wide table scrolls on its own, not the message.
          table: ({ className, children }) => (
            <div className="md-table">
              <table className={className}>{children}</table>
            </div>
          ),
          a: ({ href, children, ...props }) => {
            if (onPage && href?.startsWith(PAGE_LINK)) {
              const slug = href.slice(PAGE_LINK.length);
              const absent = missing?.includes(slug);
              return (
                <a
                  href={href}
                  onClick={(e) => {
                    e.preventDefault();
                    if (!absent) onPage(slug);
                  }}
                  aria-disabled={absent || undefined}
                  title={absent ? t("noPage") : undefined}
                  style={absent ? { color: "var(--color-body)", textDecorationStyle: "dashed" } : undefined}
                >
                  {children}
                </a>
              );
            }
            // A link within the message (a footnote and the way back to
            // its reference) scrolls to it here, leaving the address as
            // it is: pages read their own state from it.
            if (href?.startsWith(`#${prefix}`)) {
              return (
                <a
                  href={href}
                  {...props}
                  onClick={(e) => {
                    e.preventDefault();
                    // The id is written as the link is, escapes and all.
                    const target = document.getElementById(href.slice(1));
                    if (!target) return;
                    const reduce = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
                    target.scrollIntoView({ block: "center", behavior: reduce ? "auto" : "smooth" });
                    target.classList.remove("md-target");
                    void target.offsetWidth;
                    target.classList.add("md-target");
                  }}
                >
                  {children}
                </a>
              );
            }
            return (
              <a href={href} target="_blank" rel="noopener noreferrer" {...props}>
                {children}
              </a>
            );
          },
        }}
      >
        {children}
      </ReactMarkdown>
    </div>
  );
});
