import type { ReactNode } from 'react'
import ReactMarkdown, { type Options as MarkdownOptions } from 'react-markdown'
import rehypeHighlight from 'rehype-highlight'
import rehypeSanitize from 'rehype-sanitize'
import remarkBreaks from 'remark-breaks'
import remarkGfm from 'remark-gfm'

/** The one Markdown pipeline: same plugins and sanitizing everywhere. */
export const REMARK_PLUGINS: MarkdownOptions['remarkPlugins'] = [remarkGfm, remarkBreaks]
export const REHYPE_PLUGINS: MarkdownOptions['rehypePlugins'] = [rehypeSanitize, rehypeHighlight]

export const MARKDOWN_COMPONENTS: MarkdownOptions['components'] = {
  pre: ({ children }) => <pre className="markdown-code-block">{children}</pre>,
  table: ({ children }) => (
    <div className="markdown-table-wrap">
      <table>{children}</table>
    </div>
  ),
}

interface MarkdownProps {
  text: string
  /** Extra wrapper attributes, e.g. the generative-UI `data-aui` marker. */
  attributes?: Record<string, string>
  components?: MarkdownOptions['components']
  /** Render with react-markdown's default components instead of the wrappers. */
  plain?: boolean
  children?: ReactNode
}

/** Renders sanitized Markdown inside the shared `.markdown` wrapper. */
export function Markdown({ text, attributes, components, plain, children }: MarkdownProps) {
  return (
    <div className="markdown" {...attributes}>
      <ReactMarkdown
        remarkPlugins={REMARK_PLUGINS}
        rehypePlugins={REHYPE_PLUGINS}
        components={plain ? components : (components ?? MARKDOWN_COMPONENTS)}
      >
        {text}
      </ReactMarkdown>
      {children}
    </div>
  )
}
