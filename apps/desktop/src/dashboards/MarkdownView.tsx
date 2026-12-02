import { memo } from "react";
import Markdown, { type Components } from "react-markdown";
import remarkGfm from "remark-gfm";
import { ipc } from "../ipc";

const remarkPlugins = [remarkGfm];

// Links open in the system browser; a plain <a> would navigate the app's own webview away.
const components: Components = {
  a: ({ href, children }) => (
    <a
      href={href}
      onClick={(event) => {
        event.preventDefault();
        if (href && /^https?:\/\//i.test(href)) void ipc.openExternal(href);
      }}
    >
      {children}
    </a>
  ),
};

/** Markdown with tables and task lists; its own chunk (with the parser), loaded by the first widget that shows Markdown. */
export default memo(function MarkdownView({ content }: { content: string }) {
  return <Markdown remarkPlugins={remarkPlugins} components={components}>{content}</Markdown>;
});
