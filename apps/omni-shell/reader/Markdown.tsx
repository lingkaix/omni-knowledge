import { createElement, Fragment, type ReactNode } from "react";
import { marked, type Token, type Tokens } from "marked";

/** Render only inert document content. The host handles each explicit navigation. */
export function Markdown({ source, follow }: { source: string; follow: (href: string) => void }) {
  /** Token kinds select elements. No author-provided element name or attribute reaches React. */
  function render(tokens: Token[] = []): ReactNode {
    return tokens.map((token, index) => {
      const key = index;
      switch (token.type) {
        case "space":
        case "def":
          return null;
        case "br":
          return <br key={key} />;
        case "hr":
          return <hr key={key} />;
        case "heading":
          return createElement(
            "h" + Math.min(6, token.depth + 1),
            {
              key,
              id: "section-" + token.text.trim().toLowerCase().replace(/\s+/g, "-"),
              tabIndex: -1,
            },
            render(token.tokens),
          );
        case "paragraph":
          return <p key={key}>{render(token.tokens)}</p>;
        case "blockquote":
          return <blockquote key={key}>{render(token.tokens)}</blockquote>;
        case "em":
        case "strong":
        case "del":
          return createElement(token.type, { key }, render(token.tokens));
        case "code":
          return (
            <pre key={key}>
              <code>{token.text}</code>
            </pre>
          );
        case "codespan":
          return <code key={key}>{token.text}</code>;
        case "image":
          return <span key={key}>{token.text || "Image"}</span>;
        case "link":
          return (
            <button className="link" key={key} title={token.href} onClick={() => follow(token.href)}>
              {render(token.tokens)}
            </button>
          );
        case "list":
          return createElement(
            token.ordered ? "ol" : "ul",
            { key, start: token.start || undefined },
            token.items.map((item: Tokens.ListItem, i: number) => (
              <li key={i}>
                {item.task && (item.checked ? "☑ " : "☐ ")}
                {render(item.tokens)}
              </li>
            )),
          );
        case "table":
          return (
            <div key={key} className="table" tabIndex={0}>
              <table>
                <thead>
                  <tr>
                    {token.header.map((cell: Tokens.TableCell, i: number) => (
                      <th key={i}>{render(cell.tokens)}</th>
                    ))}
                  </tr>
                </thead>
                <tbody>
                  {token.rows.map((row: Tokens.TableCell[], i: number) => (
                    <tr key={i}>
                      {row.map((cell, j) => (
                        <td key={j}>{render(cell.tokens)}</td>
                      ))}
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          );
        case "text":
          return <Fragment key={key}>{token.tokens ? render(token.tokens) : token.text}</Fragment>;
        default:
          return token.raw;
      }
    });
  }
  try {
    return render(marked.lexer(source));
  } catch {
    return <pre>{source}</pre>;
  }
}
