import type { Components } from "streamdown";

/**
 * How an answer's markdown is drawn. Figures are tabular Nunito (`money`); `font-mono` stays
 * scoped to real code, never to a number.
 */
export const markdownComponents: Components = {
  h1: ({ children }) => <h1 className="mt-4 mb-2 font-display text-h2 first:mt-0">{children}</h1>,
  h2: ({ children }) => <h2 className="mt-3.5 mb-1.5 font-display text-h3 first:mt-0">{children}</h2>,
  h3: ({ children }) => <h3 className="mt-3 mb-1 font-display text-h3 first:mt-0">{children}</h3>,
  p: ({ children }) => <p className="mb-2.5 last:mb-0">{children}</p>,
  strong: ({ children }) => <strong className="text-label text-ink">{children}</strong>,
  ul: ({ children }) => <ul className="mb-2.5 ml-5 list-disc space-y-1.5 last:mb-0">{children}</ul>,
  ol: ({ children }) => (
    <ol className="mb-2.5 ml-5 list-decimal space-y-1.5 last:mb-0">{children}</ol>
  ),
  // The marker takes brand ink so a list reads as part of the product rather than raw markdown.
  li: ({ children }) => (
    <li className="marker:text-brand [&>ul]:mt-1.5 [&>ul]:mb-0">{children}</li>
  ),
  // font-mono survives here and in <pre> only: this is genuine code, never a figure.
  code: ({ children }) => (
    <code className="rounded-sm bg-track px-1.5 py-0.5 font-mono text-caption">{children}</code>
  ),
  pre: ({ children }) => (
    <pre className="my-3 overflow-x-auto rounded-md border border-line bg-track p-3 font-mono text-caption [&>code]:block [&>code]:rounded-none [&>code]:bg-transparent [&>code]:p-0">
      {children}
    </pre>
  ),
  table: ({ children }) => (
    <div className="my-3 overflow-x-auto rounded-lg border border-line" data-testid="chat-table">
      <table className="w-full border-collapse text-caption">{children}</table>
    </div>
  ),
  thead: ({ children }) => <thead>{children}</thead>,
  tbody: ({ children }) => <tbody>{children}</tbody>,
  tr: ({ children }) => <tr className="border-b border-line last:border-b-0">{children}</tr>,
  th: ({ children }) => (
    <th
      scope="col"
      className="border-b border-line px-3 py-2 text-left text-column-head text-ink-faint uppercase"
    >
      {children}
    </th>
  ),
  td: ({ children }) => <td className="money px-3 py-2 align-middle">{children}</td>,
  blockquote: ({ children }) => (
    <blockquote className="my-3 rounded-r-md border-l-2 border-brand bg-brand-soft/40 py-1.5 pl-3">
      {children}
    </blockquote>
  ),
  hr: () => <hr className="my-4 border-line" />,
  a: ({ href, children }) => (
    <a
      href={href}
      className="text-brand-ink underline underline-offset-2"
      target="_blank"
      rel="noopener noreferrer"
    >
      {children}
    </a>
  ),
};
