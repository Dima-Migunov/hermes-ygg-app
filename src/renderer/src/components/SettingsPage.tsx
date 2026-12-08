import { useEffect, useRef, type RefObject } from 'react'
import type { ClientConfig, ConnectionStatus, Identity } from '@shared/protocol'
import { AppearancePanel } from './AppearancePanel'
import { SettingsPanel } from './SettingsPanel'
import { StatusIndicator } from './StatusIndicator'
import { Button } from '@/components/ui/button'

interface SettingsPageProps {
  identity: Identity | null
  config: ClientConfig | null
  status: ConnectionStatus
  onSaveConnect: (config: ClientConfig) => Promise<ClientConfig>
  onCopy: (text: string) => Promise<void>
  onBack: () => void
  headingRef?: RefObject<HTMLHeadingElement | null>
}

export function SettingsPage({
  identity,
  config,
  status,
  onSaveConnect,
  onCopy,
  onBack,
  headingRef,
}: SettingsPageProps) {
  const localHeadingRef = useRef<HTMLHeadingElement>(null)

  useEffect(() => {
    (headingRef ?? localHeadingRef).current?.focus()
  }, [headingRef])

  return (
    <section className="settings-page" aria-labelledby="settings-page-heading">
      <div className="settings-page-content">
        <div className="settings-page-header">
          <Button type="button" className="secondary-button" onClick={onBack}>
            Back
          </Button>
          <h2 id="settings-page-heading" ref={headingRef ?? localHeadingRef} tabIndex={-1}>
            Settings
          </h2>
        </div>

        <StatusIndicator status={status} />

        <SettingsPanel
          identity={identity}
          config={config}
          onSaveConnect={onSaveConnect}
          onCopy={onCopy}
        />

        <AppearancePanel />
      </div>
    </section>
  )
}
