import { useState } from 'react'
import { Sidebar } from './components/Sidebar'
import { SessionWorkspace } from './components/SessionWorkspace'
import { SettingsPage } from './components/SettingsPage'
import { ModelPicker } from './components/ModelPicker'
import { useChatController } from './useChatController'

type View = 'chat' | 'settings'

export default function App(): React.JSX.Element {
  const chat = useChatController()
  const [view, setView] = useState<View>('chat')

  if (chat.fatal) {
    return (
      <main className="fatal">
        <h1>Hermes could not start</h1>
        <p role="alert">{chat.fatal}</p>
      </main>
    )
  }

  return (
    <div className="app-shell">
      <Sidebar
        sessions={chat.sessions}
        activeId={chat.snapshot?.session.id ?? null}
        status={chat.status}
        disabled={chat.inFlight}
        onNewChat={() => {
          setView('chat')
          void chat.newChat()
        }}
        onSelect={(id) => {
          setView('chat')
          void chat.selectSession(id)
        }}
        onOpenSettings={() => setView('settings')}
      />
      <main className="main-area">
        {view === 'settings' ? (
          <SettingsPage
            identity={chat.identity}
            config={chat.config}
            status={chat.status}
            onBack={() => setView('chat')}
            onSaveTicket={chat.saveTicket}
            onConnect={() => void chat.connect()}
            onDisconnect={() => void chat.disconnect()}
          />
        ) : (
          <SessionWorkspace
            snapshot={chat.snapshot}
            messages={chat.messages}
            status={chat.status}
            hasTicket={chat.config.ticket !== null}
            inFlight={chat.inFlight}
            loading={chat.loading}
            currentModel={chat.modelCatalog?.currentModel ?? ''}
            onOpenModels={() => void chat.openModelPicker()}
            onSend={(text) => void chat.sendPrompt(text)}
          />
        )}
      </main>
      <ModelPicker
        open={chat.modelPickerOpen}
        catalog={chat.modelCatalog}
        loading={chat.modelLoading}
        selecting={chat.modelSelecting}
        error={chat.modelError}
        onClose={chat.closeModelPicker}
        onSelect={(model, provider) => void chat.chooseModel(model, provider)}
      />
    </div>
  )
}
