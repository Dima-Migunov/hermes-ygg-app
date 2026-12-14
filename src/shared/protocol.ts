import type { SlashCommand } from 'hermes-app-common'

// The transport half of the protocol: connection identity, the Yggdrasil
// identity the operator allowlists, and the hello handshake. Everything else is
// the shared contract in `hermes-app-common`.

export interface ClientConfig {
  ticket: string | null
}

/** The local Yggdrasil identity the operator must allowlist on the host. */
export interface Identity {
  address: string
  publicKey: string
}

export interface HelloResponseFrame {
  type: 'hello'
  protocol: number
  features: string[]
  commands?: SlashCommand[]
}
