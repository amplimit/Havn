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

import { memo } from "react";
import ReactMarkdown from "react-markdown";
import remarkGfm from "remark-gfm";
import remarkMath from "remark-math";
import rehypeKatex from "rehype-katex";
import "katex/dist/katex.min.css";

/** Where a `[[slug]]` of a topic page links (issue #337). */
const PAGE_LINK = "#page=";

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
  const text = onPage ? children.replace(/\[\[([a-z0-9-]+)\]\]/g, `[$1](${PAGE_LINK}$1)`) : children;
  return (
    <div className="markdown">
      <ReactMarkdown
        remarkPlugins={[remarkGfm, remarkMath]}
        rehypePlugins={[rehypeKatex]}
        components={{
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
                  title={absent ? "no page of that name yet" : undefined}
                  style={absent ? { color: "var(--color-body)", textDecorationStyle: "dashed" } : undefined}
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
        {text}
      </ReactMarkdown>
    </div>
  );
});
