import { useEffect, useMemo, useState } from 'react'
import { X } from 'lucide-react'
import type { ModelCatalog } from '@shared/protocol'

export function ModelPicker({
  open,
  catalog,
  loading,
  selecting,
  error,
  onClose,
  onSelect,
}: {
  open: boolean
  catalog: ModelCatalog | null
  loading: boolean
  selecting: boolean
  error: string | null
  onClose: () => void
  onSelect: (model: string, provider: string) => void
}): React.JSX.Element | null {
  const [query, setQuery] = useState('')

  useEffect(() => {
    if (!open) setQuery('')
  }, [open])

  const providers = useMemo(() => {
    if (!catalog) return []
    const needle = query.trim().toLowerCase()
    if (!needle) return catalog.providers.filter((provider) => provider.models.length > 0)
    return catalog.providers
      .map((provider) => ({
        ...provider,
        models: provider.models.filter(
          (model) =>
            model.toLowerCase().includes(needle) ||
            provider.name.toLowerCase().includes(needle) ||
            provider.slug.toLowerCase().includes(needle),
        ),
      }))
      .filter((provider) => provider.models.length > 0)
  }, [catalog, query])

  if (!open) return null

  return (
    <div
      className="modal-backdrop"
      onMouseDown={(event) => {
        if (event.target === event.currentTarget) onClose()
      }}
    >
      <div className="model-picker" role="dialog" aria-modal="true" aria-label="Select model">
        <header className="model-picker-header">
          <h2>Select model</h2>
          <button type="button" className="icon-button" onClick={onClose} aria-label="Close model picker">
            <X size={16} aria-hidden />
          </button>
        </header>
        <input
          className="model-search"
          type="search"
          value={query}
          placeholder="Search models…"
          onChange={(event) => setQuery(event.target.value)}
          aria-label="Search models"
          autoFocus
        />
        {loading && <p className="model-picker-status">Loading the catalog…</p>}
        {error && (
          <p className="model-picker-error" role="alert">
            {error}
          </p>
        )}
        {!loading && !error && providers.length === 0 && (
          <p className="model-picker-status">No models are available.</p>
        )}
        <div className="model-list">
          {providers.map((provider) => (
            <section key={provider.slug} className="model-provider">
              <h3>
                {provider.name || provider.slug}
                {provider.isCurrent && <span className="model-current-badge">current</span>}
              </h3>
              {provider.models.map((model) => (
                <button
                  key={model}
                  type="button"
                  className={`model-row${
                    catalog?.currentModel === model &&
                    (!catalog.currentProvider || catalog.currentProvider === provider.slug)
                      ? ' model-row-current'
                      : ''
                  }`}
                  onClick={() => onSelect(model, provider.slug)}
                  disabled={selecting}
                >
                  <span>{model}</span>
                  {catalog?.currentModel === model &&
                    (!catalog.currentProvider || catalog.currentProvider === provider.slug) && (
                      <span className="model-current-badge">selected</span>
                    )}
                </button>
              ))}
            </section>
          ))}
        </div>
        {selecting && <p className="model-picker-status">Switching…</p>}
      </div>
    </div>
  )
}
