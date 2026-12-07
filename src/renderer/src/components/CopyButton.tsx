import { useState } from 'react'
import { Check, Copy } from 'lucide-react'

export function CopyButton({
  value,
  label,
  onCopied,
}: {
  value: string
  label: string
  onCopied?: (value: string) => void
}): React.JSX.Element {
  const [copied, setCopied] = useState(false)

  async function copy(): Promise<void> {
    await navigator.clipboard.writeText(value)
    setCopied(true)
    onCopied?.(value)
    window.setTimeout(() => setCopied(false), 1_500)
  }

  return (
    <button
      type="button"
      className="copy-button"
      onClick={() => void copy()}
      aria-label={`Copy ${label}`}
      title={`Copy ${label}`}
    >
      {copied ? <Check size={14} aria-hidden /> : <Copy size={14} aria-hidden />}
      <span>{copied ? 'Copied' : 'Copy'}</span>
    </button>
  )
}
